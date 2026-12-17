//! Compositor do SORAOS Core (G1): o motor de janelas do vibeOS (`sora-wm`, via `sora-compositor`)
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

use core::sync::atomic::{AtomicU64, Ordering as AtomicOrdering};
use spin::Mutex;
use x86_64::instructions::interrupts::without_interrupts;

use crate::drivers::fb::{self, CHAR_H, CHAR_W, Rgb};
use crate::sched::TaskId;
use sora_compositor::bridge::{FromComp, WinGeom};
use sora_compositor::{AppEntry, ClientId, Compositor, Config, Event, HostAction};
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
    /// Título da janela.
    title: String,
    /// Quadros enviados ao `compd` (a conferência de pixels é por amostragem).
    commits: u32,
    /// Número da última operação enviada ao `compd` para esta janela (modo remoto).
    last_seq: u32,
}

/// Última foto que o `compd` mandou (modo remoto).
struct Snap {
    ops: u32,
    px: i32,
    py: i32,
    wins: Vec<WinGeom>,
}

/// Chaves de cliente a partir daqui são de testes (não são processos): os eventos que voltam para
/// elas ficam em `stray`.
pub const TEST_KEY_BASE: u32 = 0x7000_0000;

/// Uma janela como o compositor (local ou remoto) a vê.
struct Geo {
    owner: TaskId,
    /// Id da janela no motor (`cid`).
    id: u32,
    title: String,
    mapped: bool,
    minimized: bool,
    focused: bool,
    frame: (i32, i32, i32, i32),
    content: (i32, i32, i32, i32),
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
    /// Quadros entregues pelo caminho de swapchain mapeado (sem cópia no kernel).
    mapped_commits: u64,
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
    /// O desenho é feito pelo `compd` (ring 3), não por `comp`.
    remote: bool,
    rclients: Vec<TaskId>,
    snap: Snap,
    sent_ops: u32,
    stray: Vec<(u32, u32, u8, i32, i32)>,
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
    mapped_commits: 0,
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
    remote: false,
    rclients: Vec::new(),
    snap: Snap { ops: 0, px: 0, py: 0, wins: Vec::new() },
    sent_ops: 0,
    stray: Vec::new(),
});

use sora_compositor::{LAUNCHER, evdev_from_hid};

/// Índices de `LAUNCHER` dos apps instalados (lidos do disco **antes** de travar o compositor:
/// ler o VFS com interrupções desligadas travaria).
static INSTALLED: Mutex<Option<Vec<usize>>> = Mutex::new(None);

/// Lê quais apps do lançador estão instalados. Chamar de um contexto que pode ler o disco
/// (nunca de dentro de `create`/`term_write`, que rodam com `PROCS` travado).
pub fn prepare() {
    if INSTALLED.lock().is_some() {
        return;
    }
    let v: Vec<usize> = (0..LAUNCHER.len())
        .filter(|&i| crate::fs::vfs::read(&alloc::format!("/sys/apps/{}/app.toml", LAUNCHER[i].2)).is_ok())
        .collect();
    *INSTALLED.lock() = Some(v.clone());
    start_remote(&v);
}

/// Liga o compositor de ring 3 (`compd`), se a sysimg o tiver; senão o desenho fica no kernel.
fn start_remote(installed: &[usize]) {
    if fb::raw().is_none() || without_interrupts(|| GUI.lock().remote) {
        return;
    }
    let apps: Vec<u8> = installed.iter().map(|&i| i as u8).collect();
    if crate::compd::start(&apps).is_err() {
        return;
    }
    let mut ready = None;
    for _ in 0..600 {
        ready = crate::compd::ready();
        if ready.is_some() || !crate::compd::running() {
            break;
        }
        crate::sched::sleep_ticks(1);
    }
    let Some((w, h)) = ready else {
        crate::kprintln!("[gui] compd não ficou pronto: o desenho fica no kernel");
        crate::compd::stop();
        return;
    };
    // O `compd` desenha o desktop logo depois de avisar que está pronto: este é o "primeiro quadro" do boot.
    if FIRST_FRAME_NS.load(AtomicOrdering::Relaxed) == 0 {
        FIRST_FRAME_NS.store(crate::time::monotonic_ns().max(1), AtomicOrdering::Relaxed);
    }
    fb::suspend_console();
    if let Some(task) = crate::compd::task() {
        crate::input::set_default_sink(task);
    }
    without_interrupts(|| {
        let mut g = GUI.lock();
        g.remote = true;
        g.sw = w as usize;
        g.sh = h as usize;
        g.px = w as usize - 1;
        g.py = h as usize - 1;
    });
    // O compositor sobe com o padrão; manda as preferências do usuário (tema, fuso, relógio).
    crate::settings::apply();
    crate::kprintln!("[gui] compositor em ring 3 (compd) ativo (console da tela suspenso; log segue na serial)");
}

