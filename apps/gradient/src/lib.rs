//! Primeiro app gráfico do SORAOS: desenha um degradê e alguns quadros de
//! animação numa superfície 320×200. Roda nas duas edições quando o Core
//! tiver compositor (A1b/C6); hoje, na Linux Edition (headless):
//! `cargo xtask run-app gradient -- --frames target/frames`.

use sora_sdk::gfx::Surface;
use sora_sdk::input::{self, EventKind};
use sora_sdk::{App, log};

const W: u32 = 320;
const H: u32 = 200;
const FRAMES: u32 = 8;

struct Gradient;

fn draw(buf: &mut [u8], t: u32) {
    for y in 0..H {
        for x in 0..W {
            let i = ((y * W + x) * 4) as usize;
            buf[i] = (x * 255 / (W - 1)) as u8; // azul
            buf[i + 1] = (y * 255 / (H - 1)) as u8; // verde
            buf[i + 2] = ((x + y + t * 16) % 256) as u8; // vermelho anima
            buf[i + 3] = 255;
        }
    }
}

impl App for Gradient {
    fn run() -> Result<(), String> {
        let surface = Surface::new("Degradê", W, H)?;
        let mut buf = surface.buffer();
        for t in 0..FRAMES {
            // Sai cedo se o usuário pedir para fechar.
            while let Some(ev) = input::poll() {
                if ev.kind == EventKind::Close {
                    log::info("fechado pelo usuário");
                    return Ok(());
                }
            }
            draw(&mut buf, t);
            surface.present(&buf, &[])?;
        }
        log::info(&format!("{FRAMES} quadros de {W}x{H} apresentados"));
        Ok(())
    }
}

sora_sdk::export_app!(Gradient);
