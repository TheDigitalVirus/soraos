//! Animação de boot do SORAOS (I2): um planeta com um satélite em órbita, o nome e uma barra de
//! progresso. Só geometria e retângulos sobre uma [`Surface`] (o kernel entrega o framebuffer),
//! sem relógio nem alocação: o chamador decide o ritmo. Testado no host com uma tela de mentira.
#![no_std]

pub type Rgb = (u8, u8, u8);

/// Fundo (o mesmo do console do kernel, para a transição não piscar).
pub const BG: Rgb = (10, 14, 32);
const ORBIT: Rgb = (40, 60, 110);
const PLANET: Rgb = (70, 120, 230);
const SATELLITE: Rgb = (190, 225, 255);
const TEXT: Rgb = (205, 220, 255);
const BAR_BG: Rgb = (28, 36, 70);
const BAR_FG: Rgb = (90, 160, 255);

/// Quadros da animação (`draw_frame` aceita `0..=FRAMES`).
pub const FRAMES: u32 = 60;

/// Onde o desenho acontece.
pub trait Surface {
    fn width(&self) -> usize;
    fn height(&self) -> usize;
    /// Preenche um retângulo (o que passar da borda é cortado).
    fn fill_rect(&mut self, x: usize, y: usize, w: usize, h: usize, c: Rgb);
}

/// `sin(graus) * 1024`, de 0 a 90.
const SIN: [i32; 91] = [0, 18, 36, 54, 71, 89, 107, 125, 143, 160, 178, 195, 213, 230, 248, 265, 282, 299, 316, 333, 350, 367, 384, 400, 416, 433, 449, 465, 481, 496, 512, 527, 543, 558, 573, 587, 602, 616, 630, 644, 658, 672, 685, 698, 711, 724, 737, 749, 761, 773, 784, 796, 807, 818, 828, 839, 849, 859, 868, 878, 887, 896, 904, 912, 920, 928, 935, 943, 949, 956, 962, 968, 974, 979, 984, 989, 994, 998, 1002, 1005, 1008, 1011, 1014, 1016, 1018, 1020, 1022, 1023, 1023, 1024, 1024];

/// Seno e cosseno de `deg` (qualquer inteiro), vezes 1024.
pub fn sin_cos(deg: i32) -> (i32, i32) {
    let d = deg.rem_euclid(360);
    let sin_q = |a: i32| -> i32 {
        match a {
            0..=90 => SIN[a as usize],
            91..=180 => SIN[(180 - a) as usize],
            181..=270 => -SIN[(a - 180) as usize],
            _ => -SIN[(360 - a) as usize],
        }
    };
    (sin_q(d), sin_q((d + 90) % 360))
}

/// Posição do satélite no quadro `t` (relativa ao centro), com a órbita de raio `r`: duas voltas.
pub fn orbit(t: u32, r: i32) -> (i32, i32) {
    polar(t as i32 * 12 - 90, r)
}

fn polar(deg: i32, r: i32) -> (i32, i32) {
    let (s, c) = sin_cos(deg);
    ((c * r) / 1024, (s * r) / 1024)
}

/// Brilho (0..=255): entra em 12 quadros.
pub fn brightness(t: u32) -> u32 {
    (t * 255 / 12).min(255)
}

/// Largura preenchida da barra de `total` pixels.
pub fn bar_fill(t: u32, total: usize) -> usize {
    total * t.min(FRAMES) as usize / FRAMES as usize
}

fn mix(c: Rgb, b: u32) -> Rgb {
    let m = |bg: u8, fg: u8| {
        let (bg, fg) = (bg as i32, fg as i32);
        (bg + (fg - bg) * b as i32 / 255) as u8
    };
    (m(BG.0, c.0), m(BG.1, c.1), m(BG.2, c.2))
}

fn disc(s: &mut dyn Surface, cx: i32, cy: i32, r: i32, c: Rgb) {
    for dy in -r..=r {
        // Meia largura da linha: o maior dx com dx² + dy² <= r².
        let mut dx = r;
        while dx * dx + dy * dy > r * r {
            dx -= 1;
        }
        let (x, y) = (cx - dx, cy + dy);
        if x >= 0 && y >= 0 {
            s.fill_rect(x as usize, y as usize, (2 * dx + 1) as usize, 1, c);
        }
    }
}

