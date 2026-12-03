//! Console de texto no framebuffer do bootloader.
//!
//! Fonte: `noto-sans-mono-bitmap` (16 px, com Latin-1 para acentos).
//! É um console de diagnóstico; o compositor gráfico da ABI `sora:gfx`
//! é outro componente (fase C6, ver `docs/gui.md`).

use core::fmt::{self, Write};

use bootloader_api::info::{FrameBufferInfo, PixelFormat};
use noto_sans_mono_bitmap::{FontWeight, RasterHeight, get_raster, get_raster_width};
use spin::Mutex;

const WEIGHT: FontWeight = FontWeight::Regular;
const HEIGHT: RasterHeight = RasterHeight::Size16;
const CHAR_W: usize = get_raster_width(WEIGHT, HEIGHT);
const CHAR_H: usize = HEIGHT.val();
const LINE_GAP: usize = 2;
const LINE_H: usize = CHAR_H + LINE_GAP;
const MARGIN: usize = 8;

const BG: (u8, u8, u8) = (10, 14, 32);
const FG: (u8, u8, u8) = (205, 220, 255);

pub struct Console {
    buf: &'static mut [u8],
    info: FrameBufferInfo,
    x: usize,
    y: usize,
}

static CONSOLE: Mutex<Option<Console>> = Mutex::new(None);

pub fn init(buf: &'static mut [u8], info: FrameBufferInfo) {
    let mut c = Console {
        buf,
        info,
        x: MARGIN,
        y: MARGIN,
    };
    c.clear();
    *CONSOLE.lock() = Some(c);
}

/// Chamado por `kprint!` (com interrupções desligadas). Usa `try_lock`
/// para nunca travar se o console já estiver em uso (ex.: pânico no meio
/// de uma escrita).
pub fn print(args: fmt::Arguments) {
    if let Some(mut guard) = CONSOLE.try_lock()
        && let Some(c) = guard.as_mut()
    {
        let _ = c.write_fmt(args);
    }
}

impl Console {
    fn clear(&mut self) {
        let (w, h) = (self.info.width, self.info.height);
        for y in 0..h {
            for x in 0..w {
                self.put(x, y, BG);
            }
        }
        self.x = MARGIN;
        self.y = MARGIN;
    }

    fn put(&mut self, x: usize, y: usize, (r, g, b): (u8, u8, u8)) {
        let bpp = self.info.bytes_per_pixel;
        let off = (y * self.info.stride + x) * bpp;
        let Some(px) = self.buf.get_mut(off..off + bpp) else {
            return;
        };
        match self.info.pixel_format {
            PixelFormat::Rgb => px[..3].copy_from_slice(&[r, g, b]),
            PixelFormat::Bgr => px[..3].copy_from_slice(&[b, g, r]),
            PixelFormat::U8 => px[0] = ((r as u16 + g as u16 + b as u16) / 3) as u8,
            _ => {}
        }
    }

    fn newline(&mut self) {
        self.x = MARGIN;
        self.y += LINE_H;
        if self.y + LINE_H + MARGIN > self.info.height {
            self.scroll();
        }
    }

    fn scroll(&mut self) {
        let row_bytes = self.info.stride * self.info.bytes_per_pixel;
        let shift = LINE_H * row_bytes;
        let used = self.info.height * row_bytes;
        self.buf.copy_within(shift..used, 0);
        let (w, h) = (self.info.width, self.info.height);
        for y in h - LINE_H..h {
            for x in 0..w {
                self.put(x, y, BG);
            }
        }
        self.y -= LINE_H;
    }

    fn draw_char(&mut self, c: char) {
        let raster = get_raster(c, WEIGHT, HEIGHT)
            .or_else(|| get_raster('?', WEIGHT, HEIGHT))
            .expect("'?' existe na fonte");
        for (dy, row) in raster.raster().iter().enumerate() {
            for (dx, &a) in row.iter().enumerate() {
                let blend =
                    |f: u8, b: u8| (b as i32 + (f as i32 - b as i32) * a as i32 / 255) as u8;
                let color = if a == 0 {
                    BG
                } else {
                    (blend(FG.0, BG.0), blend(FG.1, BG.1), blend(FG.2, BG.2))
                };
                self.put(self.x + dx, self.y + dy, color);
            }
        }
    }
}

impl Write for Console {
    fn write_str(&mut self, s: &str) -> fmt::Result {
        for c in s.chars() {
            match c {
                '\n' => self.newline(),
                '\r' => self.x = MARGIN,
                c => {
                    if self.x + CHAR_W + MARGIN > self.info.width {
                        self.newline();
                    }
                    self.draw_char(c);
                    self.x += CHAR_W;
                }
            }
        }
        Ok(())
    }
}
