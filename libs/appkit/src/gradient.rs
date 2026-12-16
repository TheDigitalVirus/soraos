//! Degradê animado: faixas verticais que mudam de cor com o tempo, em laço contínuo até fechar a
//! janela (o app `gradient` original, de 8 quadros, continua sendo a amostra de conformidade).

use sora_ui::kit::{Canvas, Color, Fonts, Rect, Theme};

use crate::host::Host;
use crate::input::{Input, hid};
use crate::{Flow, Window};

const W: i32 = 480;
const H: i32 = 320;
const BANDS: i32 = 48;
const FRAME_MS: u32 = 50;

#[derive(Default)]
pub struct Gradient {
    /// Fase em milésimos de volta.
    phase: u32,
    paused: bool,
}

/// Cor do degradê no ponto `u` (0..1000) com a fase `p` (0..1000): ciclo suave entre três tons.
pub fn tone(u: u32, p: u32) -> Color {
    let tri = |x: u32| -> u32 {
        let x = x % 1000;
        if x < 500 { x * 2 } else { (1000 - x) * 2 }
    };
    let r = tri(u + p) * 255 / 1000;
    let g = tri(u + p + 333) * 255 / 1000;
    let b = tri(u + p + 667) * 255 / 1000;
    Color::rgb(r as u8, g as u8, b as u8)
}

impl Gradient {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn phase(&self) -> u32 {
        self.phase
    }
}

impl Window for Gradient {
    fn title(&self) -> String {
        "Gradiente".into()
    }

    fn size(&self) -> (u32, u32) {
        (W as u32, H as u32)
    }

    fn tick_ms(&self) -> Option<u32> {
        Some(FRAME_MS)
    }

    fn start(&mut self, host: &mut dyn Host) {
        host.log("gradiente: animação contínua");
    }

    fn event(&mut self, ev: Input, _host: &mut dyn Host) -> Flow {
        match ev {
            Input::Close => Flow::Quit,
            Input::Key { code: hid::ESC, .. } => Flow::Quit,
            Input::Key { code: hid::SPACE, .. } | Input::PointerDown { button: 1, .. } => {
                self.paused = !self.paused;
                Flow::Redraw
            }
            _ => Flow::Idle,
        }
    }

    fn tick(&mut self, _host: &mut dyn Host) -> Flow {
        if self.paused {
            return Flow::Idle;
        }
        self.phase = (self.phase + 6) % 1000;
        Flow::Redraw
    }

    fn draw(&mut self, cv: &mut Canvas, _fonts: &mut Fonts, _t: &Theme, _host: &dyn Host) {
        let bw = W / BANDS + 1;
        for i in 0..BANDS {
            let u = (i as u32) * 1000 / BANDS as u32;
            let top = tone(u, self.phase);
            let bottom = tone(u + 250, 1000 - self.phase);
            cv.gradient_v(Rect::new(i * W / BANDS, 0, bw, H), top, bottom);
        }
        // Uma bola que passeia: marca o movimento mesmo quando as cores variam pouco.
        let x = (W / 2) as f32 + (W as f32 * 0.35) * ((self.phase as f32 / 1000.0) * std::f32::consts::TAU).sin();
        let y = (H / 2) as f32 + (H as f32 * 0.25) * ((self.phase as f32 / 500.0) * std::f32::consts::TAU).cos();
        cv.fill_circle(x, y, 22.0, Color::rgba(255, 255, 255, 170));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct H0;
    impl Host for H0 {
        fn wall_secs(&self) -> u64 {
            0
        }
        fn monotonic_ms(&self) -> u64 {
            0
        }
    }

    #[test]
    fn animates_pauses_and_quits() {
        let (mut g, mut h) = (Gradient::new(), H0);
        assert_eq!(g.tick(&mut h), Flow::Redraw);
        let p = g.phase();
        assert!(p > 0);
        g.event(Input::Key { code: hid::SPACE, ch: None, shift: false, ctrl: false, alt: false }, &mut h);
        assert_eq!(g.tick(&mut h), Flow::Idle);
        assert_eq!(g.phase(), p);
        for _ in 0..400 {
            g.paused = false;
            g.tick(&mut h);
        }
        assert!(g.phase() < 1000);
        assert_eq!(g.event(Input::Close, &mut h), Flow::Quit);
    }

    #[test]
    fn frames_differ_over_time() {
        let (w, hh) = Gradient::new().size();
        let mut px = vec![0u8; (w * hh * 4) as usize];
        let (mut a, mut h) = (Gradient::new(), H0);
        let mut fonts = Fonts::new();
        let theme = Theme::dark();
        a.draw(&mut Canvas::new(&mut px, w, hh), &mut fonts, &theme, &h);
        let first = px.clone();
        for _ in 0..20 {
            a.tick(&mut h);
        }
        a.draw(&mut Canvas::new(&mut px, w, hh), &mut fonts, &theme, &h);
        assert_ne!(first, px);
    }
}
