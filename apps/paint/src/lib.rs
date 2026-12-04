//! `paint` — desenha com o mouse. Botão esquerdo pinta de preto, direito de
//! vermelho; tecla C limpa; fechar a janela (×) sai.
//!
//! Usa `input.wait` (não gasta CPU esperando) e eventos `pointer-*` em
//! coordenadas da superfície.

use sora_sdk::gfx::Surface;
use sora_sdk::input::{self, EventKind};
use sora_sdk::App;

struct Paint;

const W: u32 = 320;
const H: u32 = 240;
const KEY_C: u32 = 0x06;

/// BGRA8.
const WHITE: [u8; 4] = [255, 255, 255, 255];
const BLACK: [u8; 4] = [0, 0, 0, 255];
const RED: [u8; 4] = [0, 0, 255, 255];

struct Canvas {
    px: Vec<u8>,
}

impl Canvas {
    fn clear(&mut self) {
        for p in self.px.chunks_exact_mut(4) {
            p.copy_from_slice(&WHITE);
        }
    }

    fn plot(&mut self, x: i32, y: i32, color: [u8; 4]) {
        if (0..W as i32).contains(&x) && (0..H as i32).contains(&y) {
            let i = (y as usize * W as usize + x as usize) * 4;
            self.px[i..i + 4].copy_from_slice(&color);
        }
    }

    /// Linha de Bresenham.
    fn line(&mut self, (mut x0, mut y0): (i32, i32), (x1, y1): (i32, i32), color: [u8; 4]) {
        let (dx, dy) = ((x1 - x0).abs(), -(y1 - y0).abs());
        let (sx, sy) = (if x0 < x1 { 1 } else { -1 }, if y0 < y1 { 1 } else { -1 });
        let mut err = dx + dy;
        loop {
            self.plot(x0, y0, color);
            if x0 == x1 && y0 == y1 {
                break;
            }
            let e2 = 2 * err;
            if e2 >= dy {
                err += dy;
                x0 += sx;
            }
            if e2 <= dx {
                err += dx;
                y0 += sy;
            }
        }
    }
}

impl App for Paint {
    fn run() -> Result<(), String> {
        let surface = Surface::new("paint", W, H)?;
        let mut canvas = Canvas { px: surface.buffer() };
        canvas.clear();
        surface.present(&canvas.px, &[])?;
        // Botão apertado (cor) e último ponto.
        let mut pen: Option<([u8; 4], (i32, i32))> = None;
        loop {
            let Some(ev) = input::wait(1000) else { continue };
            let mut dirty = true;
            match ev.kind {
                EventKind::PointerDown => {
                    let color = if ev.code == 2 { RED } else { BLACK };
                    canvas.plot(ev.x, ev.y, color);
                    pen = Some((color, (ev.x, ev.y)));
                }
                EventKind::PointerMove => match pen {
                    Some((color, last)) => {
                        canvas.line(last, (ev.x, ev.y), color);
                        pen = Some((color, (ev.x, ev.y)));
                    }
                    None => dirty = false,
                },
                EventKind::PointerUp => {
                    pen = None;
                    dirty = false;
                }
                EventKind::KeyDown if ev.code == KEY_C => canvas.clear(),
                EventKind::Close => return Ok(()),
                _ => dirty = false,
            }
            if dirty {
                surface.present(&canvas.px, &[])?;
            }
        }
    }
}

sora_sdk::export_app!(Paint);
