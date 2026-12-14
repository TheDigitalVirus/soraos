//! Paletas do desktop: escura ("lagoon") e clara.

use crate::Color;

#[derive(Clone, Copy, Debug)]
pub struct Theme {
    pub dark: bool,
    /// Janelas e painéis.
    pub surface: Color,
    /// Cartões, botões e campos sobre `surface`.
    pub surface2: Color,
    pub surface3: Color,
    pub border: Color,
    pub text: Color,
    pub dim: Color,
    pub accent: Color,
    /// Fundo de item selecionado.
    pub accent_bg: Color,
    pub on_accent: Color,
    pub danger: Color,
    /// Barra de tarefas (translúcida sobre o papel de parede).
    pub bar: Color,
    pub bar_border: Color,
}

impl Theme {
    pub const fn dark() -> Self {
        Self {
            dark: true,
            surface: Color::hex(0x1e2524),
            surface2: Color::hex(0x2a3332),
            surface3: Color::hex(0x344040),
            border: Color::hex(0x333d3c),
            text: Color::hex(0xe9efee),
            dim: Color::hex(0x9ba7a5),
            accent: Color::hex(0x2fc4ae),
            accent_bg: Color::hex(0x17463f),
            on_accent: Color::hex(0x06201c),
            danger: Color::hex(0xe5566b),
            bar: Color::rgba(0x1a, 0x21, 0x20, 0xf2),
            bar_border: Color::rgba(0x3a, 0x45, 0x44, 0xff),
        }
    }

    pub const fn light() -> Self {
        Self {
            dark: false,
            surface: Color::hex(0xf3f7f6),
            surface2: Color::hex(0xe4ecea),
            surface3: Color::hex(0xd5e0dd),
            border: Color::hex(0xcbd7d4),
            text: Color::hex(0x1b2524),
            dim: Color::hex(0x5d6e6b),
            accent: Color::hex(0x0f9e8a),
            accent_bg: Color::hex(0xcdeee7),
            on_accent: Color::hex(0xffffff),
            danger: Color::hex(0xd43c53),
            bar: Color::rgba(0xf3, 0xf7, 0xf6, 0xf0),
            bar_border: Color::rgba(0xcb, 0xd7, 0xd4, 0xff),
        }
    }
}
