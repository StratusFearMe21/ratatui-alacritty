mod atlas;
mod gpu;

use std::{collections::HashMap, io, sync::Arc};

use glow::{Context, HasContext};
use ratatui_core::{
    buffer::Cell,
    layout::{Position, Size},
    style::Modifier,
};

use crate::{
    color::{BACKGROUND, FOREGROUND, rgb},
    font::Fonts,
    grid::Grid,
};
use atlas::{Atlas, Glyph};
use gpu::{Pipeline, Quad, Surface};

// Keep submission order for overlapping marks. Solid rectangles can share the
// current glyph texture, so a page change is the only reason to split a run.
#[derive(Default)]
struct Batch {
    quads: Vec<Quad>,
    pages: Vec<(usize, usize)>, // (first instance, atlas page)
}

impl Batch {
    fn glyph(&mut self, page: usize, quad: Quad) {
        if self.pages.last().map_or(0, |&(_, p)| p) != page {
            self.pages.push((self.quads.len(), page));
        }
        self.quads.push(quad);
    }

    fn draw(&self, gl: &Context, pipeline: &Pipeline, atlas: &Atlas) {
        let (mut start, mut page) = (0, 0);
        for &(end, next_page) in &self.pages {
            pipeline.draw(gl, atlas.texture(page), &self.quads[start..end]);
            start = end;
            page = next_page;
        }
        pipeline.draw(gl, atlas.texture(page), &self.quads[start..]);
    }
}

pub(crate) struct Renderer {
    pub(super) gl: Arc<Context>,
    pipeline: Pipeline,
    surface: Option<Surface>,
    atlas: Atlas,
    glyphs: [HashMap<String, Vec<Glyph>>; 4],
    pub fonts: Fonts,
    pub pixels: Size,
    batch: Batch,
}

fn prepare_uploads(gl: &Context) {
    unsafe {
        gl.active_texture(glow::TEXTURE0);
        gl.bind_buffer(glow::PIXEL_UNPACK_BUFFER, None);
        gl.pixel_store_i32(glow::UNPACK_ALIGNMENT, 1);
        for param in [
            glow::UNPACK_ROW_LENGTH,
            glow::UNPACK_SKIP_ROWS,
            glow::UNPACK_SKIP_PIXELS,
        ] {
            gl.pixel_store_i32(param, 0);
        }
    }
}

impl Renderer {
    pub fn new(gl: Arc<Context>, fonts: Fonts, pixels: Size) -> io::Result<Self> {
        let pipeline = Pipeline::new(&gl)?;
        prepare_uploads(&gl);
        let atlas = Atlas::new(&gl)?;
        let mut this = Self {
            gl,
            pipeline,
            surface: None,
            atlas,
            fonts,
            pixels: Size::ZERO,
            glyphs: Default::default(),
            batch: Batch::default(),
        };
        this.resize(pixels)?;
        Ok(this)
    }

    pub fn resize(&mut self, pixels: Size) -> io::Result<()> {
        if self.pixels != pixels {
            prepare_uploads(&self.gl);
            self.surface = if pixels.area() == 0 {
                None
            } else {
                Some(Surface::new(&self.gl, pixels)?)
            };
            self.pixels = pixels;
        }
        Ok(())
    }

    pub fn grid_size(&self) -> Size {
        let cell = self.fonts.metrics.cell;
        Size::new(
            self.pixels.width / cell.width,
            self.pixels.height / cell.height,
        )
    }

    fn queue_cell(
        &mut self,
        pos: Position,
        cell: &Cell,
        span: u16,
        cursor: bool,
        hidden_flags: Modifier,
    ) -> io::Result<()> {
        let metrics = self.fonts.metrics;
        let cell_w = f32::from(metrics.cell.width);
        let cell_h = f32::from(metrics.cell.height);
        let x = f32::from(pos.x) * cell_w;
        let y = f32::from(pos.y) * cell_h;
        let width = f32::from(span) * cell_w;
        let rect = [x, y, width, cell_h];
        let flags = cell.modifier;
        let mut fg = rgb(cell.fg, FOREGROUND);
        let mut bg = rgb(cell.bg, BACKGROUND);
        if flags.contains(Modifier::DIM) {
            fg = fg.map(|c| (u16::from(c) * 2 / 3) as u8);
        }
        if flags.contains(Modifier::REVERSED) ^ cursor {
            std::mem::swap(&mut fg, &mut bg);
        }
        self.batch.quads.push(Quad::solid(rect, bg));
        if flags.intersects(hidden_flags) {
            return Ok(());
        }
        let text = cell.symbol();
        if text != " " && !text.is_empty() {
            let variant = usize::from(flags.contains(Modifier::BOLD))
                + 2 * usize::from(flags.contains(Modifier::ITALIC));
            let cache = &mut self.glyphs[variant];
            if !cache.contains_key(text) {
                let images = self.fonts.rasterize(text, variant)?;
                let glyphs = images
                    .into_iter()
                    .map(|img| self.atlas.insert(&self.gl, img))
                    .collect::<io::Result<_>>()?;
                cache.insert(text.to_owned(), glyphs);
            }
            for glyph in &cache[text] {
                if let Some(quad) = glyph.quad(rect, metrics.baseline, fg) {
                    self.batch.glyph(glyph.page, quad);
                }
            }
        }
        for (flag, offset, color) in [
            (
                Modifier::UNDERLINED,
                metrics.underline,
                rgb(cell.underline_color, fg),
            ),
            (Modifier::CROSSED_OUT, metrics.strikeout, fg),
        ] {
            if flags.contains(flag) {
                self.batch.quads.push(Quad::solid(
                    [x, y + f32::from(offset), width, f32::from(metrics.stroke)],
                    color,
                ));
            }
        }
        Ok(())
    }

    pub fn flush(&mut self, grid: &Grid) -> io::Result<()> {
        if self.surface.is_none() {
            return Ok(());
        }
        self.batch.quads.clear();
        self.batch.pages.clear();
        prepare_uploads(&self.gl);
        for (pos, cell, span, cursor) in grid.dirty_cells() {
            self.queue_cell(pos, cell, span, cursor, grid.hidden)?;
        }
        let surface = self.surface.as_ref().unwrap();
        let gl = &self.gl;
        self.pipeline.begin(gl, self.pixels);
        unsafe {
            if !self.batch.quads.is_empty() {
                gl.bind_framebuffer(glow::DRAW_FRAMEBUFFER, Some(surface.fbo.id));
                self.batch.draw(gl, &self.pipeline, &self.atlas);
            }
            // Default framebuffer contents can be discarded after every swap (and
            // after browser composition). Present even when no cell was dirty.
            gl.bind_framebuffer(glow::DRAW_FRAMEBUFFER, None);
            gl.disable(glow::BLEND);
            let rect = [0., 0., self.pixels.width.into(), self.pixels.height.into()];
            let present = Quad {
                rect,
                uv: [0., 1., 1., -1.],
                kind: 2.,
                color: [255; 4],
            };
            self.pipeline.draw(gl, surface.color.id, &[present]);
            gl.bind_texture(glow::TEXTURE_2D, None);
            gl.bind_vertex_array(None);
            gl.bind_buffer(glow::ARRAY_BUFFER, None);
            gl.use_program(None);
            gl.flush();
        }
        gpu::check_error(gl, "rendering the terminal")
    }
}
