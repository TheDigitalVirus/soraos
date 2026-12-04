//! Compositor por software do SORAOS Core (fase C6).
//!
//! - Cada superfície de app vira uma janela (barra de título + conteúdo),
//!   posicionada em cascata. A primeira janela "ativa" o compositor: o console
//!   de texto da tela é suspenso e o fundo da área de trabalho é pintado.
//! - `present` copia o quadro (já validado por `host_common::gfx` no processo)
//!   e redesenha só aquela janela. Fechar janela redesenha tudo.
//! - Foco: a janela criada por último. `focused` diz para quem vão os eventos.
//! - Autoverificação: após cada `present`, o primeiro pixel do conteúdo é lido
//!   de volta do framebuffer e comparado (gate `GUI compositor`).
//!
//! - Terminal (A2a): janela especial (`TERM_ID`) com uma grade de texto 80×25;
//!   `term_write` atualiza a grade e redesenha só as linhas que mudaram
//!   (também conferidas contra o framebuffer).
//!
//! Locks: `GUI` → framebuffer. O compositor nunca trava `PROCS` (quem chama
//! pode estar com ele).

use alloc::string::String;
use alloc::vec::Vec;

use spin::Mutex;
use x86_64::instructions::interrupts::without_interrupts;

use crate::drivers::fb::{self, CHAR_H, CHAR_W, Canvas, Rgb};
use crate::sched::TaskId;

const DESKTOP: Rgb = (18, 22, 44);
const TITLE_BG: Rgb = (52, 86, 160);
const TITLE_FG: Rgb = (240, 244, 255);
const BORDER: Rgb = (96, 128, 200);
const TITLE_H: usize = CHAR_H + 6;
const CASCADE: usize = 32;
const ORIGIN: usize = 24;

/// Id da janela de terminal de um processo (superfícies começam em 1).
pub const TERM_ID: u32 = 0;
pub const TERM_COLS: usize = 80;
pub const TERM_ROWS: usize = 25;
const TERM_BG: Rgb = (12, 12, 20);
const TERM_FG: Rgb = (210, 230, 210);

/// Grade de texto de um terminal.
struct Grid {
    cells: Vec<char>,
    cx: usize,
    cy: usize,
    dirty: [bool; TERM_ROWS],
}

impl Grid {
    fn new() -> Self {
        Self {
            cells: alloc::vec![' '; TERM_COLS * TERM_ROWS],
            cx: 0,
            cy: 0,
            dirty: [true; TERM_ROWS],
        }
    }

    fn newline(&mut self) {
        self.dirty[self.cy] = true;
        self.cx = 0;
        if self.cy + 1 < TERM_ROWS {
            self.cy += 1;
        } else {
            self.cells.drain(..TERM_COLS);
            self.cells.extend(core::iter::repeat_n(' ', TERM_COLS));
            self.dirty = [true; TERM_ROWS];
        }
        self.dirty[self.cy] = true;
    }

    fn write(&mut self, text: &str) {
        for c in text.chars() {
            self.dirty[self.cy] = true;
            match c {
                '\n' => self.newline(),
                '\r' => self.cx = 0,
                '\u{8}' => {
                    if self.cx > 0 {
                        self.cx -= 1;
                        self.cells[self.cy * TERM_COLS + self.cx] = ' ';
                    }
                }
                '\t' => {
                    let next = ((self.cx / 8) + 1) * 8;
                    if next >= TERM_COLS {
                        self.newline();
                    } else {
                        self.cx = next;
                    }
                }
                c if c.is_control() => {}
                c => {
                    if self.cx >= TERM_COLS {
                        self.newline();
                    }
                    self.cells[self.cy * TERM_COLS + self.cx] = c;
                    self.cx += 1;
                }
            }
        }
        self.dirty[self.cy] = true;
    }

