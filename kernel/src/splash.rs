//! Animação de boot (I2): o desenho é do crate `sora-splash`; aqui só o framebuffer e o ritmo.
//!
//! Toca no boot de hardware (`hw::run`), antes do console aparecer; nos gates ela roda sem pausas
//! (`BOOT splash`) só para provar que termina e devolve o framebuffer ao console.

use sora_splash::{FRAMES, Rgb, Surface};

use crate::drivers::fb::{self, Canvas};

/// Duração de um quadro no hardware (60 quadros ≈ 0,6 s; eram 25 ms e 1,5 s, que dominavam o boot).
pub const FRAME_NS: u64 = 10_000_000;

struct Screen<'a>(&'a mut Canvas);

impl Surface for Screen<'_> {
    fn width(&self) -> usize {
        self.0.width()
    }
    fn height(&self) -> usize {
        self.0.height()
    }
    fn fill_rect(&mut self, x: usize, y: usize, w: usize, h: usize, c: Rgb) {
        self.0.fill_rect(x, y, w, h, c);
    }
}

/// Toca a animação inteira (`frame_ns` = 0: sem pausas) e devolve a tela ao console. `false` se não
/// há framebuffer.
pub fn play(frame_ns: u64) -> bool {
    if fb::with_canvas(|c| sora_splash::clear(&mut Screen(c))).is_none() {
        return false;
    }
    let mut next = crate::time::monotonic_ns();
    for t in 0..=FRAMES {
        fb::with_canvas(|c| sora_splash::draw_frame(&mut Screen(c), t));
        if frame_ns > 0 {
            next += frame_ns;
            while crate::time::monotonic_ns() < next {
                core::hint::spin_loop();
            }
        }
    }
    true
}

/// Devolve o framebuffer ao console (tela limpa, cursor no canto).
pub fn finish() {
    fb::reset_console();
}
