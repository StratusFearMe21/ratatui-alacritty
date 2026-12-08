use ratatui_core::style::Color;

pub(crate) type Rgb = [u8; 3];
pub(crate) const BACKGROUND: Rgb = [0; 3];
pub(crate) const FOREGROUND: Rgb = [224; 3];

// The first sixteen slots are shared by ANSI named and indexed colors.
const ANSI: [Rgb; 16] = [
    [0, 0, 0],
    [205, 0, 0],
    [0, 205, 0],
    [205, 205, 0],
    [0, 0, 238],
    [205, 0, 205],
    [0, 205, 205],
    [229, 229, 229],
    [127, 127, 127],
    [255, 0, 0],
    [0, 255, 0],
    [255, 255, 0],
    [92, 92, 255],
    [255, 0, 255],
    [0, 255, 255],
    [255, 255, 255],
];

pub(crate) fn rgb(color: Color, reset: Rgb) -> Rgb {
    use Color::*;
    let index = match color {
        Reset => return reset,
        Rgb(r, g, b) => return [r, g, b],
        Black => 0,
        Red => 1,
        Green => 2,
        Yellow => 3,
        Blue => 4,
        Magenta => 5,
        Cyan => 6,
        Gray => 7,
        DarkGray => 8,
        LightRed => 9,
        LightGreen => 10,
        LightYellow => 11,
        LightBlue => 12,
        LightMagenta => 13,
        LightCyan => 14,
        White => 15,
        Indexed(i) => i,
    };
    match index {
        0..=15 => ANSI[index as usize],
        16..=231 => {
            let i = index - 16;
            let level = [0, 95, 135, 175, 215, 255];
            [i / 36, (i / 6) % 6, i % 6].map(|v| level[v as usize])
        }
        _ => [8 + (index - 232) * 10; 3],
    }
}
