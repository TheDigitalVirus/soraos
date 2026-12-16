//! Primitivas de desenho sobre um buffer BGRA8.

/// Cor RGBA (a mistura usa o alfa; o buffer de destino fica opaco).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Color {
    pub r: u8,
    pub g: u8,
    pub b: u8,
    pub a: u8,
}

impl Color {
    pub const fn rgb(r: u8, g: u8, b: u8) -> Self {
        Self { r, g, b, a: 255 }
    }
    pub const fn rgba(r: u8, g: u8, b: u8, a: u8) -> Self {
        Self { r, g, b, a }
    }
    /// `0xRRGGBB`.
    pub const fn hex(v: u32) -> Self {
        Self::rgb((v >> 16) as u8, (v >> 8) as u8, v as u8)
    }
    pub const fn alpha(self, a: u8) -> Self {
        Self { a, ..self }
    }
    /// Mistura linear com `o` (`t` de 0.0 a 1.0), incluindo o alfa.
    pub fn mix(self, o: Color, t: f32) -> Color {
        let m = |a: u8, b: u8| (a as f32 + (b as f32 - a as f32) * t).round().clamp(0.0, 255.0) as u8;
        Color::rgba(m(self.r, o.r), m(self.g, o.g), m(self.b, o.b), m(self.a, o.a))
    }
}

/// Retângulo em pixels.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct Rect {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}

impl Rect {
    pub const fn new(x: i32, y: i32, w: i32, h: i32) -> Self {
        Self { x, y, w, h }
    }
    pub fn right(&self) -> i32 {
        self.x + self.w
    }
    pub fn bottom(&self) -> i32 {
        self.y + self.h
    }
    pub fn contains(&self, px: i32, py: i32) -> bool {
        px >= self.x && py >= self.y && px < self.right() && py < self.bottom()
    }
    /// Encolhe `d` pixels de cada lado (negativo cresce).
    pub fn inset(&self, d: i32) -> Rect {
        Rect::new(self.x + d, self.y + d, (self.w - 2 * d).max(0), (self.h - 2 * d).max(0))
    }
    pub fn intersect(&self, o: &Rect) -> Rect {
        let x = self.x.max(o.x);
        let y = self.y.max(o.y);
        let r = self.right().min(o.right());
        let b = self.bottom().min(o.bottom());
        Rect::new(x, y, (r - x).max(0), (b - y).max(0))
    }
    pub fn is_empty(&self) -> bool {
        self.w <= 0 || self.h <= 0
    }
}

/// Superfície de desenho: `w * h * 4` bytes BGRA8 com um retângulo de recorte.
pub struct Canvas<'a> {
    px: &'a mut [u8],
    w: i32,
    h: i32,
    clip: Rect,
}

impl<'a> Canvas<'a> {
    pub fn new(px: &'a mut [u8], w: u32, h: u32) -> Self {
        assert_eq!(px.len(), w as usize * h as usize * 4, "buffer BGRA8 do tamanho errado");
        let (w, h) = (w as i32, h as i32);
        Self { px, w, h, clip: Rect::new(0, 0, w, h) }
    }

    pub fn width(&self) -> i32 {
        self.w
    }
    pub fn height(&self) -> i32 {
        self.h
    }
    pub fn bounds(&self) -> Rect {
        Rect::new(0, 0, self.w, self.h)
    }

    /// Restringe o desenho a `r` (dentro do recorte atual); devolve o recorte anterior.
    pub fn set_clip(&mut self, r: Rect) -> Rect {
        let old = self.clip;
        self.clip = r.intersect(&self.bounds());
        old
    }
    pub fn restore_clip(&mut self, old: Rect) {
        self.clip = old;
    }

    /// Lê o pixel (RGB) de volta.
    pub fn get(&self, x: i32, y: i32) -> Option<Color> {
        if x < 0 || y < 0 || x >= self.w || y >= self.h {
            return None;
        }
        let i = (y as usize * self.w as usize + x as usize) * 4;
        Some(Color::rgb(self.px[i + 2], self.px[i + 1], self.px[i]))
    }

