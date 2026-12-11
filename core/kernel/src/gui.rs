//! Compositor do SORAOS Core (G1): o motor de janelas do vibeOS (`vibe-wm`, via `sora-compositor`)
//! rodando dentro do kernel.
//!
//! - O motor cuida de tudo que é janela: moldura (barra de título, botões, cantos arredondados,
//!   sombra), pilha, foco, mover/maximizar/minimizar, e do **shell** (papel de parede, barra com
//!   lançador e janelas abertas, menu rápido, Alt-Tab). Cada app é um "cliente" do motor e cada
//!   superfície `gfx` (ou terminal) uma janela dele.
//! - O motor desenha num buffer de memória (`back`); só os retângulos que mudaram vão ao
//!   framebuffer (`flush`). O cursor é desenhado pelo motor.
//! - `present` copia o quadro do app para o motor (`commit`) e redesenha na hora. A janela
//!   mostra o pixel do app exatamente (conferido contra o framebuffer: gate `GUI compositor`).
//! - Terminal (A2a): janela com uma grade de texto 80×25 desenhada aqui (`Grid`) e entregue ao
//!   motor como qualquer outra.
//! - Entrada: ponteiro e teclado entram no motor; os eventos dele (movimento, botões, fechar)
//!   viram eventos `sora:app/input` dos apps. O teclado chega aos apps como antes (HID),
//!   exceto quando o lançador, o menu ou o Alt-Tab estão abertos.
//! - O lançador do motor pede para iniciar apps (`HostAction::Launch`): o `inputd` os inicia
//!   (`take_launches`).
//!
//! Locks: `GUI` → framebuffer. O compositor nunca trava `PROCS` (quem chama pode estar com ele).

use alloc::string::String;
use alloc::vec::Vec;

use spin::Mutex;
use x86_64::instructions::interrupts::without_interrupts;

use crate::drivers::fb::{self, CHAR_H, CHAR_W, Rgb};
use crate::sched::TaskId;
use sora_compositor::{AppEntry, ClientId, Compositor, Config, Event, HostAction, Icon};
use sora_host_common::gfx::{EventKind, InputEvent};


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

/// Uma janela do kernel: de quem é e o último quadro (o motor guarda a própria cópia).
struct Meta {
    owner: TaskId,
    id: u32,
    /// Id global da janela (`sora:app/wm`, A4b).
    wid: u32,
    /// Nome do app dono.
    app: String,
    w: usize,
    h: usize,
    /// BGRA8; só nas janelas de terminal (para redesenhar linhas).
    pixels: Vec<u8>,
    grid: Option<Grid>,
}

/// Área de trabalho "virtual" (A4b): o desktop agora é do sistema; um app pode reivindicá-la
/// (a ABI `wm.desktop` continua), mas o motor não a desenha.
struct VirtualDesktop {
    owner: TaskId,
    id: u32,
}

struct Gui {
    comp: Option<Compositor>,
    clients: Vec<(TaskId, ClientId)>,
    wins: Vec<Meta>,
    /// Tela inteira, `0xAARRGGBB`; o motor desenha aqui.
    back: Vec<u32>,
    sw: usize,
    sh: usize,
    created: u64,
    presents: u64,
    verified: u64,
    mismatches: u64,
    /// Escritas em terminais e pixels de texto ("tinta") desenhados.
    term_writes: u64,
    term_ink: u64,
    px: usize,
    py: usize,
    desktop: Option<VirtualDesktop>,
    next_wid: u32,
    launches: Vec<String>,
    power_off: bool,
}

static GUI: Mutex<Gui> = Mutex::new(Gui {
    comp: None,
    clients: Vec::new(),
    wins: Vec::new(),
    back: Vec::new(),
    sw: 0,
    sh: 0,
    created: 0,
    presents: 0,
    verified: 0,
    mismatches: 0,
    term_writes: 0,
    term_ink: 0,
    px: 0,
    py: 0,
    desktop: None,
    next_wid: 0,
    launches: Vec::new(),
    power_off: false,
});

