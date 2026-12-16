//! Texto suave: Inter (Regular e SemiBold, subconjunto Latin embutido) com cache de glifos.

use std::collections::HashMap;

use fontdue::{Font, FontSettings, Metrics};

use crate::kit::{Canvas, Color, Rect};

static REGULAR: &[u8] = include_bytes!("../../assets/Inter-Regular.subset.otf");
static SEMIBOLD: &[u8] = include_bytes!("../../assets/Inter-SemiBold.subset.otf");

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Weight {
    Regular,
    SemiBold,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Align {
    Left,
    Center,
    Right,
}

/// Fontes carregadas e o cache de glifos rasterizados.
pub struct Fonts {
    regular: Font,
    semi: Font,
    cache: HashMap<(Weight, char, u32), (Metrics, Vec<u8>)>,
}

impl Default for Fonts {
    fn default() -> Self {
        Self::new()
    }
}

impl Fonts {
    pub fn new() -> Self {
        let load = |b: &[u8]| Font::from_bytes(b, FontSettings::default()).expect("fonte embutida válida");
        Self { regular: load(REGULAR), semi: load(SEMIBOLD), cache: HashMap::new() }
    }

    fn font(&self, w: Weight) -> &Font {
        match w {
            Weight::Regular => &self.regular,
            Weight::SemiBold => &self.semi,
        }
    }

    fn glyph(&mut self, w: Weight, ch: char, size: f32) -> &(Metrics, Vec<u8>) {
        let key = (w, ch, (size * 10.0) as u32);
        if !self.cache.contains_key(&key) {
            let g = self.font(w).rasterize(ch, size);
            self.cache.insert(key, g);
        }
        &self.cache[&key]
    }

    /// Largura do texto, em pixels.
    pub fn measure(&mut self, w: Weight, size: f32, text: &str) -> i32 {
        let mut x = 0.0;
        for ch in text.chars() {
            x += self.glyph(w, ch, size).0.advance_width;
        }
        x.round() as i32
    }

    /// Corta `text` com reticências para caber em `max_w` pixels.
    pub fn fit(&mut self, w: Weight, size: f32, text: &str, max_w: i32) -> String {
        if self.measure(w, size, text) <= max_w {
            return text.to_string();
        }
        let mut s: String = text.to_string();
        while !s.is_empty() {
            s.pop();
            let t = format!("{}…", s.trim_end());
            if self.measure(w, size, &t) <= max_w {
                return t;
            }
        }
        String::new()
    }

    /// Desenha com a linha de base em `baseline`; devolve a largura desenhada.
    pub fn draw(&mut self, cv: &mut Canvas, w: Weight, size: f32, x: i32, baseline: i32, text: &str, c: Color) -> i32 {
        let mut pen = x as f32;
        for ch in text.chars() {
            let (m, bmp) = {
                let g = self.glyph(w, ch, size);
                (g.0, g.1.clone())
            };
            let gx = pen.round() as i32 + m.xmin;
            let gy = baseline - m.ymin - m.height as i32;
            for row in 0..m.height {
                for col in 0..m.width {
                    let cov = bmp[row * m.width + col];
                    if cov != 0 {
                        cv.blend(gx + col as i32, gy + row as i32, c, cov);
                    }
                }
            }
            pen += m.advance_width;
        }
        (pen - x as f32).round() as i32
    }

    /// Desenha dentro de `r`, centralizado na vertical (pelas maiúsculas) e alinhado na horizontal.
    pub fn draw_in(&mut self, cv: &mut Canvas, r: Rect, align: Align, w: Weight, size: f32, text: &str, c: Color) {
        let width = self.measure(w, size, text);
        let x = match align {
            Align::Left => r.x,
            Align::Center => r.x + (r.w - width) / 2,
            Align::Right => r.right() - width,
        };
        let baseline = r.y + r.h / 2 + (size * 0.365).round() as i32;
        let old = cv.set_clip(r);
        self.draw(cv, w, size, x, baseline, text, c);
        cv.restore_clip(old);
    }
}
