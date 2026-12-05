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
//! - Ponteiro (C6b): cursor desenhado por cima de tudo com "save-under" (`CURSOR`,
//!   escondido durante qualquer desenho); clique traz a janela para a frente e
//!   dá o foco; arrastar pela barra de título move a janela; o botão × manda
//!   `close` ao app; eventos `pointer-*` vão para a janela sob o cursor (ou a
//!   que recebeu o botão, até soltar), em coordenadas locais.
//! - Janela coberta por outra: `present`/terminal redesenham tudo (sem conferir).
//!
//! Locks: `GUI` → framebuffer → `CURSOR`. O compositor nunca trava `PROCS` (quem chama
//! pode estar com ele).

use alloc::string::String;
use alloc::vec::Vec;

use spin::Mutex;
use x86_64::instructions::interrupts::without_interrupts;

use crate::drivers::fb::{self, CHAR_H, CHAR_W, Canvas, Rgb};
use crate::sched::TaskId;
use sora_host_common::gfx::{EventKind, InputEvent};

const DESKTOP: Rgb = (18, 22, 44);
const TITLE_BG: Rgb = (52, 86, 160);
const TITLE_FG: Rgb = (240, 244, 255);
const BORDER: Rgb = (96, 128, 200);
const TITLE_H: usize = CHAR_H + 6;
const CASCADE: usize = 32;
const ORIGIN: usize = 24;
const CLOSE_BG: Rgb = (170, 60, 60);

/// Cursor: `X` contorno preto, `#` branco, `.` transparente.
const CURSOR_ART: [&[u8; 11]; 16] = [
    b"X..........",
    b"XX.........",
    b"X#X........",
    b"X##X.......",
    b"X###X......",
    b"X####X.....",
    b"X#####X....",
    b"X######X...",
    b"X#######X..",
    b"X########X.",
    b"X#####XXXXX",
    b"X##X##X....",
    b"X#X.X##X...",
    b"XX..X##X...",
    b"X....X##X..",
    b".....XXXX..",
];
const CURSOR_W: usize = 11;
const CURSOR_H: usize = 16;

/// Cursor do ponteiro com o que estava embaixo dele.
struct Cursor {
    x: usize,
    y: usize,
    /// Só aparece depois do primeiro movimento do ponteiro.
    visible: bool,
    drawn: bool,
    saved: [Option<Rgb>; CURSOR_W * CURSOR_H],
}

impl Cursor {
    fn hide(&mut self, c: &mut Canvas) {
        if !self.drawn {
            return;
        }
        for (i, px) in self.saved.iter().enumerate() {
            if let Some(px) = px {
                c.put(self.x + i % CURSOR_W, self.y + i / CURSOR_W, *px);
            }
        }
        self.drawn = false;
    }

    fn show(&mut self, c: &mut Canvas) {
        if !self.visible || self.drawn {
            return;
        }
        for (row, art) in CURSOR_ART.iter().enumerate() {
            for (col, &b) in art.iter().enumerate() {
                let (x, y) = (self.x + col, self.y + row);
                self.saved[row * CURSOR_W + col] = c.get(x, y);
                match b {
                    b'X' => c.put(x, y, (0, 0, 0)),
                    b'#' => c.put(x, y, (255, 255, 255)),
                    _ => {}
                }
            }
        }
        self.drawn = true;
    }
}

static CURSOR: Mutex<Cursor> = Mutex::new(Cursor {
    x: 0,
    y: 0,
    visible: false,
    drawn: false,
    saved: [None; CURSOR_W * CURSOR_H],
});

/// Desenha na tela com o cursor escondido (e o mostra de novo no fim).
fn with_screen<R>(f: impl FnOnce(&mut Canvas) -> R) -> Option<R> {
    fb::with_canvas(|c| {
        let mut cur = CURSOR.lock();
        cur.hide(c);
        let r = f(c);
        cur.show(c);
        r
    })
}