/// Apps que o lançador oferece (só os instalados): (nome, ícone, comando).
const LAUNCHER: &[(&str, Icon, &str)] = &[
    ("Terminal", Icon::Terminal, "shell"),
    ("Editor", Icon::FileText, "edit"),
    ("Paint", Icon::Image, "paint"),
    ("Gradiente", Icon::Image, "gradient"),
    ("Cubo 3D", Icon::Cpu, "cube"),
    ("Discos", Icon::Folder, "disks"),
    ("Sistema", Icon::Info, "sysinfo"),
];

/// Índices de `LAUNCHER` dos apps instalados (lidos do disco **antes** de travar o compositor:
/// ler o VFS com interrupções desligadas travaria).
static INSTALLED: Mutex<Option<Vec<usize>>> = Mutex::new(None);

/// Lê quais apps do lançador estão instalados. Chamar de um contexto que pode ler o disco
/// (nunca de dentro de `create`/`term_write`, que rodam com `PROCS` travado).
pub fn prepare() {
    if INSTALLED.lock().is_some() {
        return;
    }
    let v = (0..LAUNCHER.len())
        .filter(|&i| crate::fs::vfs::read(&alloc::format!("/sys/apps/{}/app.toml", LAUNCHER[i].2)).is_ok())
        .collect();
    *INSTALLED.lock() = Some(v);
}

fn now_ms() -> u64 {
    crate::arch::apic::ticks() * crate::arch::apic::TICK_MS
}

/// Liga o compositor (uma vez): suspende o console, cria o motor e pinta a tela.
fn activate(g: &mut Gui) {
    if g.comp.is_some() {
        return;
    }
    let Some((sw, sh)) = fb::with_canvas(|c| (c.width(), c.height())) else {
        return;
    };
    let apps = INSTALLED
        .lock()
        .as_ref()
        .map(|v| v.iter().map(|&i| &LAUNCHER[i]).map(|(n, ic, c)| AppEntry::new(n, *ic, c)).collect())
        .unwrap_or_default();
    let cfg = Config {
        dark: true,
        // Sem animações: determinístico (gates) e barato no TCG.
        reduce_motion: true,
        software_cursor: true,
        apps,
        ..Config::default()
    };
    let Some(mut comp) = Compositor::new(cfg, sw as i32, sh as i32) else {
        crate::kprintln!("[gui] não foi possível criar o compositor");
        return;
    };
    let (secs, ns) = crate::time::wall();
    if secs != 0 {
        comp.engine.set_wall_clock(now_ms(), Some((secs * 1000 + ns as u64 / 1_000_000) as i64));
    }
    fb::suspend_console();
    crate::kprintln!("[gui] compositor ativo (console da tela suspenso; log segue na serial)");
    g.back = alloc::vec![0; sw * sh];
    g.sw = sw;
    g.sh = sh;
    // O cursor começa no canto (e não no meio da tela, onde taparia as janelas dos testes).
    comp.engine.pointer_motion(now_ms(), sw as i32 - 1, sh as i32 - 1);
    g.px = sw - 1;
    g.py = sh - 1;
    comp.engine.damage_all();
    g.comp = Some(comp);
    frame(g, true);
}

/// Liga o compositor agora (o shell aparece mesmo sem janelas): boot interativo.
pub fn start() {
    prepare();
    without_interrupts(|| activate(&mut GUI.lock()));
}

/// Avança o relógio do motor e, se for hora (ou `force`), desenha e envia ao framebuffer o que
/// mudou. Junta ações do motor (iniciar app, desligar).
fn frame(g: &mut Gui, force: bool) {
    let now = now_ms();
    let Some(comp) = g.comp.as_mut() else { return };
    comp.engine.tick(now);
    if force || comp.engine.frame_due(now) {
        let rects = comp.render(now, &mut g.back, g.sw as i32, g.sh as i32);
        if !rects.is_empty() {
            let (back, sw) = (&g.back, g.sw);
            fb::with_canvas(|c| {
                for r in &rects {
                    let (x, y) = (r.x.max(0) as usize, r.y.max(0) as usize);
                    c.blit_u32(x, y, r.w.max(0) as usize, r.h.max(0) as usize, back, sw);
                }
            });
        }
    }
    while let Some(a) = comp.engine.next_action() {
        match a {
            HostAction::Launch { command } => g.launches.push(command),
            HostAction::PowerOff | HostAction::Reboot => g.power_off = true,
            _ => {}
        }
    }
}