    /// Mistura `c` com cobertura `cov` (0..=255) em (x, y), respeitando o recorte.
    #[inline]
    pub fn blend(&mut self, x: i32, y: i32, c: Color, cov: u8) {
        if !self.clip.contains(x, y) {
            return;
        }
        let a = (c.a as u32 * cov as u32 + 127) / 255;
        if a == 0 {
            return;
        }
        let i = (y as usize * self.w as usize + x as usize) * 4;
        if a == 255 {
            self.px[i] = c.b;
            self.px[i + 1] = c.g;
            self.px[i + 2] = c.r;
            self.px[i + 3] = 255;
            return;
        }
        // `d + (s - d) * a / 255`, em i32 para não estourar.
        let m = |d: u8, s: u8| (d as i32 + (s as i32 - d as i32) * a as i32 / 255) as u8;
        self.px[i] = m(self.px[i], c.b);
        self.px[i + 1] = m(self.px[i + 1], c.g);
        self.px[i + 2] = m(self.px[i + 2], c.r);
        self.px[i + 3] = 255;
    }

    /// Preenche `r` (com mistura se `c.a < 255`).
    pub fn fill_rect(&mut self, r: Rect, c: Color) {
        let r = r.intersect(&self.clip);
        if r.is_empty() || c.a == 0 {
            return;
        }
        if c.a == 255 {
            let px = [c.b, c.g, c.r, 255];
            let stride = self.w as usize * 4;
            let (a, b) = (r.x as usize * 4, r.right() as usize * 4);
            let first = r.y as usize * stride;
            for p in self.px[first + a..first + b].chunks_exact_mut(4) {
                p.copy_from_slice(&px);
            }
            for y in r.y + 1..r.bottom() {
                let o = y as usize * stride;
                self.px.copy_within(first + a..first + b, o + a);
            }
        } else {
            for y in r.y..r.bottom() {
                for x in r.x..r.right() {
                    self.blend(x, y, c, 255);
                }
            }
        }
    }

    /// Cobertura (0..=255) do retângulo arredondado `r`/`radius` no pixel (x, y).
    fn rr_cov(r: Rect, radius: f32, x: i32, y: i32) -> u8 {
        let (hw, hh) = (r.w as f32 / 2.0, r.h as f32 / 2.0);
        let (cx, cy) = (r.x as f32 + hw, r.y as f32 + hh);
        let (px, py) = (x as f32 + 0.5 - cx, y as f32 + 0.5 - cy);
        let qx = px.abs() - (hw - radius);
        let qy = py.abs() - (hh - radius);
        let d = (qx.max(0.0).powi(2) + qy.max(0.0).powi(2)).sqrt() + qx.max(qy).min(0.0) - radius;
        ((0.5 - d).clamp(0.0, 1.0) * 255.0) as u8
    }

    /// Retângulo com cantos arredondados (raio `radius`), borda suave.
    pub fn fill_rrect(&mut self, r: Rect, radius: i32, c: Color) {
        let radius = radius.clamp(0, r.w.min(r.h) / 2);
        if radius == 0 {
            return self.fill_rect(r, c);
        }
        let vis = r.intersect(&self.clip);
        if vis.is_empty() || c.a == 0 {
            return;
        }
        // Miolo (sem cantos) em bloco; os cantos pixel a pixel.
        let mid = Rect::new(r.x, r.y + radius, r.w, r.h - 2 * radius);
        self.fill_rect(mid, c);
        let top = Rect::new(r.x + radius, r.y, r.w - 2 * radius, radius);
        self.fill_rect(top, c);
        let bot = Rect::new(r.x + radius, r.bottom() - radius, r.w - 2 * radius, radius);
        self.fill_rect(bot, c);
        let rad = radius as f32;
        for (qx, qy) in [
            (r.x, r.y),
            (r.right() - radius, r.y),
            (r.x, r.bottom() - radius),
            (r.right() - radius, r.bottom() - radius),
        ] {
            for y in qy..qy + radius {
                for x in qx..qx + radius {
                    let cov = Self::rr_cov(r, rad, x, y);
                    self.blend(x, y, c, cov);
                }
            }
        }
    }

    /// Borda de `width` pixels por dentro de `r` (cantos arredondados).
    pub fn stroke_rrect(&mut self, r: Rect, radius: i32, width: i32, c: Color) {
        let vis = r.intersect(&self.clip);
        if vis.is_empty() || c.a == 0 || width <= 0 {
            return;
        }
        let radius = radius.clamp(0, r.w.min(r.h) / 2);
        let inner = r.inset(width);
        let ir = (radius - width).max(0);
        let band = radius.max(width);
        for y in vis.y..vis.bottom() {
            let edge_row = y < r.y + band || y >= r.bottom() - band;
            for x in vis.x..vis.right() {
                let edge = edge_row || x < r.x + band || x >= r.right() - band;
                if !edge {
                    continue;
                }
                let outer = if radius == 0 { 255 } else { Self::rr_cov(r, radius as f32, x, y) };
                let inn = if inner.is_empty() {
                    0
                } else if ir == 0 {
                    if inner.contains(x, y) { 255 } else { 0 }
                } else {
                    Self::rr_cov(inner, ir as f32, x, y)
                };
                let cov = outer.saturating_sub(inn);
                if cov > 0 {
                    self.blend(x, y, c, cov);
                }
            }
        }
    }