fn now_ms() -> u64 {
    crate::arch::apic::ticks() * crate::arch::apic::TICK_MS
}

/// Liga o compositor (uma vez): suspende o console, cria o motor e pinta a tela.
fn activate(g: &mut Gui) {
    if g.comp.is_some() || g.remote {
        return;
    }
    let Some((sw, sh)) = fb::with_canvas(|c| (c.width(), c.height())) else {
        return;
    };
    let apps = INSTALLED
        .lock()
        .as_ref()
        .map(|v| v.iter().filter_map(|&i| sora_compositor::launcher_entry(i)).collect())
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
    if FIRST_FRAME_NS.load(AtomicOrdering::Relaxed) == 0 {
        FIRST_FRAME_NS.store(crate::time::monotonic_ns().max(1), AtomicOrdering::Relaxed);
    }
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
    without_interrupts(|| {
        let mut g = GUI.lock();
        if !g.remote {
            activate(&mut g);
        }
    });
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
    if remote() {
        return pump();
    }
    without_interrupts(|| {
        let mut g = GUI.lock();
        frame(&mut g, false);
        collect(&mut g)
    })
}

/// O desktop está sendo desenhado pelo `compd` (ring 3)? `false` depois de um fallback.
pub fn remote_mode() -> bool {
    remote()
}

/// Lê o que o compositor de ring 3 mandou e, se ele morreu, devolve o desenho ao kernel.
pub fn poll_compositor() {
    settle();
}

fn remote() -> bool {
    without_interrupts(|| GUI.lock().remote)
}

/// Lê o que o `compd` mandou (quadros, eventos para apps, pedidos do shell). Nunca chamar com
/// `GUI` travado.
fn pump() -> Deliveries {
    let mut out = Vec::new();
    if !crate::compd::running() {
        // O compositor de ring 3 morreu: o kernel volta a desenhar.
        crate::compd::stop();
        without_interrupts(|| fallback_local(&mut GUI.lock()));
        return out;
    }
    let msgs = crate::compd::poll();
    if msgs.is_empty() {
        return out;
    }
    without_interrupts(|| {
        let mut g = GUI.lock();
        let g = &mut *g;
        for m in msgs {
            match m {
                FromComp::Frame { ops, px, py, wins } => {
                    if FIRST_FRAME_NS.load(AtomicOrdering::Relaxed) == 0 {
                        FIRST_FRAME_NS.store(crate::time::monotonic_ns().max(1), AtomicOrdering::Relaxed);
                    }
                    g.snap = Snap { ops, px, py, wins };
                    g.px = px.max(0) as usize;
                    g.py = py.max(0) as usize;
                }
                FromComp::Deliver { key, window, kind, code, x, y } => {
                    if key >= TEST_KEY_BASE {
                        if g.stray.len() < 64 {
                            g.stray.push((key, window, kind, x, y));
                        }
                        continue;
                    }
                    let surface = window.saturating_sub(1);
                    let k = match kind {
                        0 => EventKind::KeyDown,
                        1 => EventKind::KeyUp,
                        2 => EventKind::PointerMove,
                        3 => EventKind::PointerDown,
                        4 => EventKind::PointerUp,
                        5 => EventKind::Close,
                        7 => EventKind::Scroll,
                        _ => continue,
                    };
                    let pointer = !matches!(k, EventKind::KeyDown | EventKind::KeyUp);
                    // O × do terminal chega (fecha a sessão); o resto do ponteiro, não.
                    if pointer && surface == TERM_ID && k != EventKind::Close {
                        continue;
                    }
                    out.push((key as TaskId, ev(k, surface, code, x, y)));
                }
                FromComp::Resize { key, window, width, height } => {
                    // O compositor quer um tamanho novo: avisa o app, que responde com `surface.resize`.
                    if key < TEST_KEY_BASE {
                        out.push((
                            key as TaskId,
                            ev(EventKind::Resize, window.saturating_sub(1), 0, width as i32, height as i32),
                        ));
                    }
                }
                FromComp::Launch { name } => g.launches.push(name),
                FromComp::PowerOff => g.power_off = true,
                FromComp::Verified { ok, bad, .. } => {
                    if bad == 0 && ok > 0 {
                        g.verified += 1;
                    } else if bad > 0 {
                        g.mismatches += 1;
                    }
                }
                FromComp::Ready { .. } | FromComp::Released { .. } => {}
            }
        }
    });
    out
}