    /// Desenha as linhas sujas no buffer da janela; devolve quais eram.
    fn render(&mut self, pixels: &mut [u8], w: usize) -> [bool; TERM_ROWS] {
        let dirty = core::mem::replace(&mut self.dirty, [false; TERM_ROWS]);
        for (row, _) in dirty.iter().enumerate().filter(|(_, d)| **d) {
            for col in 0..TERM_COLS {
                let cursor = row == self.cy && col == self.cx;
                let (fg, bg) = if cursor {
                    (TERM_BG, TERM_FG)
                } else {
                    (TERM_FG, TERM_BG)
                };
                let c = self.cells[row * TERM_COLS + col];
                fb::draw_char_bgra(pixels, w, col * CHAR_W, row * CHAR_H, c, fg, bg);
            }
        }
        dirty
    }
}

struct Window {
    owner: TaskId,
    id: u32,
    title: String,
    w: usize,
    h: usize,
    /// Canto superior esquerdo do **conteúdo** (abaixo da barra de título).
    x: usize,
    y: usize,
    pixels: Vec<u8>,
    /// Só em janelas de terminal.
    grid: Option<Grid>,
}

#[derive(Default)]
struct Gui {
    active: bool,
    windows: Vec<Window>,
    created: u64,
    presents: u64,
    verified: u64,
    mismatches: u64,
    /// Escritas em terminais e pixels de texto ("tinta") desenhados.
    term_writes: u64,
    term_ink: u64,
}

static GUI: Mutex<Gui> = Mutex::new(Gui {
    active: false,
    windows: Vec::new(),
    created: 0,
    presents: 0,
    verified: 0,
    mismatches: 0,
    term_writes: 0,
    term_ink: 0,
});

fn draw_window(c: &mut Canvas, win: &Window) {
    let (x, y) = (win.x, win.y);
    let top = y.saturating_sub(TITLE_H);
    // borda + barra de título
    c.fill_rect(
        x.saturating_sub(1),
        top.saturating_sub(1),
        win.w + 2,
        win.h + TITLE_H + 2,
        BORDER,
    );
    c.fill_rect(x, top, win.w, TITLE_H, TITLE_BG);
    c.draw_text(
        x + 6,
        top + 3,
        &win.title,
        TITLE_FG,
        TITLE_BG,
        win.w.saturating_sub(12),
    );
    c.blit_bgra(x, y, win.w, win.h, &win.pixels);
}

fn repaint_all(g: &Gui) {
    fb::with_canvas(|c| {
        c.fill_rect(0, 0, c.width(), c.height(), DESKTOP);
        for w in &g.windows {
            draw_window(c, w);
        }
    });
}

fn open(g: &mut Gui, owner: TaskId, id: u32, title: &str, w: usize, h: usize, grid: Option<Grid>) {
    if !g.active {
        g.active = true;
        fb::suspend_console();
        crate::kprintln!("[gui] compositor ativo (console da tela suspenso; log segue na serial)");
        fb::with_canvas(|c| c.fill_rect(0, 0, c.width(), c.height(), DESKTOP));
    }
    let slot = (g.created as usize) % 8;
    let win = Window {
        owner,
        id,
        title: title.into(),
        w,
        h,
        x: ORIGIN + slot * CASCADE,
        y: ORIGIN + TITLE_H + slot * CASCADE,
        pixels: alloc::vec![0; w * h * 4],
        grid,
    };
    fb::with_canvas(|c| draw_window(c, &win));
    g.windows.push(win);
    g.created += 1;
}

/// Nova janela para a superfície `id` do processo `owner`.
pub fn create(owner: TaskId, id: u32, title: &str, w: u32, h: u32) {
    without_interrupts(|| {
        open(
            &mut GUI.lock(),
            owner,
            id,
            title,
            w as usize,
            h as usize,
            None,
        )
    });
}