/// Chamado a cada tick pelo `inputd`: relógio, animações e quadros.
pub fn tick() -> Deliveries {
    without_interrupts(|| {
        let mut g = GUI.lock();
        frame(&mut g, false);
        collect(&mut g)
    })
}

/// Apps que o lançador pediu para iniciar (esvazia a fila).
pub fn take_launches() -> Vec<String> {
    without_interrupts(|| core::mem::take(&mut GUI.lock().launches))
}

/// O usuário pediu para desligar (menu do shell)?
pub fn take_power_off() -> bool {
    without_interrupts(|| core::mem::take(&mut GUI.lock().power_off))
}

fn client_for(g: &mut Gui, owner: TaskId, app: &str) -> Option<ClientId> {
    if let Some((_, c)) = g.clients.iter().find(|(o, _)| *o == owner) {
        return Some(*c);
    }
    let c = g.comp.as_mut()?.connect(now_ms(), app)?;
    g.clients.push((owner, c));
    Some(c)
}

/// Id da janela no motor (não pode ser 0).
fn cid(id: u32) -> u32 {
    id + 1
}

fn owner_of(g: &Gui, c: ClientId) -> Option<TaskId> {
    g.clients.iter().find(|(_, cl)| *cl == c).map(|(o, _)| *o)
}

/// Eventos de ponteiro a entregar (processo, evento).
pub type Deliveries = Vec<(TaskId, InputEvent)>;

fn ev(kind: EventKind, surface: u32, code: u32, x: i32, y: i32) -> InputEvent {
    InputEvent { kind, surface, code, x, y }
}

/// Traduz os eventos do motor para eventos dos apps.
fn collect(g: &mut Gui) -> Deliveries {
    let Some(comp) = g.comp.as_mut() else { return Vec::new() };
    let events = comp.drain_events();
    let mut out = Vec::new();
    for (client, e) in events {
        let Some(owner) = owner_of(g, client) else { continue };
        let term = |w: u32| w.saturating_sub(1) == TERM_ID;
        let e = match e {
            Event::PointerMotion { window, x, y } if !term(window) => {
                ev(EventKind::PointerMove, window - 1, 0, x, y)
            }
            Event::PointerButton { window, x, y, button, pressed, .. } if !term(window) => {
                let code = match button {
                    sora_compositor::Button::Left => 1,
                    sora_compositor::Button::Right => 2,
                    sora_compositor::Button::Middle => 3,
                    _ => continue,
                };
                ev(if pressed { EventKind::PointerDown } else { EventKind::PointerUp }, window - 1, code, x, y)
            }
            Event::CloseRequested { window } if !term(window) => ev(EventKind::Close, window - 1, 0, 0, 0),
            _ => continue,
        };
        out.push((owner, e));
    }
    out
}

fn find(g: &Gui, owner: TaskId, id: u32) -> Option<usize> {
    g.wins.iter().position(|w| w.owner == owner && w.id == id)
}

#[allow(clippy::too_many_arguments)]
fn open(g: &mut Gui, owner: TaskId, id: u32, app: &str, title: &str, w: usize, h: usize, grid: Option<Grid>) {
    activate(g);
    let Some(client) = client_for(g, owner, app) else { return };
    g.next_wid += 1;
    let wid = g.next_wid;
    let pixels = if grid.is_some() { alloc::vec![0; w * h * 4] } else { Vec::new() };
    g.wins.push(Meta { owner, id, wid, app: app.into(), w, h, pixels, grid });
    if let Some(comp) = g.comp.as_mut() {
        comp.create_window(now_ms(), client, cid(id), title, w as u32, h as u32);
    }
    g.created += 1;
}

/// Nova janela para a superfície `id` do processo `owner`.
pub fn create(owner: TaskId, id: u32, app: &str, title: &str, w: u32, h: u32) {
    without_interrupts(|| open(&mut GUI.lock(), owner, id, app, title, w as usize, h as usize, None));
}

/// BGRA8 do app → `0xAARRGGBB` opaco (o conteúdo do app não tem transparência).
fn to_argb(bytes: &[u8]) -> Vec<u32> {
    bytes
        .chunks_exact(4)
        .map(|p| 0xff00_0000 | (p[2] as u32) << 16 | (p[1] as u32) << 8 | p[0] as u32)
        .collect()
}