/// Instante (`time::monotonic_ns`) em que o kernel recebeu do `compd` o primeiro quadro desenhado; 0 = ainda não.
static FIRST_FRAME_NS: AtomicU64 = AtomicU64::new(0);

/// Primeiro quadro entregue a uma janela (um app apresentou, ou o `compd` desenhou), em ns desde a calibração do TSC.
pub fn first_frame_ns() -> Option<u64> {
    match FIRST_FRAME_NS.load(AtomicOrdering::Relaxed) {
        0 => None,
        n => Some(n),
    }
}

/// Entrega já o que o `compd` mandou (para consultas que precisam do estado atual).
fn settle() {
    if remote() {
        for (owner, e) in pump() {
            crate::input::deliver_event(owner, e);
        }
    }
}

/// Espera o `compd` desenhar e conferir o que já recebeu (para ler os contadores).
fn settle_wait() {
    if !remote() {
        return;
    }
    let target = crate::compd::ops_sent();
    for _ in 0..300 {
        settle();
        if crate::compd::quiescent() && without_interrupts(|| GUI.lock().snap.ops.wrapping_sub(target) as i32 >= 0) {
            break;
        }
        crate::sched::sleep_ticks(1);
    }
    // Dá um tempo para as conferências do último quadro chegarem.
    crate::sched::sleep_ticks(3);
    settle();
}

/// Eventos de teste (chaves ≥ `TEST_KEY_BASE`) que o `compd` devolveu: `(chave, janela, tipo, x, y)`.
pub fn take_stray() -> Vec<(u32, u32, u8, i32, i32)> {
    settle();
    without_interrupts(|| core::mem::take(&mut GUI.lock().stray))
}

/// O `compd` morreu: o motor do kernel assume e recria as janelas (o conteúdo volta no próximo
/// `present` de cada app).
fn fallback_local(g: &mut Gui) {
    if !g.remote {
        return;
    }
    g.remote = false;
    g.rclients.clear();
    g.snap.wins.clear();
    activate(g);
    let wins: Vec<(TaskId, u32, String, usize, usize)> =
        g.wins.iter().map(|w| (w.owner, w.id, w.app.clone(), w.w, w.h)).collect();
    for (owner, id, app, w, h) in wins {
        let Some(client) = client_for(g, owner, &app) else { continue };
        if let Some(comp) = g.comp.as_mut() {
            comp.create_window(now_ms(), client, cid(id), &app, w as u32, h as u32);
        }
    }
    crate::kprintln!("[gui] compd terminou: o kernel voltou a desenhar");
}

/// Apps que o lançador pediu para iniciar (esvazia a fila).
pub fn take_launches() -> Vec<String> {
    without_interrupts(|| core::mem::take(&mut GUI.lock().launches))
}

/// Pedidos de `power.off` recebidos (o gate `POWER off` confere).
static POWER_REQUESTS: core::sync::atomic::AtomicU32 = core::sync::atomic::AtomicU32::new(0);
/// Só para os gates: conta o pedido sem desligar (senão o QEMU sairia no meio da verificação).
static POWER_DRY_RUN: core::sync::atomic::AtomicBool = core::sync::atomic::AtomicBool::new(false);