/// Onde o ponteiro está em relação a uma janela.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Hit {
    /// Conteúdo, em coordenadas locais.
    Content(i32, i32),
    Title,
    Close,
}

/// Id da janela de terminal de um processo (superfícies começam em 1).
pub const TERM_ID: u32 = 0;
pub const TERM_COLS: usize = 80;
pub const TERM_ROWS: usize = 25;
const TERM_BG: Rgb = (12, 12, 20);
const TERM_FG: Rgb = (210, 230, 210);

/// Célula do terminal: caractere e vídeo inverso.
#[derive(Clone, Copy, PartialEq, Eq)]
struct Cell {
    c: char,
    inverse: bool,
}

const BLANK: Cell = Cell {
    c: ' ',
    inverse: false,
};

/// Estado do interpretador de sequências ANSI.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Esc {
    None,
    /// Recebeu ESC.
    Start,
    /// Dentro de `ESC[`: parâmetros (até 2) e se tem `?`.
    Csi {
        params: [u16; 2],
        n: usize,
        private: bool,
    },
}

/// Grade de texto de um terminal, com o subconjunto ANSI da ABI (A2c):
/// `ESC[2J`, `ESC[H`/`ESC[l;cH`, `ESC[K`, `ESC[7m`/`ESC[0m`, `ESC[?25l/h`.
pub struct Grid {
    cells: Vec<Cell>,
    cx: usize,
    cy: usize,
    inverse: bool,
    cursor_visible: bool,
    esc: Esc,
    dirty: [bool; TERM_ROWS],
}

impl Grid {
    pub fn new() -> Self {
        Self {
            cells: alloc::vec![BLANK; TERM_COLS * TERM_ROWS],
            cx: 0,
            cy: 0,
            inverse: false,
            cursor_visible: true,
            esc: Esc::None,
            dirty: [true; TERM_ROWS],
        }
    }

    /// Caractere na posição (para testes).
    pub fn char_at(&self, col: usize, row: usize) -> char {
        self.cells[row * TERM_COLS + col].c
    }

    pub fn inverse_at(&self, col: usize, row: usize) -> bool {
        self.cells[row * TERM_COLS + col].inverse
    }

    pub fn cursor(&self) -> (usize, usize) {
        (self.cx, self.cy)
    }

    fn set(&mut self, col: usize, row: usize, cell: Cell) {
        let i = row * TERM_COLS + col;
        if self.cells[i] != cell {
            self.cells[i] = cell;
            self.dirty[row] = true;
        }
    }

    fn move_to(&mut self, col: usize, row: usize) {
        self.dirty[self.cy] = true; // cursor antigo
        self.cx = col.min(TERM_COLS - 1);
        self.cy = row.min(TERM_ROWS - 1);
        self.dirty[self.cy] = true;
    }

    fn newline(&mut self) {
        self.dirty[self.cy] = true;
        self.cx = 0;
        if self.cy + 1 < TERM_ROWS {
            self.cy += 1;
        } else {
            self.cells.drain(..TERM_COLS);
            self.cells.extend(core::iter::repeat_n(BLANK, TERM_COLS));
            self.dirty = [true; TERM_ROWS];
        }
        self.dirty[self.cy] = true;
    }

    fn csi(&mut self, cmd: char, params: [u16; 2], n: usize, private: bool) {
        let p = |i: usize| if i < n { params[i] as usize } else { 0 };
        match (cmd, private) {
            ('H' | 'f', false) => self.move_to(p(1).max(1) - 1, p(0).max(1) - 1),
            ('J', false) if p(0) == 2 => {
                for row in 0..TERM_ROWS {
                    for col in 0..TERM_COLS {
                        self.set(col, row, BLANK);
                    }
                }
            }
            ('K', false) if p(0) == 0 => {
                for col in self.cx..TERM_COLS {
                    self.set(col, self.cy, BLANK);
                }
            }
            ('m', false) => match p(0) {
                0 => self.inverse = false,
                7 => self.inverse = true,
                _ => {}
            },
            ('l' | 'h', true) if p(0) == 25 => {
                self.cursor_visible = cmd == 'h';
                self.dirty[self.cy] = true;
            }
            _ => {}
        }
    }