/// O pixel `(lx, ly)` da janela (local) está na tela e é o que o app mandou? `None` = não dá
/// para conferir (janela coberta, minimizada, fora da tela).
fn verify_at(g: &Gui, owner: TaskId, id: u32, lx: usize, ly: usize, want: Rgb) -> Option<bool> {
    let comp = g.comp.as_ref()?;
    let infos = comp.engine.windows();
    let top = infos.iter().rev().find(|i| i.mapped && !i.minimized)?;
    let me = infos.iter().find(|i| i.id == cid(id) && owner_of(g, i.client) == Some(owner))?;
    if top.client != me.client || top.id != me.id {
        return None;
    }
    let (x, y) = (me.content.x + lx as i32, me.content.y + ly as i32);
    if x < 0 || y < 0 {
        return None;
    }
    // Os cantos de baixo são arredondados (raio 10) e a borda suaviza: fora dos cantos.
    let (cw, ch) = (me.content.w, me.content.h);
    let (lx, ly) = (lx as i32, ly as i32);
    if cw >= 40 && ch >= 40 && (lx < 12 || lx + 12 > cw) && (ly < 12 || ly + 12 > ch) {
        return None;
    }
    // O cursor (até 64 px) pode estar por cima.
    if x >= g.px as i32 - 4 && x < g.px as i32 + 68 && y >= g.py as i32 - 4 && y < g.py as i32 + 68 {
        return None;
    }
    let seen = fb::with_canvas(|c| c.get(x as usize, y as usize))??;
    // Janelas minúsculas ficam inteiras nos cantos arredondados: aceita uma pequena diferença.
    let near = |a: u8, b: u8| a.abs_diff(b) <= 16;
    let same = near(seen.0, want.0) && near(seen.1, want.1) && near(seen.2, want.2);
    if !same {
        crate::kprintln!("[gui] pixel ({x},{y}) viu {seen:?}, esperado {want:?}; conteúdo {:?}", me.content);
    }
    Some(same)
}

/// Escreve no terminal do processo (abre a janela na primeira vez).
pub fn term_write(owner: TaskId, title: &str, text: &str) {
    without_interrupts(|| {
        let mut g = GUI.lock();
        let g = &mut *g;
        if find(g, owner, TERM_ID).is_none() {
            let (w, h) = (TERM_COLS * CHAR_W, TERM_ROWS * CHAR_H);
            open(g, owner, TERM_ID, title, title, w, h, Some(Grid::new()));
        }
        let Some(idx) = find(g, owner, TERM_ID) else { return };
        let win = &mut g.wins[idx];
        let Some(grid) = win.grid.as_mut() else { return };
        grid.write(text);
        let dirty = grid.render(&mut win.pixels, win.w);
        let (w, h) = (win.w, win.h);
        // "Tinta": pixels de texto nas linhas que mudaram.
        let mut ink = 0u64;
        for row in (0..TERM_ROWS).filter(|r| dirty[*r]) {
            for p in win.pixels[row * CHAR_H * w * 4..(row + 1) * CHAR_H * w * 4].chunks_exact(4) {
                if (p[2], p[1], p[0]) != TERM_BG {
                    ink += 1;
                }
            }
        }
        let frame_px = to_argb(&win.pixels);
        let client = g.clients.iter().find(|(o, _)| *o == owner).map(|(_, c)| *c);
        if let (Some(comp), Some(client)) = (g.comp.as_mut(), client) {
            comp.commit(now_ms(), client, cid(TERM_ID), w as u32, h as u32, &frame_px);
        }
        frame(g, true);
        g.term_writes += 1;
        g.term_ink += ink;
        // Confere as linhas sujas contra o framebuffer (se a janela está à vista).
        let (mut ok, mut bad) = (0u64, 0u64);
        for row in (0..TERM_ROWS).filter(|r| dirty[*r]) {
            let y = row * CHAR_H + CHAR_H / 2;
            for x in (0..w).step_by(7) {
                let i = (y * w + x) * 4;
                let p = &g.wins[idx].pixels[i..i + 4];
                match verify_at(g, owner, TERM_ID, x, y, (p[2], p[1], p[0])) {
                    Some(true) => ok += 1,
                    Some(false) => bad += 1,
                    None => {}
                }
            }
        }
        if bad == 0 && ok > 0 {
            g.verified += 1;
        } else if bad > 0 {
            g.mismatches += 1;
        }
        let _ = h;
    });
}