/// Um app com a capability `power` pediu para desligar (`power.off`).
pub fn request_power_off() {
    use core::sync::atomic::Ordering::SeqCst;
    POWER_REQUESTS.fetch_add(1, SeqCst);
    if !POWER_DRY_RUN.load(SeqCst) {
        without_interrupts(|| GUI.lock().power_off = true);
    }
}

/// Quantos `power.off` chegaram até agora.
pub fn power_requests() -> u32 {
    POWER_REQUESTS.load(core::sync::atomic::Ordering::SeqCst)
}

/// Liga ou desliga o modo de teste de `power.off` (não desliga de verdade).
pub fn set_power_dry_run(on: bool) {
    POWER_DRY_RUN.store(on, core::sync::atomic::Ordering::SeqCst);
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
            Event::CloseRequested { window } => ev(EventKind::Close, window - 1, 0, 0, 0),
            _ => continue,
        };
        out.push((owner, e));
    }
    out
}

fn find(g: &Gui, owner: TaskId, id: u32) -> Option<usize> {
    g.wins.iter().position(|w| w.owner == owner && w.id == id)
}

/// Apps que tratam o evento `resize` (refazem o layout no tamanho novo): só estes ganham o botão de
/// maximizar e as bordas de arrastar. Os demais têm tamanho fixo (layout em constantes).
fn resizable_app(app: &str) -> bool {
    matches!(app, "terminal")
}

#[allow(clippy::too_many_arguments)]
fn open(g: &mut Gui, owner: TaskId, id: u32, app: &str, title: &str, w: usize, h: usize, grid: Option<Grid>) {
    if g.remote {
        let key = owner as u32;
        if !g.rclients.contains(&owner) {
            crate::compd::connect(key, app);
            g.rclients.push(owner);
        }
        g.next_wid += 1;
        let wid = g.next_wid;
        let pixels = if grid.is_some() { alloc::vec![0; w * h * 4] } else { Vec::new() };
        g.sent_ops = g.sent_ops.wrapping_add(1);
        let last_seq = g.sent_ops;
        g.wins.push(Meta { owner, id, wid, app: app.into(), w, h, pixels, grid, last_seq, title: title.into(), commits: 0 });
        crate::compd::create_window(key, cid(id), w as u32, h as u32, title, resizable_app(app));
        g.created += 1;
        return;
    }
    activate(g);
    let Some(client) = client_for(g, owner, app) else { return };
    g.next_wid += 1;
    let wid = g.next_wid;
    let pixels = if grid.is_some() { alloc::vec![0; w * h * 4] } else { Vec::new() };
    g.wins.push(Meta { owner, id, wid, app: app.into(), w, h, pixels, grid, last_seq: 0, title: title.into(), commits: 0 });
    if let Some(comp) = g.comp.as_mut() {
        comp.create_window_with(now_ms(), client, cid(id), title, w as u32, h as u32, resizable_app(app));
    }
    g.created += 1;
}

/// Nova janela para a superfície `id` do processo `owner`.
pub fn create(owner: TaskId, id: u32, app: &str, title: &str, w: u32, h: u32) {
    without_interrupts(|| open(&mut GUI.lock(), owner, id, app, title, w as usize, h as usize, None));
}

/// `surface.resize`: a janela `id` de `owner` passa a ter `w`×`h` de conteúdo. No compositor de
/// ring 3 troca os buffers; no motor local só guarda o tamanho (o próximo quadro já vem do tamanho novo).
pub fn resize(owner: TaskId, id: u32, w: u32, h: u32) {
    without_interrupts(|| {
        let mut g = GUI.lock();
        let g = &mut *g;
        let Some(i) = find(g, owner, id) else { return };
        g.wins[i].w = w as usize;
        g.wins[i].h = h as usize;
        if g.remote {
            crate::compd::resize_window(owner as u32, cid(id), w, h);
        }
    });
}

