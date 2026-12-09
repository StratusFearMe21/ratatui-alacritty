use std::{collections::HashMap, ops::Range, time::Duration};

use ratatui_core::{
    backend::ClearType,
    buffer::{Cell, CellWidth},
    layout::{Position, Size},
    style::Modifier,
};

#[derive(Clone)]
enum Slot {
    Cell { cell: Cell, width: u16 },
    // Distance to the first column of a wide grapheme on this row.
    Tail(u16),
}

impl Default for Slot {
    fn default() -> Self {
        Self::Cell {
            cell: Cell::EMPTY,
            width: 1,
        }
    }
}

struct Damage {
    marked: Vec<bool>,
    cells: Vec<usize>,
}

impl Damage {
    fn mark(&mut self, index: usize) {
        if !self.marked[index] {
            self.marked[index] = true;
            self.cells.push(index);
        }
    }
}

pub(crate) struct Grid {
    pub size: Size,
    slots: Vec<Slot>,
    damage: Damage,
    blinking: HashMap<usize, Modifier>,
    pub hidden: Modifier,
    pub cursor: Position,
    cursor_visible: bool,
}

impl Grid {
    pub fn new(size: Size) -> Self {
        let len = size.area() as usize;
        Self {
            size,
            slots: vec![Slot::default(); len],
            damage: Damage {
                // The new backing texture has already been cleared to the default background.
                marked: vec![false; len],
                cells: Vec::new(),
            },
            blinking: HashMap::new(),
            hidden: Modifier::HIDDEN,
            cursor: Position::ORIGIN,
            cursor_visible: false,
        }
    }

    fn index(&self, pos: Position) -> Option<usize> {
        (pos.x < self.size.width && pos.y < self.size.height)
            .then(|| usize::from(pos.y) * usize::from(self.size.width) + usize::from(pos.x))
    }

    fn span(&self, index: usize) -> Range<usize> {
        let lead = match self.slots[index] {
            Slot::Cell { .. } => index,
            Slot::Tail(offset) => index - usize::from(offset),
        };
        let Slot::Cell { width, .. } = self.slots[lead] else {
            unreachable!()
        };
        lead..lead + usize::from(width)
    }

    pub fn dirty_cells(&self) -> impl Iterator<Item = (Position, &Cell, u16, bool)> {
        let cols = usize::from(self.size.width);
        let cursor = self.index(self.cursor).filter(|_| self.cursor_visible);
        self.damage.cells.iter().filter_map(move |&i| {
            let Slot::Cell { cell, width } = &self.slots[i] else {
                return None;
            };
            let pos = Position::new((i % cols) as u16, (i / cols) as u16);
            let show_cursor = cursor.is_some_and(|c| (i..i + usize::from(*width)).contains(&c));
            Some((pos, cell, *width, show_cursor))
        })
    }

    pub fn finish_frame(&mut self) {
        for i in self.damage.cells.drain(..) {
            self.damage.marked[i] = false;
            let blink = match &self.slots[i] {
                Slot::Cell { cell, .. } => {
                    cell.modifier & (Modifier::SLOW_BLINK | Modifier::RAPID_BLINK)
                }
                Slot::Tail(_) => Modifier::empty(),
            };
            if blink.is_empty() {
                self.blinking.remove(&i);
            } else {
                self.blinking.insert(i, blink);
            }
        }
    }

    pub fn advance_blink(&mut self, elapsed: Duration) {
        let mut hidden = Modifier::HIDDEN;
        hidden.set(Modifier::SLOW_BLINK, elapsed.as_millis() / 500 % 2 == 1);
        hidden.set(Modifier::RAPID_BLINK, elapsed.as_millis() / 250 % 2 == 1);
        if hidden != self.hidden {
            // Track just the blinking cells on the retained surface. Newly
            // written or scrolled cells are already in the pending draw list.
            for (&i, &blink) in &self.blinking {
                if blink.intersects(hidden) != blink.intersects(self.hidden) {
                    self.damage.mark(i);
                }
            }
            self.hidden = hidden;
        }
    }

    fn invalidate(&mut self) {
        for i in 0..self.slots.len() {
            self.damage.mark(i);
        }
    }

    pub fn resize(&mut self, size: Size) {
        if self.size == size {
            self.invalidate();
            return;
        }
        let old = std::mem::replace(self, Self::new(size));
        for y in 0..size.height.min(old.size.height) {
            for x in 0..size.width.min(old.size.width) {
                let pos = Position::new(x, y);
                if let Slot::Cell { cell, .. } = &old.slots[old.index(pos).unwrap()] {
                    self.write(pos, cell);
                }
            }
        }
        self.set_cursor(old.cursor);
        self.cursor_visible = old.cursor_visible;
        self.hidden = old.hidden;
        // Newly exposed cells must also overwrite any contents of a reused drawable.
        self.invalidate();
    }