/// Atualiza o conteúdo de uma janela (pixels já validados: `w * h * 4`).
pub fn present(owner: TaskId, id: u32, pixels: &[u8]) {
    without_interrupts(|| {
        let mut g = GUI.lock();
        let g = &mut *g;
        if g.desktop.as_ref().is_some_and(|d| d.owner == owner && d.id == id) {
            return; // o desktop é do sistema: o quadro do app não é desenhado
        }
        let Some(i) = find(g, owner, id) else { return };
        let (w, h) = (g.wins[i].w, g.wins[i].h);
        let client = g.clients.iter().find(|(o, _)| *o == owner).map(|(_, c)| *c);
        let (Some(comp), Some(client)) = (g.comp.as_mut(), client) else { return };
        comp.commit(now_ms(), client, cid(id), w as u32, h as u32, &to_argb(pixels));
        frame(g, true);
        g.presents += 1;
        // Confere o pixel do meio da janela.
        let (mx, my) = (w / 2, h / 2);
        let k = (my * w + mx) * 4;
        if let Some(p) = pixels.get(k..k + 3)
            && let Some(ok) = verify_at(g, owner, id, mx, my, (p[2], p[1], p[0]))
        {
            if ok {
                g.verified += 1;
            } else {
                g.mismatches += 1;
            }
        }
    });
}

fn drop_window(g: &mut Gui, owner: TaskId, id: u32) {
    if let Some(i) = find(g, owner, id) {
        g.wins.remove(i);
        let client = g.clients.iter().find(|(o, _)| *o == owner).map(|(_, c)| *c);
        if let (Some(comp), Some(client)) = (g.comp.as_mut(), client) {
            comp.destroy_window(now_ms(), client, cid(id));
        }
        frame(g, true);
    }
}

pub fn destroy(owner: TaskId, id: u32) {
    without_interrupts(|| {
        let mut g = GUI.lock();
        if g.desktop.as_ref().is_some_and(|d| d.owner == owner && d.id == id) {
            g.desktop = None;
        }
        drop_window(&mut g, owner, id);
    });
}

/// Remove todas as janelas de um processo (chamado quando ele é liberado).
pub fn forget_owner(owner: TaskId) {
    without_interrupts(|| {
        let mut g = GUI.lock();
        if g.desktop.as_ref().is_some_and(|d| d.owner == owner) {
            g.desktop = None;
        }
        g.wins.retain(|w| w.owner != owner);
        if let Some(pos) = g.clients.iter().position(|(o, _)| *o == owner) {
            let (_, client) = g.clients.remove(pos);
            if let Some(comp) = g.comp.as_mut() {
                comp.engine.client_disconnected(now_ms(), client);
            }
            frame(&mut g, true);
        }
    });
}

/// Processo e superfície com o foco (janela da frente).
pub fn focused() -> Option<(TaskId, u32)> {
    without_interrupts(|| {
        let g = GUI.lock();
        let (client, w) = g.comp.as_ref()?.engine.focused()?;
        Some((owner_of(&g, client)?, w.saturating_sub(1)))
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
        let g = GUI.lock();
        let comp = g.comp.as_ref()?;
        comp.engine
            .windows()
            .into_iter()
            .find(|i| i.id == cid(id) && owner_of(&g, i.client) == Some(owner))
            .map(|i| (i.content.x.max(0) as usize, i.content.y.max(0) as usize, i.content.w as usize, i.content.h as usize))
    })
}

/// Moldura da janela (com barra de título): (x, y, largura, altura).
pub fn frame_rect(owner: TaskId, id: u32) -> Option<(i32, i32, i32, i32)> {
    without_interrupts(|| {
        let g = GUI.lock();
        g.comp
            .as_ref()?
            .engine
            .windows()
            .into_iter()
            .find(|i| i.id == cid(id) && owner_of(&g, i.client) == Some(owner))
            .map(|i| (i.frame.x, i.frame.y, i.frame.w, i.frame.h))
    })
}

