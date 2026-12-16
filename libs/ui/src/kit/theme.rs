//! Identidade visual do SORAOS (I1, ADR-034): paletas "azul-noite" (escura, a padrão) e "alvorada"
//! (clara), mais os tokens de forma (raios e espaçamentos) e de texto.
//!
//! A escura parte do fundo da animação de boot (`#0a0e20`) e tem o ciano orbital como acento; a
//! clara é a mesma família com o fundo lavado. Os apps só leem o [`Theme`]: nada de cor solta nos
//! apps do SORAOS.

use crate::kit::Color;

/// Raios de canto (px).
pub mod radius {
    /// Campos, botões pequenos.
    pub const S: i32 = 7;
    /// Cartões e itens de lista.
    pub const M: i32 = 11;
    /// Janelas, painéis e o lançador.
    pub const L: i32 = 17;
}

/// Espaçamentos (px), da menor para a maior unidade.
pub mod space {
    pub const XS: i32 = 4;
    pub const S: i32 = 8;
    pub const M: i32 = 12;
    pub const L: i32 = 16;
    pub const XL: i32 = 24;
}

/// Tamanhos de texto (pt) usados pelos apps.
pub mod type_scale {
    pub const CAPTION: f32 = 12.0;
    pub const BODY: f32 = 14.0;
    pub const TITLE: f32 = 17.0;
    pub const HEADING: f32 = 22.0;
}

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
    /// Aviso (carga alta, atenção).
    pub warn: Color,
    /// Fundo de campos de texto.
    pub field: Color,
    /// Barra de tarefas (translúcida sobre o papel de parede).
    pub bar: Color,
    pub bar_border: Color,
    /// Papel de parede: topo, base e brilho (canto superior direito).
    pub wall_top: Color,
    pub wall_bottom: Color,
    pub wall_glow: Color,
    /// Anéis e satélite do papel de parede.
    pub orbit: Color,
}

impl Theme {
    /// "Azul-noite": o tema padrão.
    pub const fn dark() -> Self {
        Self {
            dark: true,
            surface: Color::hex(0x121a33),
            surface2: Color::hex(0x1b2545),
            surface3: Color::hex(0x26325a),
            border: Color::hex(0x2a3560),
            text: Color::hex(0xe6edff),
            dim: Color::hex(0x93a0c8),
            accent: Color::hex(0x4cc9f0),
            accent_bg: Color::hex(0x143a5c),
            on_accent: Color::hex(0x03121c),
            danger: Color::hex(0xf0647d),
            warn: Color::hex(0xf2b84b),
            field: Color::hex(0x0c1226),
            bar: Color::rgba(0x0d, 0x13, 0x29, 0xf2),
            bar_border: Color::rgba(0x2a, 0x35, 0x60, 0xff),
            wall_top: Color::hex(0x070b1c),
            wall_bottom: Color::hex(0x101b44),
            wall_glow: Color::hex(0x1d4e8f),
            orbit: Color::hex(0x4cc9f0),
        }
    }

    /// "Alvorada": a mesma família, clara.
    pub const fn light() -> Self {
        Self {
            dark: false,
            surface: Color::hex(0xf3f6ff),
            surface2: Color::hex(0xe3e9fa),
            surface3: Color::hex(0xd2dbf3),
            border: Color::hex(0xc4cfec),
            text: Color::hex(0x121a33),
            dim: Color::hex(0x5a6890),
            accent: Color::hex(0x1273b8),
            accent_bg: Color::hex(0xcfe6fa),
            on_accent: Color::hex(0xffffff),
            danger: Color::hex(0xd43c53),
            warn: Color::hex(0xc98a12),
            field: Color::hex(0xffffff),
            bar: Color::rgba(0xf3, 0xf6, 0xff, 0xf0),
            bar_border: Color::rgba(0xc4, 0xcf, 0xec, 0xff),
            wall_top: Color::hex(0xcfdcf7),
            wall_bottom: Color::hex(0xe6f0ff),
            wall_glow: Color::hex(0x9fc4f0),
            orbit: Color::hex(0x1273b8),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Luminância relativa (WCAG) de uma cor opaca.
    fn lum(c: Color) -> f32 {
        let f = |v: u8| {
            let v = v as f32 / 255.0;
            if v <= 0.03928 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) }
        };
        0.2126 * f(c.r) + 0.7152 * f(c.g) + 0.0722 * f(c.b)
    }

    fn contrast(a: Color, b: Color) -> f32 {
        let (x, y) = (lum(a), lum(b));
        (x.max(y) + 0.05) / (x.min(y) + 0.05)
    }

    #[test]
    fn text_is_readable_on_every_surface() {
        for t in [Theme::dark(), Theme::light()] {
            for bg in [t.surface, t.surface2, t.surface3, t.field] {
                assert!(contrast(t.text, bg) >= 7.0, "texto sobre {bg:?}: {}", contrast(t.text, bg));
            }
            // O texto secundário ainda passa no mínimo de 4,5:1 (WCAG AA) sobre as superfícies.
            for bg in [t.surface, t.surface2, t.field] {
                assert!(contrast(t.dim, bg) >= 4.5, "dim sobre {bg:?}: {}", contrast(t.dim, bg));
            }
        }
    }

    #[test]
    fn accent_works_as_a_fill_and_as_text() {
        for t in [Theme::dark(), Theme::light()] {
            assert!(contrast(t.on_accent, t.accent) >= 4.5, "{}", contrast(t.on_accent, t.accent));
            assert!(contrast(t.accent, t.surface) >= 3.0, "{}", contrast(t.accent, t.surface));
            assert!(contrast(t.text, t.accent_bg) >= 4.5);
        }
    }

    #[test]
    fn dark_theme_matches_the_boot_animation() {
        // O fundo da animação de boot é #0a0e20: o papel de parede escuro parte de algo muito próximo.
        let top = Theme::dark().wall_top;
        assert!((top.r as i32 - 0x0a).abs() <= 6 && (top.g as i32 - 0x0e).abs() <= 6 && (top.b as i32 - 0x20).abs() <= 20);
    }

    #[test]
    fn tokens_are_ordered() {
        assert!(radius::S < radius::M && radius::M < radius::L);
        assert!(space::XS < space::S && space::S < space::M && space::M < space::L && space::L < space::XL);
        assert!(type_scale::CAPTION < type_scale::BODY && type_scale::BODY < type_scale::TITLE && type_scale::TITLE < type_scale::HEADING);
    }
}