/// A conferência de pixels custa um quadro forçado no `compd`: só os dois primeiros quadros de uma
/// janela e depois um a cada 16.
fn sample_now(commits: &mut u32) -> bool {
    *commits = commits.wrapping_add(1);
    *commits <= 2 || *commits % 16 == 0
}

/// Deixa no máximo 64 amostras, espaçadas.
fn thin(samples: &mut Vec<u32>) {
    let step = samples.len().div_ceil(64).max(1);
    let mut i = 0;
    samples.retain(|_| {
        i += 1;
        (i - 1) % step == 0
    });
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
fn geometry(g: &Gui) -> Vec<Geo> {
    if g.remote {
        return g
            .snap
            .wins
            .iter()
            .map(|w| Geo {
                owner: w.key as TaskId,
                id: w.window,
                title: w.title.clone(),
                mapped: w.mapped,
                minimized: w.minimized,
                focused: w.focused,
                frame: (w.frame[0], w.frame[1], w.frame[2], w.frame[3]),
                content: (w.content[0], w.content[1], w.content[2], w.content[3]),
            })
            .collect();
    }
    let Some(comp) = g.comp.as_ref() else { return Vec::new() };
    comp.engine
        .windows()
        .into_iter()
        .filter_map(|i| {
            Some(Geo {
                owner: owner_of(g, i.client)?,
                id: i.id,
                title: i.title,
                mapped: i.mapped,
                minimized: i.minimized,
                focused: i.focused,
                frame: (i.frame.x, i.frame.y, i.frame.w, i.frame.h),
                content: (i.content.x, i.content.y, i.content.w, i.content.h),
            })
        })
        .collect()
}

fn verify_at(g: &Gui, owner: TaskId, id: u32, lx: usize, ly: usize, want: Rgb) -> Option<bool> {
    let infos = geometry(g);
    let top = infos.iter().rev().find(|i| i.mapped && !i.minimized)?;
    let me = infos.iter().find(|i| i.id == cid(id) && i.owner == owner)?;
    if top.owner != me.owner || top.id != me.id {
        return None;
    }
    let (x, y) = (me.content.0 + lx as i32, me.content.1 + ly as i32);
    if x < 0 || y < 0 {
        return None;
    }
    // Os cantos de baixo são arredondados (raio 10) e a borda suaviza: fora dos cantos.
    let (cw, ch) = (me.content.2, me.content.3);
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
        if g.remote {
            g.term_writes += 1;
            g.term_ink += ink;
            g.sent_ops = g.sent_ops.wrapping_add(1);
            let seq = g.sent_ops;
            g.wins[idx].last_seq = seq;
            let mut samples = Vec::new();
            for row in (0..TERM_ROWS).filter(|r| dirty[*r]) {
                let y = row * CHAR_H + CHAR_H / 2;
                for x in (0..w).step_by(7) {
                    let i = (y * w + x) * 4;
                    let p = &g.wins[idx].pixels[i..i + 4];
                    samples.push(x as u32 | (y as u32) << 16);
                }
            }
            thin(&mut samples);
            if !sample_now(&mut g.wins[idx].commits) {
                samples.clear();
            }
            crate::compd::commit(owner as u32, cid(TERM_ID), &frame_px, samples);
            return;
        }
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
    if FIRST_FRAME_NS.load(AtomicOrdering::Relaxed) == 0 {
        FIRST_FRAME_NS.store(crate::time::monotonic_ns().max(1), AtomicOrdering::Relaxed);
    }
    without_interrupts(|| {
        let mut g = GUI.lock();
        let g = &mut *g;
        if g.desktop.as_ref().is_some_and(|d| d.owner == owner && d.id == id) {
            return; // o desktop é do sistema: o quadro do app não é desenhado
        }
        let Some(i) = find(g, owner, id) else { return };
        let (w, h) = (g.wins[i].w, g.wins[i].h);
        if g.remote {
            g.presents += 1;
            g.sent_ops = g.sent_ops.wrapping_add(1);
            let seq = g.sent_ops;
            g.wins[i].last_seq = seq;
            let (mx, my) = (w / 2, h / 2);
            let k = (my * w + mx) * 4;
            let sampled = sample_now(&mut g.wins[i].commits);
            let samples = if sampled && pixels.len() >= k + 3 { alloc::vec![mx as u32 | (my as u32) << 16] } else { Vec::new() };
            crate::compd::commit(owner as u32, cid(id), &to_argb(pixels), samples);
            return;
        }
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

/// A janela `id` de `owner` passa a usar `objs` como buffers que o app escreve direto. `false`
/// se o desktop não está no compositor de ring 3 ou a janela não existe.
pub fn swap_rebuffer(owner: TaskId, id: u32, objs: Vec<alloc::sync::Arc<crate::handle::Object>>) -> bool {
    without_interrupts(|| {
        let g = GUI.lock();
        g.remote
            && find(&g, owner, id).is_some()
            && !g.desktop.as_ref().is_some_and(|d| d.owner == owner && d.id == id)
            && crate::compd::rebuffer(owner as u32, cid(id), objs)
    })
}

/// O app terminou de escrever o buffer `buffer` da janela: entrega ao compositor, sem cópia.
pub fn swap_commit(owner: TaskId, id: u32, buffer: u32) -> Result<(), &'static str> {
    without_interrupts(|| {
        let mut g = GUI.lock();
        let g = &mut *g;
        let Some(i) = find(g, owner, id) else { return Err("janela inexistente") };
        if !g.remote {
            return Err("sem compositor de ring 3");
        }
        let (w, h) = (g.wins[i].w, g.wins[i].h);
        let sampled = sample_now(&mut g.wins[i].commits);
        let samples = if sampled { alloc::vec![(w / 2) as u32 | ((h / 2) as u32) << 16] } else { Vec::new() };
        if !crate::compd::commit_mapped(owner as u32, cid(id), buffer as u8, samples) {
            return Err("buffer inválido ou ainda com o compositor");
        }
        g.presents += 1;
        g.mapped_commits += 1;
        g.sent_ops = g.sent_ops.wrapping_add(1);
        let seq = g.sent_ops;
        g.wins[i].last_seq = seq;
        Ok(())
    })
}

/// Próximo buffer que o compositor terminou de ler (soma 1; 0 = nenhum ainda).
pub fn swap_poll(owner: TaskId, id: u32) -> u32 {
    without_interrupts(|| {
        let g = GUI.lock();
        if find(&g, owner, id).is_none() {
            return 0;
        }
        crate::compd::take_released(owner as u32, cid(id)).map_or(0, |b| b as u32 + 1)
    })
}

/// Quadros entregues por swapchain mapeado desde o início.
pub fn mapped_commits() -> u64 {
    without_interrupts(|| GUI.lock().mapped_commits)
}

fn drop_window(g: &mut Gui, owner: TaskId, id: u32) {
    if let Some(i) = find(g, owner, id) {
        g.wins.remove(i);
        if g.remote {
            g.sent_ops = g.sent_ops.wrapping_add(1);
            crate::compd::destroy_window(owner as u32, cid(id));
            return;
        }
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
        if g.remote {
            if let Some(pos) = g.rclients.iter().position(|o| *o == owner) {
                g.rclients.remove(pos);
                g.sent_ops = g.sent_ops.wrapping_add(1);
                crate::compd::disconnect(owner as u32);
            }
            return;
        }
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
    settle();
    without_interrupts(|| {
        let g = GUI.lock();
        if g.remote {
            let w = geometry(&g).into_iter().find(|i| i.focused)?;
            return Some((w.owner, w.id.saturating_sub(1)));
        }
        let (client, w) = g.comp.as_ref()?.engine.focused()?;
        Some((owner_of(&g, client)?, w.saturating_sub(1)))
    })
}

/// (escritas em terminais, pixels de texto desenhados)
pub fn term_stats() -> (u64, u64) {
    settle_wait();
    without_interrupts(|| {
        let g = GUI.lock();
        (g.term_writes, g.term_ink)
    })
}

/// (janelas criadas, presents, presents verificados, divergências)
pub fn stats() -> (u64, u64, u64, u64) {
    settle_wait();
    without_interrupts(|| {
        let g = GUI.lock();
        (g.created, g.presents, g.verified, g.mismatches)
    })
}

/// Posição da área de conteúdo de uma janela: (x, y, largura, altura).
pub fn window_rect(owner: TaskId, id: u32) -> Option<(usize, usize, usize, usize)> {
    settle();
    without_interrupts(|| {
        let g = GUI.lock();
        geometry(&g)
            .into_iter()
            .find(|i| i.id == cid(id) && i.owner == owner)
            .map(|i| (i.content.0.max(0) as usize, i.content.1.max(0) as usize, i.content.2 as usize, i.content.3 as usize))
    })
}

/// Moldura da janela (com barra de título): (x, y, largura, altura).
pub fn frame_rect(owner: TaskId, id: u32) -> Option<(i32, i32, i32, i32)> {
    settle();
    without_interrupts(|| {
        let g = GUI.lock();
        geometry(&g).into_iter().find(|i| i.id == cid(id) && i.owner == owner).map(|i| i.frame)
    })
}

/// Onde o ponteiro está em relação a uma janela.
pub fn hit_test(x: usize, y: usize) -> Option<(TaskId, u32, Hit)> {
    settle();
    without_interrupts(|| {
        let g = GUI.lock();
        let (px, py) = (x as i32, y as i32);
        geometry(&g).into_iter().rev().filter(|i| i.mapped && !i.minimized).find_map(|i| {
            let f = i.frame;
            if px < f.0 || py < f.1 || px >= f.0 + f.2 || py >= f.1 + f.3 {
                return None;
            }
            let surface = i.id - 1;
            let c = i.content;
            if px >= c.0 && py >= c.1 && px < c.0 + c.2 && py < c.1 + c.3 {
                return Some((i.owner, surface, Hit::Content(px - c.0, py - c.1)));
            }
            // Botão de fechar: o último da barra (34×28, a 6 px da direita).
            let close = px >= f.0 + f.2 - 6 - 34 && px < f.0 + f.2 - 6 && py < c.1;
            Some((i.owner, surface, if close { Hit::Close } else { Hit::Title }))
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

/// Rolagem da roda (pixels; positivo = para o fim) para a janela sob o cursor (motor local).
pub fn pointer_scroll(dx: i32, dy: i32) -> Deliveries {
    without_interrupts(|| {
        let mut g = GUI.lock();
        let g = &mut *g;
        if let Some(comp) = g.comp.as_mut() {
            comp.engine.pointer_scroll(now_ms(), dx, dy);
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
    let (ox, oy, remote) = without_interrupts(|| {
        let mut g = GUI.lock();
        activate(&mut g);
        (g.px, g.py, g.remote)
    });
    // No `compd` o ponteiro vai pela entrada bruta e o quadro sai de forma assíncrona.
    let mv = |x: usize, y: usize| {
        if remote {
            crate::input::inject_move(x, y);
            crate::sched::sleep_ticks(10);
        } else {
            let _ = pointer_move(x, y);
        }
    };
    mv(1, 1);
    let before = grab();
    mv(x, y);
    let drawn = grab() != before;
    mv(1, 1);
    let restored = grab() == before;
    mv(ox, oy);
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
        let geo = geometry(&g);
        let info = |m: &Meta, title: String, focused: bool| sora_host_common::wm::WindowInfo {
            id: m.wid,
            app: m.app.clone(),
            title,
            focused,
        };
        // Quem manda na existência das janelas é o kernel (`wins`); a ordem, o título e o foco
        // vêm do compositor. No `compd` a foto chega depois do `create`: as janelas que ele ainda
        // não mostrou entram na frente.
        let mut list: Vec<_> = geo
            .iter()
            .filter_map(|i| {
                let m = g.wins.iter().find(|w| w.owner == i.owner && cid(w.id) == i.id)?;
                Some(info(m, i.title.clone(), i.focused))
            })
            .collect();
        for m in &g.wins {
            if !geo.iter().any(|i| i.owner == m.owner && i.id == cid(m.id)) {
                list.push(info(m, m.title.clone(), false));
            }
        }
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