/// Onde o ponteiro está em relação a uma janela.
pub fn hit_test(x: usize, y: usize) -> Option<(TaskId, u32, Hit)> {
    without_interrupts(|| {
        let g = GUI.lock();
        let comp = g.comp.as_ref()?;
        let (px, py) = (x as i32, y as i32);
        comp.engine.windows().into_iter().rev().filter(|i| i.mapped && !i.minimized).find_map(|i| {
            let f = i.frame;
            if px < f.x || py < f.y || px >= f.x + f.w || py >= f.y + f.h {
                return None;
            }
            let owner = owner_of(&g, i.client)?;
            let surface = i.id - 1;
            let c = i.content;
            if px >= c.x && py >= c.y && px < c.x + c.w && py < c.y + c.h {
                return Some((owner, surface, Hit::Content(px - c.x, py - c.y)));
            }
            // Botão de fechar: o último da barra (34×28, a 6 px da direita).
            let close = px >= f.x + f.w - 6 - 34 && px < f.x + f.w - 6 && py < c.y;
            Some((owner, surface, if close { Hit::Close } else { Hit::Title }))
        })
    })
}

/// O ponteiro foi para (x, y) da tela.
pub fn pointer_move(x: usize, y: usize) -> Deliveries {
    without_interrupts(|| {
        let mut g = GUI.lock();
        let g = &mut *g;
        g.px = x;
        g.py = y;
        if let Some(comp) = g.comp.as_mut() {
            comp.engine.pointer_motion(now_ms(), x as i32, y as i32);
        }
        frame(g, true);
        collect(g)
    })
}

/// Botão `button` (1 esquerdo, 2 direito, 3 meio) apertado ou solto.
pub fn pointer_button(button: u32, down: bool) -> Deliveries {
    without_interrupts(|| {
        let mut g = GUI.lock();
        let g = &mut *g;
        let b = match button {
            1 => sora_compositor::Button::Left,
            2 => sora_compositor::Button::Right,
            3 => sora_compositor::Button::Middle,
            _ => return Vec::new(),
        };
        if let Some(comp) = g.comp.as_mut() {
            comp.engine.pointer_button(now_ms(), b, down);
        }
        frame(g, true);
        collect(g)
    })
}

/// Uso HID → código evdev (o motor trata layout, modificadores e atalhos a partir do evdev).
fn evdev_from_hid(hid: u32) -> Option<u16> {
    const LETTERS: [u16; 26] = [
        30, 48, 46, 32, 18, 33, 34, 35, 23, 36, 37, 38, 50, 49, 24, 25, 16, 19, 31, 20, 22, 47, 17,
        45, 21, 44,
    ];
    Some(match hid {
        0x04..=0x1D => LETTERS[(hid - 0x04) as usize],
        0x1E..=0x26 => 2 + (hid - 0x1E) as u16, // 1..9
        0x27 => 11,                             // 0
        0x28 => 28,
        0x29 => 1,
        0x2A => 14,
        0x2B => 15,
        0x2C => 57,
        0x2D => 12,
        0x2E => 13,
        0x2F => 26,
        0x30 => 27,
        0x31 => 43,
        0x33 => 39,
        0x34 => 40,
        0x35 => 41,
        0x36 => 51,
        0x37 => 52,
        0x38 => 53,
        0x39 => 58,
        0x3A..=0x43 => 59 + (hid - 0x3A) as u16, // F1..F10
        0x44 => 87,
        0x45 => 88,
        0x49 => 110,
        0x4A => 102,
        0x4B => 104,
        0x4C => 111,
        0x4D => 107,
        0x4E => 109,
        0x4F => 106,
        0x50 => 105,
        0x51 => 108,
        0x52 => 103,
        0xE0 => 29,
        0xE1 => 42,
        0xE2 => 56,
        0xE3 => 125,
        0xE4 => 97,
        0xE5 => 54,
        0xE6 => 100,
        0xE7 => 126,
        _ => return None,
    })
}