    fn erase(&mut self, range: Range<usize>) {
        if range.is_empty() {
            return;
        }
        // Erasing any part of a grapheme also erases its other columns.
        let affected = self.span(range.start).start..self.span(range.end - 1).end;
        for i in affected {
            self.slots[i] = Slot::default();
            self.damage.mark(i);
        }
    }

    pub fn draw<'a>(&mut self, content: impl Iterator<Item = (u16, u16, &'a Cell)>) {
        let mut wide_emoji = None;
        for (x, y, cell) in content {
            // Ratatui can follow a changed VS16 emoji with explicit spacer clears.
            // Its glyph and background already cover those columns.
            if wide_emoji.is_some_and(|(row, start, end)| y == row && (start..end).contains(&x))
                && cell.symbol() == " "
            {
                continue;
            }
            let width = self.write(Position::new(x, y), cell);
            wide_emoji =
                (width > 1 && cell.symbol().contains('\u{fe0f}')).then(|| (y, x + 1, x + width));
        }
    }

    fn write(&mut self, pos: Position, cell: &Cell) -> u16 {
        let Some(i) = self.index(pos) else { return 0 };
        let width = cell.cell_width().clamp(1, self.size.width - pos.x);
        self.erase(i..i + usize::from(width));
        self.slots[i] = Slot::Cell {
            cell: cell.clone(),
            width,
        };
        for offset in 1..width {
            self.slots[i + usize::from(offset)] = Slot::Tail(offset);
        }
        width
    }

    fn mark_cursor(&mut self) {
        if self.cursor_visible
            && let Some(i) = self.index(self.cursor)
        {
            self.damage.mark(self.span(i).start);
        }
    }

    pub fn show_cursor(&mut self, visible: bool) {
        if visible != self.cursor_visible {
            self.mark_cursor();
            self.cursor_visible = visible;
            self.mark_cursor();
        }
    }

    pub fn set_cursor(&mut self, pos: Position) {
        let pos = Position::new(
            pos.x.min(self.size.width.saturating_sub(1)),
            pos.y.min(self.size.height.saturating_sub(1)),
        );
        if pos != self.cursor {
            self.mark_cursor();
            self.cursor = pos;
            self.mark_cursor();
        }
    }

    pub fn clear(&mut self, kind: ClearType) {
        let Some(i) = self.index(self.cursor) else {
            return;
        };
        let cols = usize::from(self.size.width);
        let row = i - usize::from(self.cursor.x);
        self.erase(match kind {
            ClearType::All => 0..self.slots.len(),
            ClearType::AfterCursor => i..self.slots.len(),
            ClearType::BeforeCursor => 0..i + 1,
            ClearType::CurrentLine => row..row + cols,
            ClearType::UntilNewLine => i..row + cols,
        });
    }

    pub fn scroll(&mut self, rows: Range<u16>, count: u16, up: bool) {
        let start = rows.start.min(self.size.height);
        let end = rows.end.min(self.size.height);
        let lines = count.min(end.saturating_sub(start));
        if lines == 0 {
            return;
        }
        let cols = usize::from(self.size.width);
        let region = usize::from(start) * cols..usize::from(end) * cols;
        let n = usize::from(lines) * cols;
        let slots = &mut self.slots[region.clone()];
        let len = slots.len();
        if up {
            slots.rotate_left(n);
            slots[len - n..].fill_with(Slot::default);
        } else {
            slots.rotate_right(n);
            slots[..n].fill_with(Slot::default);
        }
        for i in region {
            self.damage.mark(i);
        }
    }

    pub fn append_lines(&mut self, count: u16) {
        if count == 0 {
            return;
        }
        let last = self.size.height.saturating_sub(1);
        let overflow = count.saturating_sub(last - self.cursor.y);
        self.scroll(0..self.size.height, overflow, true);
        self.set_cursor(Position::new(
            self.cursor.x.saturating_add(1),
            self.cursor.y.saturating_add(count),
        ));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui_core::{buffer::Buffer, layout::Rect};

    fn clean(cols: u16, rows: u16) -> Grid {
        let mut grid = Grid::new(Size::new(cols, rows));
        grid.finish_frame();
        grid
    }

    fn dirty(grid: &Grid) -> Vec<(u16, u16, &str)> {
        let mut cells: Vec<_> = grid
            .dirty_cells()
            .map(|(pos, cell, _, _)| (pos.x, pos.y, cell.symbol()))
            .collect();
        cells.sort_unstable();
        cells
    }

    #[test]
    fn draws_are_authoritative_and_coalesce_before_flush() {
        let mut grid = clean(80, 24);
        grid.write((79, 12).into(), &Cell::new("a"));
        grid.write((79, 12).into(), &Cell::new("b"));
        assert_eq!(dirty(&grid), [(79, 12, "b")]);
        grid.finish_frame();
        assert!(dirty(&grid).is_empty());
        // An identical cell explicitly sent by Ratatui must still be painted.
        grid.write((79, 12).into(), &Cell::new("b"));
        assert_eq!(dirty(&grid), [(79, 12, "b")]);
    }

    #[test]
    fn wide_graphemes_own_their_spacers_until_overwritten() {
        let mut grid = clean(5, 1);
        let mut previous = Buffer::empty(Rect::new(0, 0, 5, 1));
        previous[(2, 0)].set_symbol("x");
        let mut next = Buffer::empty(previous.area);
        next[(1, 0)].set_symbol("❤️");
        grid.draw(previous.diff_iter(&next));
        assert_eq!(dirty(&grid), [(1, 0, "❤️")]);
        grid.finish_frame();
        grid.set_cursor((2, 0).into());
        grid.show_cursor(true);
        assert_eq!(dirty(&grid), [(1, 0, "❤️")]);
        assert!(grid.dirty_cells().next().unwrap().3);
        grid.finish_frame();
        grid.write((1, 0).into(), &Cell::new("a"));
        assert_eq!(dirty(&grid), [(1, 0, "a"), (2, 0, " ")]);
        grid.write((1, 0).into(), &Cell::new("界"));
        grid.finish_frame();
        grid.write((2, 0).into(), &Cell::new("b"));
        assert_eq!(dirty(&grid), [(1, 0, " "), (2, 0, "b")]);
    }

    #[test]
    fn cursor_changes_only_repaint_visible_positions() {
        let mut grid = clean(5, 2);
        grid.set_cursor((2, 1).into());
        assert!(dirty(&grid).is_empty());
        grid.show_cursor(true);
        grid.finish_frame();
        grid.set_cursor((3, 1).into());
        assert_eq!(dirty(&grid), [(2, 1, " "), (3, 1, " ")]);
        grid.finish_frame();
        grid.show_cursor(true);
        grid.set_cursor((3, 1).into());
        assert!(dirty(&grid).is_empty());
        grid.show_cursor(false);
        assert_eq!(dirty(&grid), [(3, 1, " ")]);
    }

    #[test]
    fn clear_ranges_include_the_cursor() {
        for (kind, expected) in [
            (ClearType::All, 0..12),
            (ClearType::BeforeCursor, 0..7),
            (ClearType::AfterCursor, 6..12),
            (ClearType::CurrentLine, 4..8),
            (ClearType::UntilNewLine, 6..8),
        ] {
            let mut grid = clean(4, 3);
            grid.set_cursor((2, 1).into());
            grid.clear(kind);
            assert_eq!(grid.damage.cells, expected.collect::<Vec<_>>());
            assert_eq!(grid.cursor, Position::new(2, 1));
        }
    }

    #[test]
    fn scrolls_and_appends_only_damage_affected_rows() {
        let mut grid = clean(2, 4);
        for (y, symbol) in ["a", "b", "c", "d"].into_iter().enumerate() {
            grid.write((0, y as u16).into(), &Cell::new(symbol));
        }
        grid.finish_frame();
        grid.scroll(1..3, 1, true);
        assert_eq!(
            dirty(&grid),
            [(0, 1, "c"), (0, 2, " "), (1, 1, " "), (1, 2, " ")]
        );
        grid.finish_frame();
        grid.scroll(1..3, 1, false);
        assert_eq!(
            dirty(&grid),
            [(0, 1, " "), (0, 2, "c"), (1, 1, " "), (1, 2, " ")]
        );
        grid.finish_frame();
        grid.append_lines(3);
        assert!(dirty(&grid).is_empty());
        grid.append_lines(1);
        assert_eq!(grid.cursor, Position::new(1, 3));
        assert_eq!(dirty(&grid)[2], (0, 2, "d"));
        assert_eq!(dirty(&grid).len(), 8);
    }

    #[test]
    fn blinking_tracks_displayed_cells_after_scroll_and_erase() {
        let mut grid = clean(2, 2);
        let mut blink = Cell::new("x");
        blink.modifier = Modifier::RAPID_BLINK;
        grid.write((1, 0).into(), &blink);
        grid.finish_frame();
        grid.advance_blink(Duration::from_millis(250));
        assert_eq!(dirty(&grid), [(1, 0, "x")]);
        grid.scroll(0..2, 1, false);
        grid.finish_frame();
        grid.advance_blink(Duration::from_millis(500));
        assert_eq!(dirty(&grid), [(1, 1, "x")]);
        grid.clear(ClearType::All);
        grid.finish_frame();
        grid.advance_blink(Duration::from_millis(750));
        assert!(dirty(&grid).is_empty());
    }

    #[test]
    fn reallocating_the_surface_repaints_even_at_the_same_grid_size() {
        let mut grid = clean(2, 2);
        grid.write((1, 1).into(), &Cell::new("x"));
        grid.finish_frame();
        grid.resize(Size::new(2, 2));
        assert_eq!(dirty(&grid).len(), 4);
        grid.resize(Size::new(3, 2));
        assert!(dirty(&grid).contains(&(1, 1, "x")));
        grid.resize(Size::ZERO);
        grid.show_cursor(true);
        grid.clear(ClearType::All);
        grid.append_lines(u16::MAX);
        assert!(dirty(&grid).is_empty());
    }
}