    /// Círculo (centro e raio em pixels, fracionários).
    pub fn fill_circle(&mut self, cx: f32, cy: f32, radius: f32, c: Color) {
        let (x0, x1) = ((cx - radius - 1.0).floor() as i32, (cx + radius + 1.0).ceil() as i32);
        let (y0, y1) = ((cy - radius - 1.0).floor() as i32, (cy + radius + 1.0).ceil() as i32);
        for y in y0..y1 {
            for x in x0..x1 {
                let d = ((x as f32 + 0.5 - cx).powi(2) + (y as f32 + 0.5 - cy).powi(2)).sqrt() - radius;
                let cov = ((0.5 - d).clamp(0.0, 1.0) * 255.0) as u8;
                self.blend(x, y, c, cov);
            }
        }
    }

    /// Segmento com espessura `width` e pontas redondas (suavizado). Coordenadas fracionárias.
    pub fn line(&mut self, x0: f32, y0: f32, x1: f32, y1: f32, width: f32, c: Color) {
        let r = width / 2.0;
        let (minx, maxx) = ((x0.min(x1) - r - 1.0).floor() as i32, (x0.max(x1) + r + 1.0).ceil() as i32);
        let (miny, maxy) = ((y0.min(y1) - r - 1.0).floor() as i32, (y0.max(y1) + r + 1.0).ceil() as i32);
        let (dx, dy) = (x1 - x0, y1 - y0);
        let len2 = dx * dx + dy * dy;
        for y in miny..maxy {
            for x in minx..maxx {
                let (px, py) = (x as f32 + 0.5, y as f32 + 0.5);
                let t = if len2 == 0.0 { 0.0 } else { (((px - x0) * dx + (py - y0) * dy) / len2).clamp(0.0, 1.0) };
                let (qx, qy) = (x0 + t * dx, y0 + t * dy);
                let d = ((px - qx).powi(2) + (py - qy).powi(2)).sqrt() - r;
                let cov = ((0.5 - d).clamp(0.0, 1.0) * 255.0) as u8;
                self.blend(x, y, c, cov);
            }
        }
    }

    /// Degradê vertical de `top` a `bottom`.
    pub fn gradient_v(&mut self, r: Rect, top: Color, bottom: Color) {
        let v = r.intersect(&self.clip);
        for y in v.y..v.bottom() {
            let t = if r.h > 1 { (y - r.y) as f32 / (r.h - 1) as f32 } else { 0.0 };
            self.fill_rect(Rect::new(v.x, y, v.w, 1), top.mix(bottom, t));
        }
    }

    /// Sombra suave ao redor de `r` (`blur` pixels, deslocada `dy` para baixo): anéis de alfa
    /// decrescente por fora do retângulo.
    pub fn shadow(&mut self, r: Rect, radius: i32, blur: i32, dy: i32, c: Color) {
        let base = Rect::new(r.x, r.y + dy, r.w, r.h);
        for i in (1..=blur).rev() {
            let t = 1.0 - i as f32 / (blur + 1) as f32;
            let a = (c.a as f32 * t * t / blur as f32 * 2.0).min(255.0) as u8;
            self.fill_rrect(base.inset(-i), radius + i, c.alpha(a));
        }
    }

    /// Copia uma linha de `src` (BGRA8 de `sw` pixels de largura) para o canvas em (x, y).
    pub fn blit(&mut self, x: i32, y: i32, src: &[u8], sw: i32, sh: i32) {
        for row in 0..sh {
            let dy = y + row;
            if dy < self.clip.y || dy >= self.clip.bottom() {
                continue;
            }
            let x0 = x.max(self.clip.x);
            let x1 = (x + sw).min(self.clip.right());
            if x0 >= x1 {
                continue;
            }
            let s = (row as usize * sw as usize + (x0 - x) as usize) * 4;
            let d = (dy as usize * self.w as usize + x0 as usize) * 4;
            let n = (x1 - x0) as usize * 4;
            self.px[d..d + n].copy_from_slice(&src[s..s + n]);
        }
    }
}