    pub fn write(&mut self, text: &str) {
        for c in text.chars() {
            match self.esc {
                Esc::Start => {
                    self.esc = if c == '[' {
                        Esc::Csi {
                            params: [0; 2],
                            n: 0,
                            private: false,
                        }
                    } else {
                        Esc::None
                    };
                    continue;
                }
                Esc::Csi {
                    mut params,
                    mut n,
                    mut private,
                } => {
                    match c {
                        '?' if n == 0 => private = true,
                        '0'..='9' => {
                            if n == 0 {
                                n = 1;
                            }
                            if n <= 2 {
                                let v = &mut params[n - 1];
                                *v = v.saturating_mul(10).saturating_add(c as u16 - '0' as u16);
                            }
                        }
                        ';' => n = (n.max(1) + 1).min(3),
                        c if c.is_ascii_alphabetic() => {
                            self.esc = Esc::None;
                            self.csi(c, params, n.min(2), private);
                            continue;
                        }
                        _ => {
                            self.esc = Esc::None;
                            continue;
                        }
                    }
                    self.esc = Esc::Csi { params, n, private };
                    continue;
                }
                Esc::None => {}
            }
            match c {
                '\u{1b}' => self.esc = Esc::Start,
                '\n' => self.newline(),
                '\r' => self.move_to(0, self.cy),
                '\u{8}' => {
                    if self.cx > 0 {
                        let (x, y) = (self.cx - 1, self.cy);
                        self.move_to(x, y);
                        self.set(x, y, BLANK);
                    }
                }
                '\t' => {
                    let next = ((self.cx / 8) + 1) * 8;
                    if next >= TERM_COLS {
                        self.newline();
                    } else {
                        self.move_to(next, self.cy);
                    }
                }
                c if c.is_control() => {}
                c => {
                    if self.cx >= TERM_COLS {
                        self.newline();
                    }
                    let cell = Cell {
                        c,
                        inverse: self.inverse,
                    };
                    self.set(self.cx, self.cy, cell);
                    self.cx += 1;
                    self.dirty[self.cy] = true;
                }
            }
        }
    }

    /// Desenha as linhas sujas no buffer da janela; devolve quais eram.
    fn render(&mut self, pixels: &mut [u8], w: usize) -> [bool; TERM_ROWS] {
        let dirty = core::mem::replace(&mut self.dirty, [false; TERM_ROWS]);
        for (row, _) in dirty.iter().enumerate().filter(|(_, d)| **d) {
            for col in 0..TERM_COLS {
                let cell = self.cells[row * TERM_COLS + col];
                let cursor = self.cursor_visible && row == self.cy && col == self.cx;
                let (fg, bg) = if cell.inverse != cursor {
                    (TERM_BG, TERM_FG)
                } else {
                    (TERM_FG, TERM_BG)
                };
                fb::draw_char_bgra(pixels, w, col * CHAR_W, row * CHAR_H, cell.c, fg, bg);
            }
        }
        dirty
    }
}

struct Window {
    owner: TaskId,
    id: u32,
    /// Id global da janela (`sora:app/wm`, A4b); 0 na área de trabalho.
    wid: u32,
    /// Nome do app dono.
    app: String,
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
    /// Ponteiro: posição, arrasto (janela, deslocamento) e captura do botão.
    px: usize,
    py: usize,
    drag: Option<(TaskId, u32, isize, isize)>,
    capture: Option<(TaskId, u32)>,
    /// Área de trabalho (A4b): tela inteira, sem moldura, atrás de tudo.
    desktop: Option<Window>,
    next_wid: u32,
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
    px: 0,
    py: 0,
    drag: None,
    capture: None,
    desktop: None,
    next_wid: 0,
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
        win.w.saturating_sub(12 + TITLE_H),
    );
    // Botão de fechar (×) na direita da barra.
    if win.w > TITLE_H * 2 {
        let bx = x + win.w - TITLE_H;
        c.fill_rect(bx, top, TITLE_H, TITLE_H, CLOSE_BG);
        c.draw_text(
            bx + (TITLE_H - CHAR_W) / 2,
            top + 3,
            "x",
            TITLE_FG,
            CLOSE_BG,
            CHAR_W,
        );
    }
    c.blit_bgra(x, y, win.w, win.h, &win.pixels);
}

