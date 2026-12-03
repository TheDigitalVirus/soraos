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
//! Locks: `GUI` → framebuffer. O compositor nunca trava `PROCS` (quem chama
//! pode estar com ele).

use alloc::string::String;
use alloc::vec::Vec;

use spin::Mutex;
use x86_64::instructions::interrupts::without_interrupts;

use crate::drivers::fb::{self, CHAR_H, Canvas, Rgb};
use crate::sched::TaskId;

const DESKTOP: Rgb = (18, 22, 44);
const TITLE_BG: Rgb = (52, 86, 160);
const TITLE_FG: Rgb = (240, 244, 255);
const BORDER: Rgb = (96, 128, 200);
const TITLE_H: usize = CHAR_H + 6;
const CASCADE: usize = 32;
const ORIGIN: usize = 24;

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
}

#[derive(Default)]
struct Gui {
    active: bool,
    windows: Vec<Window>,
    created: u64,
    presents: u64,
    verified: u64,
    mismatches: u64,
}

static GUI: Mutex<Gui> = Mutex::new(Gui {
    active: false,
    windows: Vec::new(),
    created: 0,
    presents: 0,
    verified: 0,
    mismatches: 0,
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

/// Nova janela para a superfície `id` do processo `owner`.
pub fn create(owner: TaskId, id: u32, title: &str, w: u32, h: u32) {
    without_interrupts(|| {
        let mut g = GUI.lock();
        if !g.active {
            g.active = true;
            fb::suspend_console();
            crate::kprintln!(
                "[gui] compositor ativo (console da tela suspenso; log segue na serial)"
            );
            fb::with_canvas(|c| c.fill_rect(0, 0, c.width(), c.height(), DESKTOP));
        }
        let slot = (g.created as usize) % 8;
        let win = Window {
            owner,
            id,
            title: title.into(),
            w: w as usize,
            h: h as usize,
            x: ORIGIN + slot * CASCADE,
            y: ORIGIN + TITLE_H + slot * CASCADE,
            pixels: alloc::vec![0; (w * h * 4) as usize],
        };
        fb::with_canvas(|c| draw_window(c, &win));
        g.windows.push(win);
        g.created += 1;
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

/// (janelas criadas, presents, presents verificados, divergências)
pub fn stats() -> (u64, u64, u64, u64) {
    without_interrupts(|| {
        let g = GUI.lock();
        (g.created, g.presents, g.verified, g.mismatches)
    })
}
