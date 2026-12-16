//! Framebuffer do bootloader: console de texto (diagnóstico) e [`Canvas`]
//! para o compositor (`gui`).
//!
//! Fonte: `noto-sans-mono-bitmap` (16 px, com Latin-1 para acentos). Quando o
//! compositor assume a tela, o console é suspenso (`suspend_console`); a
//! saída de diagnóstico continua na serial.

use core::fmt::{self, Write};
use core::sync::atomic::{AtomicBool, Ordering};

use bootloader_api::info::{FrameBufferInfo, PixelFormat};
use noto_sans_mono_bitmap::{FontWeight, RasterHeight, get_raster, get_raster_width};
use spin::Mutex;
use x86_64::instructions::interrupts::without_interrupts;

const WEIGHT: FontWeight = FontWeight::Regular;
const HEIGHT: RasterHeight = RasterHeight::Size16;
pub const CHAR_W: usize = get_raster_width(WEIGHT, HEIGHT);
pub const CHAR_H: usize = HEIGHT.val();
const LINE_GAP: usize = 2;
const LINE_H: usize = CHAR_H + LINE_GAP;
const MARGIN: usize = 8;

const BG: Rgb = (10, 14, 32);
const FG: Rgb = (205, 220, 255);

pub type Rgb = (u8, u8, u8);

/// Acesso de desenho ao framebuffer.
pub struct Canvas {
    buf: &'static mut [u8],
    info: FrameBufferInfo,
}

impl Canvas {
    pub fn width(&self) -> usize {
        self.info.width
    }

    pub fn height(&self) -> usize {
        self.info.height
    }