/// Retângulo ocupado pela janela (com borda e barra de título).
fn frame_rect(w: &Window) -> (usize, usize, usize, usize) {
    let top = w.y.saturating_sub(TITLE_H + 1);
    (w.x.saturating_sub(1), top, w.w + 2, w.h + TITLE_H + 2)
}

fn overlaps(a: (usize, usize, usize, usize), b: (usize, usize, usize, usize)) -> bool {
    a.0 < b.0 + b.2 && b.0 < a.0 + a.2 && a.1 < b.1 + b.3 && b.1 < a.1 + a.3
}

/// Alguma janela acima da `i` a cobre (mesmo que em parte)?
fn covered(g: &Gui, i: usize) -> bool {
    let r = frame_rect(&g.windows[i]);
    g.windows[i + 1..]
        .iter()
        .any(|w| overlaps(r, frame_rect(w)))
}

/// Janela mais de cima sob (x, y) e o que foi atingido.
fn hit(g: &Gui, x: usize, y: usize) -> Option<(usize, Hit)> {
    g.windows.iter().enumerate().rev().find_map(|(i, w)| {
        let inside_x = x >= w.x && x < w.x + w.w;
        if inside_x && y >= w.y && y < w.y + w.h {
            return Some((i, Hit::Content((x - w.x) as i32, (y - w.y) as i32)));
        }
        if inside_x && y + TITLE_H >= w.y && y < w.y {
            let close = w.w > TITLE_H * 2 && x >= w.x + w.w - TITLE_H;
            return Some((i, if close { Hit::Close } else { Hit::Title }));
        }
        None
    })
}

fn repaint_all(g: &Gui) {
    with_screen(|c| {
        match &g.desktop {
            Some(d) => c.blit_bgra(0, 0, d.w, d.h, &d.pixels),
            None => c.fill_rect(0, 0, c.width(), c.height(), DESKTOP),
        }
        for w in &g.windows {
            draw_window(c, w);
        }
    });
}

fn activate(g: &mut Gui) {
    if !g.active {
        g.active = true;
        fb::suspend_console();
        crate::kprintln!("[gui] compositor ativo (console da tela suspenso; log segue na serial)");
        with_screen(|c| c.fill_rect(0, 0, c.width(), c.height(), DESKTOP));
    }
}

#[allow(clippy::too_many_arguments)]
fn open(
    g: &mut Gui,
    owner: TaskId,
    id: u32,
    app: &str,
    title: &str,
    w: usize,
    h: usize,
    grid: Option<Grid>,
) {
    activate(g);
    let slot = (g.created as usize) % 8;
    g.next_wid += 1;
    let win = Window {
        owner,
        id,
        wid: g.next_wid,
        app: app.into(),
        title: title.into(),
        w,
        h,
        x: ORIGIN + slot * CASCADE,
        y: ORIGIN + TITLE_H + slot * CASCADE,
        pixels: alloc::vec![0; w * h * 4],
        grid,
    };
    with_screen(|c| draw_window(c, &win));
    g.windows.push(win);
    g.created += 1;
}