/// Letras do nome, 5x7 (um bit por coluna, bit 4 = esquerda).
const GLYPHS: [(char, [u8; 7]); 4] = [
    ('S', [0b01111, 0b10000, 0b10000, 0b01110, 0b00001, 0b00001, 0b11110]),
    ('O', [0b01110, 0b10001, 0b10001, 0b10001, 0b10001, 0b10001, 0b01110]),
    ('R', [0b11110, 0b10001, 0b10001, 0b11110, 0b10100, 0b10010, 0b10001]),
    ('A', [0b01110, 0b10001, 0b10001, 0b11111, 0b10001, 0b10001, 0b10001]),
];
const NAME: &str = "SORAOS";

fn glyph(c: char) -> &'static [u8; 7] {
    GLYPHS.iter().find(|(g, _)| *g == c).map_or(&GLYPHS[1].1, |(_, b)| b)
}

/// Escala do desenho para a altura da tela.
fn scale(h: usize) -> usize {
    (h / 140).clamp(2, 8)
}

/// Geometria do quadro: (centro x, centro y, raio da órbita, escala, y do nome, y da barra).
fn layout(w: usize, h: usize) -> (i32, i32, i32, usize, usize, usize) {
    let k = scale(h);
    let r = (28 * k / 2) as i32 + 14;
    let cy = (h / 2) as i32 - (r / 2) - 4 * k as i32;
    let name_y = (cy + r) as usize + 10 * k;
    let bar_y = name_y + 7 * k + 8 * k;
    (w as i32 / 2, cy, r, k, name_y, bar_y)
}

/// Centro do planeta (e da órbita) numa tela `w`×`h`.
pub fn planet_center(w: usize, h: usize) -> (usize, usize) {
    let (cx, cy, ..) = layout(w, h);
    (cx.max(0) as usize, cy.max(0) as usize)
}

/// Largura da barra de progresso.
pub fn bar_width(w: usize, h: usize) -> usize {
    (35 * scale(h)).min(w)
}

/// Limpa a área do desenho (use ao terminar).
pub fn clear(s: &mut dyn Surface) {
    let (w, h) = (s.width(), s.height());
    s.fill_rect(0, 0, w, h, BG);
}

/// Desenha o quadro `t` (`0..=FRAMES`). Apaga só a área da animação.
pub fn draw_frame(s: &mut dyn Surface, t: u32) {
    let (w, h) = (s.width(), s.height());
    if w < 64 || h < 64 {
        return;
    }
    let t = t.min(FRAMES);
    let b = brightness(t);
    let (cx, cy, r, k, name_y, bar_y) = layout(w, h);
    // Área da animação: do topo da órbita ao fim da barra.
    let top = (cy - r - 8).max(0) as usize;
    let left = (cx - r - 8 - 4 * k as i32).max(0) as usize;
    let width = (2 * (r + 8) + 8 * k as i32) as usize;
    s.fill_rect(left, top, width, bar_y + 4 * k - top, BG);

    // Órbita: um ponto a cada 3 graus.
    for deg in (0..360).step_by(3) {
        let (dx, dy) = polar(deg, r);
        let (x, y) = (cx + dx, cy + dy);
        if x >= 1 && y >= 1 {
            s.fill_rect(x as usize - 1, y as usize - 1, 2, 2, mix(ORBIT, b));
        }
    }
    // Planeta e satélite com rastro.
    disc(s, cx, cy, (r / 4).max(6), mix(PLANET, b));
    for i in (0..6).rev() {
        if t < i as u32 {
            continue;
        }
        let (dx, dy) = orbit(t - i as u32, r);
        let size = 6 - i;
        let c = mix(SATELLITE, b * (6 - i as u32) / 6);
        disc(s, cx + dx, cy + dy, size.max(1), c);
    }
    // Nome centrado.
    let text_w = NAME.len() * 6 * k - k;
    let x0 = (w.saturating_sub(text_w)) / 2;
    for (i, ch) in NAME.chars().enumerate() {
        let rows = glyph(ch);
        for (ry, row) in rows.iter().enumerate() {
            for col in 0..5 {
                if row >> (4 - col) & 1 == 1 {
                    s.fill_rect(x0 + (i * 6 + col) * k, name_y + ry * k, k, k, mix(TEXT, b));
                }
            }
        }
    }
    // Barra de progresso.
    let bw = bar_width(w, h);
    let bx = (w - bw) / 2;
    s.fill_rect(bx, bar_y, bw, k, mix(BAR_BG, b));
    s.fill_rect(bx, bar_y, bar_fill(t, bw), k, mix(BAR_FG, b));
}

#[cfg(test)]
mod tests {
    extern crate std;
    use std::vec;
    use std::vec::Vec;

