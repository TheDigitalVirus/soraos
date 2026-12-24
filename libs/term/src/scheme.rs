//! Colour schemes: the 16 ANSI colours plus the terminal's own colours, with the vibeOS
//! "Lagoon" dark and light presets. Palette entries 16–255 are the standard xterm cube and
//! grey ramp.

use sora_gfx::Color;

use crate::cell::{PColor, unpack};

/// Colours of a terminal. All colours must be opaque.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Scheme {
    /// Default text colour.
    pub fg: Color,
    /// Default background (also fills the padding).
    pub bg: Color,
    /// Cursor colour.
    pub cursor: Color,
    /// Text drawn on a block cursor.
    pub cursor_text: Color,
    /// Background of selected text.
    pub selection: Color,
    /// Scrollback position indicator.
    pub scrollbar: Color,
    /// ANSI colours 0–15 (black, red, green, yellow, blue, magenta, cyan, white, then the
    /// bright variants).
    pub ansi: [Color; 16],
}

impl Scheme {
    /// Azul-noite: deep blue background, cyan accent `#4CC9F0`.
    pub const fn dark() -> Scheme {
        Scheme {
            fg: Color::hex(0xD3DCF2),
            bg: Color::hex(0x0C1226),
            cursor: Color::hex(0x4CC9F0),
            cursor_text: Color::hex(0x0C1226),
            selection: Color::hex(0x1F3F6B),
            scrollbar: Color::hex(0x4A5A94),
            ansi: [
                Color::hex(0x2A3560), // black
                Color::hex(0xE8716C), // red
                Color::hex(0x8FCB7E), // green
                Color::hex(0xE3C46F), // yellow
                Color::hex(0x7C9CF5), // blue
                Color::hex(0xCC8EDC), // magenta
                Color::hex(0x4CC9F0), // cyan (accent)
                Color::hex(0xC2CAE0), // white
                Color::hex(0x66739F), // bright black
                Color::hex(0xFF8F89), // bright red
                Color::hex(0xAAE59A), // bright green
                Color::hex(0xF4DA8C), // bright yellow
                Color::hex(0xA3BBFA), // bright blue
                Color::hex(0xE0AAEE), // bright magenta
                Color::hex(0x7BD8F5), // bright cyan
                Color::hex(0xF0F4FF), // bright white
            ],
        }
    }

    /// Alvorada: pale blue background, cyan accent `#1273B8`.
    pub const fn light() -> Scheme {
        Scheme {
            fg: Color::hex(0x121A33),
            bg: Color::hex(0xF6F8FF),
            cursor: Color::hex(0x1273B8),
            cursor_text: Color::hex(0xFFFFFF),
            selection: Color::hex(0xCFE6FA),
            scrollbar: Color::hex(0xA3ADCB),
            ansi: [
                Color::hex(0x121A33), // black
                Color::hex(0xC0362F), // red
                Color::hex(0x2F8331), // green
                Color::hex(0x9A6700), // yellow (amber: legible on white)
                Color::hex(0x3A5BC7), // blue
                Color::hex(0x9338A8), // magenta
                Color::hex(0x1273B8), // cyan (accent)
                Color::hex(0x737D9E), // white (mid grey: visible on the light background)
                Color::hex(0x4B5578), // bright black
                Color::hex(0xD9473F), // bright red
                Color::hex(0x3E9A3A), // bright green
                Color::hex(0xB07A00), // bright yellow
                Color::hex(0x5274E0), // bright blue
                Color::hex(0xAD4FC2), // bright magenta
                Color::hex(0x1892D6), // bright cyan
                Color::hex(0x98A1BE), // bright white
            ],
        }
    }

    /// Palette entry `i` (0–255).
    pub fn palette(&self, i: u8) -> Color {
        match i {
            0..=15 => self.ansi[i as usize],
            16..=231 => {
                let v = i - 16;
                let lvl = |n: u8| if n == 0 { 0 } else { 55 + 40 * n };
                Color::rgb(lvl(v / 36), lvl((v / 6) % 6), lvl(v % 6))
            }
            _ => {
                let g = 8 + 10 * (i - 232);
                Color::rgb(g, g, g)
            }
        }
    }

    /// Resolves a packed cell colour; `default` is used for the default colour.
    #[inline]
    pub(crate) fn resolve(&self, c: u32, default: Color) -> Color {
        match unpack(c) {
            PColor::Default => default,
            PColor::Indexed(i) => self.palette(i),
            PColor::Rgb(v) => Color(0xFF00_0000 | v),
        }
    }
}

impl Default for Scheme {
    fn default() -> Self {
        Scheme::dark()
    }
}