/// Alimenta o motor com uma tecla (atalhos, lançador, Alt-Tab). Devolve `true` se o shell a usou
/// (lançador, menu ou Alt-Tab abertos): o app não deve recebê-la.
pub fn key(hid: u32, down: bool) -> (bool, Deliveries) {
    without_interrupts(|| {
        let mut g = GUI.lock();
        let g = &mut *g;
        let Some(code) = evdev_from_hid(hid) else { return (false, Vec::new()) };
        let Some(comp) = g.comp.as_mut() else { return (false, Vec::new()) };
        let overlay = |c: &Compositor| {
            c.engine.launcher_open() || c.engine.switcher_open() || c.engine.menu_open()
        };
        let before = overlay(comp);
        comp.engine.key(now_ms(), code, down);
        let consumed = before || overlay(comp);
        frame(g, true);
        (consumed, collect(g))
    })
}

/// Autoteste do cursor: aparece em (x, y) e, ao sair, devolve exatamente os pixels que estavam
/// embaixo.
pub fn cursor_selftest(x: usize, y: usize) -> bool {
    let grab = || -> Vec<Option<Rgb>> {
        fb::with_canvas(|c| {
            (0..11 * 16).map(|i| c.get(x + i % 11, y + i / 11)).collect()
        })
        .unwrap_or_default()
    };
    let (ox, oy) = without_interrupts(|| {
        let mut g = GUI.lock();
        activate(&mut g);
        (g.px, g.py)
    });
    let _ = pointer_move(1, 1);
    let before = grab();
    let _ = pointer_move(x, y);
    let drawn = grab() != before;
    let _ = pointer_move(1, 1);
    let restored = grab() == before;
    let _ = pointer_move(ox, oy);
    drawn && restored
}

// --- `sora:app/wm` (A4b) ------------------------------------------------------

/// Dono da área de trabalho reivindicada por um app, se houver.
pub fn desktop_owner() -> Option<TaskId> {
    without_interrupts(|| GUI.lock().desktop.as_ref().map(|d| d.owner))
}

/// Dono e superfície da janela `wid`.
pub fn window_owner(wid: u32) -> Option<(TaskId, u32)> {
    without_interrupts(|| GUI.lock().wins.iter().find(|w| w.wid == wid).map(|w| (w.owner, w.id)))
}

/// Tamanho da tela (largura, altura).
pub fn screen_size() -> (u32, u32) {
    fb::with_canvas(|c| (c.width() as u32, c.height() as u32)).unwrap_or((0, 0))
}

/// Janelas de trás para a frente.
pub fn wm_list() -> Vec<sora_host_common::wm::WindowInfo> {
    without_interrupts(|| {
        let g = GUI.lock();
        let Some(comp) = g.comp.as_ref() else { return Vec::new() };
        let mut list: Vec<_> = comp
            .engine
            .windows()
            .into_iter()
            .filter_map(|i| {
                let owner = owner_of(&g, i.client)?;
                let m = g.wins.iter().find(|w| w.owner == owner && cid(w.id) == i.id)?;
                Some(sora_host_common::wm::WindowInfo {
                    id: m.wid,
                    app: m.app.clone(),
                    title: i.title,
                    focused: i.focused,
                })
            })
            .collect();
        // O motor só dá o foco a uma janela depois do primeiro quadro; até lá, a da frente.
        if !list.iter().any(|w| w.focused)
            && let Some(last) = list.last_mut()
        {
            last.focused = true;
        }
        list
    })
}

/// Pede o foco da janela `wid`. O motor ainda não tem um pedido de foco vindo do host (o foco
/// vem de cliques e do Alt-Tab): a janela precisa existir; o foco em si não muda.
pub fn wm_focus(wid: u32) -> Result<(), String> {
    without_interrupts(|| {
        let g = GUI.lock();
        g.wins
            .iter()
            .any(|w| w.wid == wid)
            .then_some(())
            .ok_or_else(|| sora_host_common::wm::no_window(wid))
    })
}

/// Um app reivindica a área de trabalho (A4b). O desktop agora é o shell do sistema, que
/// continua desenhando; a ABI segue igual nas duas edições (só um dono por vez).
pub fn wm_desktop(owner: TaskId, id: u32, _app: &str, _w: u32, _h: u32) -> Result<(), String> {
    without_interrupts(|| {
        let mut g = GUI.lock();
        if g.desktop.is_some() {
            return Err(sora_host_common::wm::DESKTOP_EXISTS.into());
        }
        g.desktop = Some(VirtualDesktop { owner, id });
        Ok(())
    })
}