    use super::*;

    struct Screen {
        w: usize,
        h: usize,
        px: Vec<Rgb>,
    }
    impl Screen {
        fn new(w: usize, h: usize) -> Self {
            Self { w, h, px: vec![BG; w * h] }
        }
        fn at(&self, x: usize, y: usize) -> Rgb {
            self.px[y * self.w + x]
        }
        fn lit(&self) -> usize {
            self.px.iter().filter(|p| **p != BG).count()
        }
    }
    impl Surface for Screen {
        fn width(&self) -> usize {
            self.w
        }
        fn height(&self) -> usize {
            self.h
        }
        fn fill_rect(&mut self, x: usize, y: usize, w: usize, h: usize, c: Rgb) {
            for yy in y..(y + h).min(self.h) {
                for xx in x..(x + w).min(self.w) {
                    self.px[yy * self.w + xx] = c;
                }
            }
        }
    }

    #[test]
    fn sine_table() {
        assert_eq!(sin_cos(0), (0, 1024));
        assert_eq!(sin_cos(90), (1024, 0));
        assert_eq!(sin_cos(180), (0, -1024));
        assert_eq!(sin_cos(270), (-1024, 0));
        assert_eq!(sin_cos(-90), (-1024, 0));
        assert_eq!(sin_cos(450), sin_cos(90));
        let (s, c) = sin_cos(30);
        assert_eq!((s, c), (512, 887));
        // Identidade: sin² + cos² ≈ 1.
        for d in 0..360 {
            let (s, c) = sin_cos(d);
            let n = s * s + c * c;
            assert!((n - 1024 * 1024).abs() < 4096, "{d}: {n}");
        }
    }

    #[test]
    fn satellite_starts_at_the_top_and_does_two_turns() {
        assert_eq!(orbit(0, 100), (0, -100));
        // Meia volta (embaixo) no quadro 15 e a volta inteira no 30.
        assert_eq!(orbit(15, 100), (0, 100));
        assert_eq!(orbit(30, 100), (0, -100));
        assert_eq!(orbit(FRAMES, 100), orbit(0, 100));
    }

    #[test]
    fn fade_and_bar() {
        assert_eq!(brightness(0), 0);
        assert_eq!(brightness(12), 255);
        assert_eq!(brightness(FRAMES), 255);
        assert_eq!(bar_fill(0, 200), 0);
        assert_eq!(bar_fill(FRAMES / 2, 200), 100);
        assert_eq!(bar_fill(FRAMES, 200), 200);
        assert_eq!(bar_fill(FRAMES + 50, 200), 200);
    }

    #[test]
    fn first_frame_is_dark_and_last_is_complete() {
        let mut s = Screen::new(1024, 768);
        draw_frame(&mut s, 0);
        // Brilho 0: tudo na cor do fundo.
        assert_eq!(s.lit(), 0);
        draw_frame(&mut s, FRAMES);
        assert!(s.lit() > 500);
        let (w, h) = (s.w, s.h);
        let (cx, cy, ..) = layout(w, h);
        assert_eq!(planet_center(w, h), (cx as usize, cy as usize));
        // O planeta ocupa o centro da órbita; a barra termina cheia.
        assert_eq!(s.at(cx as usize, cy as usize), PLANET);
        let (.., bar_y) = layout(w, h);
        let bw = bar_width(w, h);
        assert_eq!(s.at((w - bw) / 2 + bw - 1, bar_y), BAR_FG);
    }

    #[test]
    fn frames_do_not_leave_the_animation_area_dirty() {
        let mut s = Screen::new(800, 600);
        for t in 0..=FRAMES {
            draw_frame(&mut s, t);
        }
        // Um canto longe da animação continua no fundo.
        assert_eq!(s.at(2, 2), BG);
        assert_eq!(s.at(797, 597), BG);
        clear(&mut s);
        assert_eq!(s.lit(), 0);
    }

    #[test]
    fn small_screens_are_ignored() {
        let mut s = Screen::new(32, 32);
        draw_frame(&mut s, 10);
        assert_eq!(s.lit(), 0);
    }

    #[test]
    fn every_size_draws_inside_the_screen() {
        for (w, h) in [(640, 480), (800, 600), (1280, 720), (1920, 1080), (3840, 2160)] {
            let mut s = Screen::new(w, h);
            for t in [0, 7, 30, FRAMES] {
                draw_frame(&mut s, t);
            }
            assert!(s.lit() > 0, "{w}x{h}");
        }
    }
}