    pub fn put(&mut self, x: usize, y: usize, (r, g, b): Rgb) {
        if x >= self.info.width || y >= self.info.height {
            return;
        }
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

    /// Lê um pixel (para autotestes do compositor).
    pub fn get(&self, x: usize, y: usize) -> Option<Rgb> {
        if x >= self.info.width || y >= self.info.height {
            return None;
        }
        let bpp = self.info.bytes_per_pixel;
        let off = (y * self.info.stride + x) * bpp;
        let px = self.buf.get(off..off + bpp)?;
        match self.info.pixel_format {
            PixelFormat::Rgb => Some((px[0], px[1], px[2])),
            PixelFormat::Bgr => Some((px[2], px[1], px[0])),
            PixelFormat::U8 => Some((px[0], px[0], px[0])),
            _ => None,
        }
    }

    pub fn fill_rect(&mut self, x: usize, y: usize, w: usize, h: usize, c: Rgb) {
        let x_end = (x + w).min(self.info.width);
        let y_end = (y + h).min(self.info.height);
        for yy in y..y_end {
            for xx in x..x_end {
                self.put(xx, yy, c);
            }
        }
    }

    /// Copia uma imagem BGRA8 (`w`×`h`) para (`x`, `y`), recortando na tela.
    pub fn blit_bgra(&mut self, x: usize, y: usize, w: usize, h: usize, pixels: &[u8]) {
        for row in 0..h {
            let yy = y + row;
            if yy >= self.info.height {
                break;
            }
            for col in 0..w {
                let xx = x + col;
                if xx >= self.info.width {
                    break;
                }
                let i = (row * w + col) * 4;
                if let Some(p) = pixels.get(i..i + 3) {
                    self.put(xx, yy, (p[2], p[1], p[0]));
                }
            }
        }
    }

    /// Copia o retângulo (`x`, `y`, `w`, `h`) de uma imagem `0xAARRGGBB` do tamanho da tela
    /// (`stride` pixels por linha) para a tela. Rápido nos formatos de 4 bytes por pixel.
    pub fn blit_u32(&mut self, x: usize, y: usize, w: usize, h: usize, src: &[u32], stride: usize) {
        let (sw, sh) = (self.info.width, self.info.height);
        let w = w.min(sw.saturating_sub(x));
        let bpp = self.info.bytes_per_pixel;
        let fmt = self.info.pixel_format;
        for yy in y..(y + h).min(sh) {
            let Some(row) = src.get(yy * stride + x..yy * stride + x + w) else { break };
            let off = (yy * self.info.stride + x) * bpp;
            if bpp == 4 && matches!(fmt, PixelFormat::Bgr | PixelFormat::Rgb) {
                let Some(dst) = self.buf.get_mut(off..off + w * 4) else { break };
                for (d, &p) in dst.chunks_exact_mut(4).zip(row) {
                    let [b, g, r, _] = p.to_le_bytes();
                    let px = if matches!(fmt, PixelFormat::Bgr) { [b, g, r, 0] } else { [r, g, b, 0] };
                    d.copy_from_slice(&px);
                }
            } else {
                for (i, &p) in row.iter().enumerate() {
                    self.put(x + i, yy, ((p >> 16) as u8, (p >> 8) as u8, p as u8));
                }
            }
        }
    }

    fn draw_char(&mut self, x: usize, y: usize, c: char, fg: Rgb, bg: Rgb) {
        let raster = get_raster(c, WEIGHT, HEIGHT)
            .or_else(|| get_raster('?', WEIGHT, HEIGHT))
            .expect("'?' existe na fonte");
        for (dy, row) in raster.raster().iter().enumerate() {
            for (dx, &a) in row.iter().enumerate() {
                let blend =
                    |f: u8, b: u8| (b as i32 + (f as i32 - b as i32) * a as i32 / 255) as u8;
                let color = if a == 0 {
                    bg
                } else {
                    (blend(fg.0, bg.0), blend(fg.1, bg.1), blend(fg.2, bg.2))
                };
                self.put(x + dx, y + dy, color);
            }
        }
    }

    /// Escreve uma linha de texto (sem quebra), recortando em `max_w` pixels.
    pub fn draw_text(&mut self, x: usize, y: usize, text: &str, fg: Rgb, bg: Rgb, max_w: usize) {
        let mut cx = x;
        for c in text.chars() {
            if cx + CHAR_W > x + max_w {
                break;
            }
            self.draw_char(cx, y, c, fg, bg);
            cx += CHAR_W;
        }
    }
}

/// Desenha um caractere num buffer BGRA8 de largura `buf_w` (terminal do
/// compositor).
pub fn draw_char_bgra(buf: &mut [u8], buf_w: usize, x: usize, y: usize, c: char, fg: Rgb, bg: Rgb) {
    let raster = get_raster(c, WEIGHT, HEIGHT)
        .or_else(|| get_raster('?', WEIGHT, HEIGHT))
        .expect("'?' existe na fonte");
    for (dy, row) in raster.raster().iter().enumerate() {
        for (dx, &a) in row.iter().enumerate() {
            let blend = |f: u8, b: u8| (b as i32 + (f as i32 - b as i32) * a as i32 / 255) as u8;
            let (r, g, b) = (blend(fg.0, bg.0), blend(fg.1, bg.1), blend(fg.2, bg.2));
            let i = ((y + dy) * buf_w + x + dx) * 4;
            if let Some(px) = buf.get_mut(i..i + 4) {
                px.copy_from_slice(&[b, g, r, 255]);
            }
        }
    }
}

struct Console {
    canvas: Canvas,
    x: usize,
    y: usize,
}

static CONSOLE: Mutex<Option<Console>> = Mutex::new(None);
static SUSPENDED: AtomicBool = AtomicBool::new(false);
/// Console calado na tela (a animação de boot desenha no mesmo framebuffer); a serial segue.
static QUIET: AtomicBool = AtomicBool::new(false);

/// Desliga o silêncio e diz se ele estava ligado.
pub fn set_quiet_was_on() -> bool {
    QUIET.swap(false, Ordering::SeqCst)
}

/// Liga/desliga o silêncio do console na tela.
pub fn set_quiet(on: bool) {
    QUIET.store(on, Ordering::SeqCst);
}

pub fn init(buf: &'static mut [u8], info: FrameBufferInfo) {
    let mut canvas = Canvas { buf, info };
    canvas.fill_rect(0, 0, info.width, info.height, BG);
    *CONSOLE.lock() = Some(Console {
        canvas,
        x: MARGIN,
        y: MARGIN,
    });
}

/// Limpa a tela e volta o cursor do console ao canto (depois da animação de boot).
pub fn reset_console() {
    without_interrupts(|| {
        if let Some(c) = CONSOLE.lock().as_mut() {
            let (w, h) = (c.canvas.width(), c.canvas.height());
            c.canvas.fill_rect(0, 0, w, h, BG);
            c.x = MARGIN;
            c.y = MARGIN;
        }
    });
}

/// Para de escrever o console na tela (o compositor assumiu).
pub fn suspend_console() {
    SUSPENDED.store(true, Ordering::SeqCst);
}

/// Endereço virtual, tamanho em bytes e formato do framebuffer (para mapeá-lo em ring 3).
pub fn raw() -> Option<(u64, usize, FrameBufferInfo)> {
    without_interrupts(|| {
        CONSOLE
            .lock()
            .as_ref()
            .map(|c| (c.canvas.buf.as_ptr() as u64, c.canvas.buf.len(), c.canvas.info))
    })
}

/// Executa `f` com o canvas do framebuffer (se existir).
pub fn with_canvas<R>(f: impl FnOnce(&mut Canvas) -> R) -> Option<R> {
    without_interrupts(|| CONSOLE.lock().as_mut().map(|c| f(&mut c.canvas)))
}

/// Chamado por `kprint!` (com interrupções desligadas). Usa `try_lock`
/// para nunca travar se o console já estiver em uso (ex.: pânico no meio
/// de uma escrita).
pub fn print(args: fmt::Arguments) {
    if SUSPENDED.load(Ordering::Relaxed) || QUIET.load(Ordering::Relaxed) {
        return;
    }
    if let Some(mut guard) = CONSOLE.try_lock()
        && let Some(c) = guard.as_mut()
    {
        let _ = c.write_fmt(args);
    }
}

impl Console {
    fn newline(&mut self) {
        self.x = MARGIN;
        self.y += LINE_H;
        if self.y + LINE_H + MARGIN > self.canvas.info.height {
            self.scroll();
        }
    }

    fn scroll(&mut self) {
        let info = self.canvas.info;
        let row_bytes = info.stride * info.bytes_per_pixel;
        let shift = LINE_H * row_bytes;
        let used = info.height * row_bytes;
        self.canvas.buf.copy_within(shift..used, 0);
        self.canvas
            .fill_rect(0, info.height - LINE_H, info.width, LINE_H, BG);
        self.y -= LINE_H;
    }
}

impl Write for Console {
    fn write_str(&mut self, s: &str) -> fmt::Result {
        for c in s.chars() {
            match c {
                '\n' => self.newline(),
                '\r' => self.x = MARGIN,
                c => {
                    if self.x + CHAR_W + MARGIN > self.canvas.info.width {
                        self.newline();
                    }
                    self.canvas.draw_char(self.x, self.y, c, FG, BG);
                    self.x += CHAR_W;
                }
            }
        }
        Ok(())
    }
}