/// Escreve no terminal do processo (abre a janela na primeira vez).
pub fn term_write(owner: TaskId, title: &str, text: &str) {
    without_interrupts(|| {
        let mut g = GUI.lock();
        let g = &mut *g;
        if !g
            .windows
            .iter()
            .any(|w| w.owner == owner && w.id == TERM_ID)
        {
            let (w, h) = (TERM_COLS * CHAR_W, TERM_ROWS * CHAR_H);
            open(g, owner, TERM_ID, title, w, h, Some(Grid::new()));
        }
        let Some(win) = g
            .windows
            .iter_mut()
            .find(|w| w.owner == owner && w.id == TERM_ID)
        else {
            return;
        };
        let Some(grid) = win.grid.as_mut() else {
            return;
        };
        grid.write(text);
        let dirty = grid.render(&mut win.pixels, win.w);
        let (x, y, w) = (win.x, win.y, win.w);
        let pixels = &win.pixels;
        let (mut ok, mut bad, mut ink) = (0u64, 0u64, 0u64);
        fb::with_canvas(|c| {
            for row in (0..TERM_ROWS).filter(|r| dirty[*r]) {
                let band = &pixels[row * CHAR_H * w * 4..(row + 1) * CHAR_H * w * 4];
                c.blit_bgra(x, y + row * CHAR_H, w, CHAR_H, band);
                // Confere a linha desenhada contra o framebuffer.
                for dy in 0..CHAR_H {
                    for dx in 0..w {
                        let i = (dy * w + dx) * 4;
                        let want = (band[i + 2], band[i + 1], band[i]);
                        if want != TERM_BG {
                            ink += 1;
                        }
                        match c.get(x + dx, y + row * CHAR_H + dy) {
                            Some(seen) if seen == want => ok += 1,
                            Some(_) => bad += 1,
                            None => {}
                        }
                    }
                }
            }
        });
        g.term_writes += 1;
        g.term_ink += ink;
        if bad == 0 && ok > 0 {
            g.verified += 1;
        } else if bad > 0 {
            g.mismatches += 1;
        }
    });
}

/// Atualiza o conteúdo de uma janela (pixels já validados: `w * h * 4`).
pub fn present(owner: TaskId, id: u32, pixels: &[u8]) {
    without_interrupts(|| {
        let mut g = GUI.lock();
        let Some(i) = g
            .windows
            .iter()
            .position(|w| w.owner == owner && w.id == id)
        else {
            return;
        };
        g.windows[i].pixels.copy_from_slice(pixels);
        let (x, y, w, h) = (
            g.windows[i].x,
            g.windows[i].y,
            g.windows[i].w,
            g.windows[i].h,
        );
        let expected = (pixels[2], pixels[1], pixels[0]);
        let seen = fb::with_canvas(|c| {
            c.blit_bgra(x, y, w, h, pixels);
            c.get(x, y)
        })
        .flatten();
        g.presents += 1;
        // Só confere se o pixel está dentro da tela.
        if let Some(seen) = seen {
            if seen == expected {
                g.verified += 1;
            } else {
                g.mismatches += 1;
            }
        }
    });
}

pub fn destroy(owner: TaskId, id: u32) {
    without_interrupts(|| {
        let mut g = GUI.lock();
        let before = g.windows.len();
        g.windows.retain(|w| !(w.owner == owner && w.id == id));
        if g.windows.len() != before {
            repaint_all(&g);
        }
    });
}

/// Remove todas as janelas de um processo (chamado quando ele é liberado).
pub fn forget_owner(owner: TaskId) {
    without_interrupts(|| {
        let mut g = GUI.lock();
        let before = g.windows.len();
        g.windows.retain(|w| w.owner != owner);
        if g.windows.len() != before {
            repaint_all(&g);
        }
    });
}

/// Processo e superfície com o foco (janela mais recente).
pub fn focused() -> Option<(TaskId, u32)> {
    without_interrupts(|| GUI.lock().windows.last().map(|w| (w.owner, w.id)))
}

/// (escritas em terminais, pixels de texto desenhados)
pub fn term_stats() -> (u64, u64) {
    without_interrupts(|| {
        let g = GUI.lock();
        (g.term_writes, g.term_ink)
    })
}

/// (janelas criadas, presents, presents verificados, divergências)
pub fn stats() -> (u64, u64, u64, u64) {
    without_interrupts(|| {
        let g = GUI.lock();
        (g.created, g.presents, g.verified, g.mismatches)
    })
}