/// Nova janela para a superfície `id` do processo `owner`.
pub fn create(owner: TaskId, id: u32, app: &str, title: &str, w: u32, h: u32) {
    without_interrupts(|| {
        open(
            &mut GUI.lock(),
            owner,
            id,
            app,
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
            open(g, owner, TERM_ID, title, title, w, h, Some(Grid::new()));
        }
        let Some(idx) = g
            .windows
            .iter()
            .position(|w| w.owner == owner && w.id == TERM_ID)
        else {
            return;
        };
        let hidden = covered(g, idx);
        let win = &mut g.windows[idx];
        let Some(grid) = win.grid.as_mut() else {
            return;
        };
        grid.write(text);
        let dirty = grid.render(&mut win.pixels, win.w);
        if hidden {
            g.term_writes += 1;
            repaint_all(g);
            return;
        }
        let win = &g.windows[idx];
        let (x, y, w) = (win.x, win.y, win.w);
        let pixels = &win.pixels;
        let (mut ok, mut bad, mut ink) = (0u64, 0u64, 0u64);
        with_screen(|c| {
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
        if let Some(d) = g
            .desktop
            .as_mut()
            .filter(|d| d.owner == owner && d.id == id)
        {
            d.pixels.copy_from_slice(pixels);
            repaint_all(&g);
            return;
        }
        let Some(i) = g
            .windows
            .iter()
            .position(|w| w.owner == owner && w.id == id)
        else {
            return;
        };
        g.windows[i].pixels.copy_from_slice(pixels);
        if covered(&g, i) {
            g.presents += 1;
            repaint_all(&g);
            return;
        }
        let (x, y, w, h) = (
            g.windows[i].x,
            g.windows[i].y,
            g.windows[i].w,
            g.windows[i].h,
        );
        let expected = (pixels[2], pixels[1], pixels[0]);
        let seen = with_screen(|c| {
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
        let desk = g
            .desktop
            .as_ref()
            .is_some_and(|d| d.owner == owner && d.id == id);
        if desk {
            g.desktop = None;
        }
        if g.windows.len() != before || desk {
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
        let desk = g.desktop.as_ref().is_some_and(|d| d.owner == owner);
        if desk {
            g.desktop = None;
        }
        if g.windows.len() != before || desk {
            repaint_all(&g);
        }
    });
}

/// Processo e superfície com o foco (janela da frente; sem janelas, a área
/// de trabalho).
pub fn focused() -> Option<(TaskId, u32)> {
    without_interrupts(|| {
        let g = GUI.lock();
        g.windows
            .last()
            .or(g.desktop.as_ref())
            .map(|w| (w.owner, w.id))
    })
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

/// Posição da área de conteúdo de uma janela: (x, y, largura, altura).
pub fn window_rect(owner: TaskId, id: u32) -> Option<(usize, usize, usize, usize)> {
    without_interrupts(|| {
        GUI.lock()
            .windows
            .iter()
            .find(|w| w.owner == owner && w.id == id)
            .map(|w| (w.x, w.y, w.w, w.h))
    })
}

/// O que há sob (x, y): dono, superfície e onde (a área de trabalho, se
/// nenhuma janela estiver ali).
pub fn hit_test(x: usize, y: usize) -> Option<(TaskId, u32, Hit)> {
    without_interrupts(|| {
        let g = GUI.lock();
        match hit(&g, x, y) {
            Some((i, h)) => Some((g.windows[i].owner, g.windows[i].id, h)),
            None => desktop_at(&g, x, y).map(|(o, id, lx, ly)| (o, id, Hit::Content(lx, ly))),
        }
    })
}

/// A área de trabalho em (x, y) da tela: (dono, superfície, x, y locais).
fn desktop_at(g: &Gui, x: usize, y: usize) -> Option<(TaskId, u32, i32, i32)> {
    let d = g.desktop.as_ref()?;
    (x < d.w && y < d.h).then_some((d.owner, d.id, x as i32, y as i32))
}

/// Origem do conteúdo de uma superfície (janela ou área de trabalho).
fn origin(g: &Gui, owner: TaskId, id: u32) -> Option<(usize, usize)> {
    g.windows
        .iter()
        .chain(g.desktop.as_ref())
        .find(|w| w.owner == owner && w.id == id)
        .map(|w| (w.x, w.y))
}

/// Eventos de ponteiro a entregar (processo, evento).
pub type Deliveries = Vec<(TaskId, InputEvent)>;

fn pointer_event(kind: EventKind, surface: u32, code: u32, x: i32, y: i32) -> InputEvent {
    InputEvent {
        kind,
        surface,
        code,
        x,
        y,
    }
}

/// O ponteiro foi para (x, y) da tela.
pub fn pointer_move(x: usize, y: usize) -> Deliveries {
    without_interrupts(|| {
        let mut g = GUI.lock();
        let g = &mut *g;
        g.px = x;
        g.py = y;
        fb::with_canvas(|c| {
            let mut cur = CURSOR.lock();
            cur.hide(c);
            cur.x = x.min(c.width().saturating_sub(1));
            cur.y = y.min(c.height().saturating_sub(1));
            cur.visible = true;
            cur.show(c);
        });
        if let Some((owner, id, dx, dy)) = g.drag {
            if let Some(w) = g
                .windows
                .iter_mut()
                .find(|w| w.owner == owner && w.id == id)
            {
                w.x = (x as isize - dx).max(1) as usize;
                w.y = (y as isize - dy).max(TITLE_H as isize + 1) as usize;
            }
            repaint_all(g);
            return Vec::new();
        }
        let target = match g.capture {
            Some((owner, id)) => origin(g, owner, id)
                .map(|(wx, wy)| (owner, id, x as i32 - wx as i32, y as i32 - wy as i32)),
            None => match hit(g, x, y) {
                Some((i, Hit::Content(lx, ly))) => {
                    Some((g.windows[i].owner, g.windows[i].id, lx, ly))
                }
                Some(_) => None,
                None => desktop_at(g, x, y),
            },
        };
        match target {
            Some((owner, id, lx, ly)) if id != TERM_ID => {
                alloc::vec![(owner, pointer_event(EventKind::PointerMove, id, 0, lx, ly))]
            }
            _ => Vec::new(),
        }
    })
}

/// Botão `button` (1 esquerdo, 2 direito, 3 meio) apertado ou solto.
pub fn pointer_button(button: u32, down: bool) -> Deliveries {
    without_interrupts(|| {
        let mut g = GUI.lock();
        let g = &mut *g;
        let (x, y) = (g.px, g.py);
        if !down {
            g.drag = None;
            let Some((owner, id)) = g.capture.take() else {
                return Vec::new();
            };
            let Some((wx, wy)) = origin(g, owner, id) else {
                return Vec::new();
            };
            let (lx, ly) = (x as i32 - wx as i32, y as i32 - wy as i32);
            return alloc::vec![(
                owner,
                pointer_event(EventKind::PointerUp, id, button, lx, ly)
            )];
        }
        let Some((i, h)) = hit(g, x, y) else {
            // Fora das janelas: a área de trabalho, se houver.
            let Some((owner, id, lx, ly)) = desktop_at(g, x, y) else {
                return Vec::new();
            };
            g.capture = Some((owner, id));
            return alloc::vec![(
                owner,
                pointer_event(EventKind::PointerDown, id, button, lx, ly)
            )];
        };
        // Traz para a frente (e dá o foco do teclado).
        let i = if i + 1 != g.windows.len() {
            let w = g.windows.remove(i);
            g.windows.push(w);
            repaint_all(g);
            g.windows.len() - 1
        } else {
            i
        };
        let (owner, id, wx, wy) = {
            let w = &g.windows[i];
            (w.owner, w.id, w.x, w.y)
        };
        match h {
            Hit::Title if button == 1 => {
                g.drag = Some((
                    owner,
                    id,
                    x as isize - wx as isize,
                    y as isize - wy as isize,
                ));
                Vec::new()
            }
            Hit::Close if id != TERM_ID => {
                alloc::vec![(owner, pointer_event(EventKind::Close, id, 0, 0, 0))]
            }
            Hit::Content(lx, ly) if id != TERM_ID => {
                g.capture = Some((owner, id));
                alloc::vec![(
                    owner,
                    pointer_event(EventKind::PointerDown, id, button, lx, ly)
                )]
            }
            _ => Vec::new(),
        }
    })
}

/// Autoteste do cursor: aparece em (x, y) e, ao sair, devolve exatamente os
/// pixels que estavam embaixo. Restaura o estado anterior do cursor.
pub fn cursor_selftest(x: usize, y: usize) -> bool {
    without_interrupts(|| {
        let _g = GUI.lock();
        fb::with_canvas(|c| {
            let grab = |c: &Canvas| -> Vec<Option<Rgb>> {
                (0..CURSOR_W * CURSOR_H)
                    .map(|i| c.get(x + i % CURSOR_W, y + i / CURSOR_W))
                    .collect()
            };
            let mut cur = CURSOR.lock();
            cur.hide(c);
            let (ox, oy, ov) = (cur.x, cur.y, cur.visible);
            let before = grab(c);
            cur.x = x;
            cur.y = y;
            cur.visible = true;
            cur.show(c);
            let drawn = grab(c) != before && c.get(x, y) == Some((0, 0, 0));
            cur.hide(c);
            let restored = grab(c) == before;
            cur.x = ox;
            cur.y = oy;
            cur.visible = ov;
            cur.show(c);
            drawn && restored
        })
        .unwrap_or(false)
    })
}

// --- `sora:app/wm` (A4b) ------------------------------------------------------

/// Dono da área de trabalho, se houver uma.
pub fn desktop_owner() -> Option<TaskId> {
    without_interrupts(|| GUI.lock().desktop.as_ref().map(|d| d.owner))
}

/// Dono e superfície da janela `wid`.
pub fn window_owner(wid: u32) -> Option<(TaskId, u32)> {
    without_interrupts(|| {
        GUI.lock()
            .windows
            .iter()
            .find(|w| w.wid == wid)
            .map(|w| (w.owner, w.id))
    })
}

/// Tamanho da tela (largura, altura).
pub fn screen_size() -> (u32, u32) {
    fb::with_canvas(|c| (c.width() as u32, c.height() as u32)).unwrap_or((0, 0))
}

/// Janelas de trás para a frente (sem a área de trabalho).
pub fn wm_list() -> Vec<sora_host_common::wm::WindowInfo> {
    without_interrupts(|| {
        let g = GUI.lock();
        let last = g.windows.len().saturating_sub(1);
        g.windows
            .iter()
            .enumerate()
            .map(|(i, w)| sora_host_common::wm::WindowInfo {
                id: w.wid,
                app: w.app.clone(),
                title: w.title.clone(),
                focused: i == last,
            })
            .collect()
    })
}

/// Traz a janela `wid` para a frente.
pub fn wm_focus(wid: u32) -> Result<(), String> {
    without_interrupts(|| {
        let mut g = GUI.lock();
        let i = g
            .windows
            .iter()
            .position(|w| w.wid == wid)
            .ok_or_else(|| sora_host_common::wm::no_window(wid))?;
        let w = g.windows.remove(i);
        g.windows.push(w);
        repaint_all(&g);
        Ok(())
    })
}

/// A superfície `id` de `owner` (do tamanho da tela) vira a área de trabalho.
pub fn wm_desktop(owner: TaskId, id: u32, app: &str, w: u32, h: u32) -> Result<(), String> {
    without_interrupts(|| {
        let mut g = GUI.lock();
        if g.desktop.is_some() {
            return Err(sora_host_common::wm::DESKTOP_EXISTS.into());
        }
        activate(&mut g);
        g.desktop = Some(Window {
            owner,
            id,
            wid: 0,
            app: app.into(),
            title: String::new(),
            w: w as usize,
            h: h as usize,
            x: 0,
            y: 0,
            pixels: alloc::vec![0; w as usize * h as usize * 4],
            grid: None,
        });
        repaint_all(&g);
        Ok(())
    })
}
