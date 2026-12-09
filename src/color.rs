use ratatui_core::style::Color;

pub(crate) type Rgb = [u8; 3];
pub(crate) const BACKGROUND: Rgb = LINUX_CONSOLE[0];
pub(crate) const FOREGROUND: Rgb = LINUX_CONSOLE[7];

// Linux virtual-console defaults from drivers/tty/vt/vt.c, in ANSI order.
const LINUX_CONSOLE: [Rgb; 16] = [
    [0x00, 0x00, 0x00],
    [0xaa, 0x00, 0x00],
    [0x00, 0xaa, 0x00],
    [0xaa, 0x55, 0x00],
    [0x00, 0x00, 0xaa],
    [0xaa, 0x00, 0xaa],
    [0x00, 0xaa, 0xaa],
    [0xaa, 0xaa, 0xaa],
    [0x55, 0x55, 0x55],
    [0xff, 0x55, 0x55],
    [0x55, 0xff, 0x55],
    [0xff, 0xff, 0x55],
    [0x55, 0x55, 0xff],
    [0xff, 0x55, 0xff],
    [0x55, 0xff, 0xff],
    [0xff, 0xff, 0xff],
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
        0..=15 => LINUX_CONSOLE[index as usize],
        16..=231 => {
            let i = index - 16;
            let level = [0, 95, 135, 175, 215, 255];
            [i / 36, (i / 6) % 6, i % 6].map(|v| level[v as usize])
        }
        _ => [8 + (index - 232) * 10; 3],
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use Color::*;

    #[test]
    fn named_colors_and_low_indices_match_the_linux_console() {
        let colors = [
            (Black, [0, 0, 0]),
            (Red, [170, 0, 0]),
            (Green, [0, 170, 0]),
            (Yellow, [170, 85, 0]),
            (Blue, [0, 0, 170]),
            (Magenta, [170, 0, 170]),
            (Cyan, [0, 170, 170]),
            (Gray, [170; 3]),
            (DarkGray, [85; 3]),
            (LightRed, [255, 85, 85]),
            (LightGreen, [85, 255, 85]),
            (LightYellow, [255, 255, 85]),
            (LightBlue, [85, 85, 255]),
            (LightMagenta, [255, 85, 255]),
            (LightCyan, [85, 255, 255]),
            (White, [255; 3]),
        ];
        for (index, (color, expected)) in (0..16).zip(colors) {
            assert_eq!(rgb(color, FOREGROUND), expected, "{color:?}");
            assert_eq!(rgb(Indexed(index), BACKGROUND), expected, "index {index}");
        }
        assert_eq!(rgb(Reset, FOREGROUND), [170; 3]);
        assert_eq!(rgb(Reset, BACKGROUND), [0; 3]);
        assert_eq!(rgb(Color::Rgb(12, 34, 56), FOREGROUND), [12, 34, 56]);
    }

    #[test]
    fn upper_indices_follow_the_xterm_cube_and_gray_ramp() {
        let levels = [0, 95, 135, 175, 215, 255];
        let mut index = 16;
        for red in levels {
            for green in levels {
                for blue in levels {
                    assert_eq!(rgb(Indexed(index), FOREGROUND), [red, green, blue]);
                    index += 1;
                }
            }
        }
        for (index, gray) in (232..=255).zip((8..=238).step_by(10)) {
            assert_eq!(rgb(Indexed(index), FOREGROUND), [gray; 3]);
        }
    }
}
