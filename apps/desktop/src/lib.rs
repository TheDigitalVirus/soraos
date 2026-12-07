//! `desktop` — o desktop shell do SORAOS (A4b-2), um app WASM comum.
//!
//! - Área de trabalho (`wm.desktop`): fundo, título e dicas.
//! - Barra de tarefas embaixo: botão **Apps** (abre o lançador), um botão
//!   por janela aberta (clique = traz para a frente; a da frente fica
//!   destacada) e o relógio (UTC).
//! - Lançador: Terminal, Editor, Paint, Gradiente (só os instalados). Abre
//!   com clique, e pelo teclado quando não há janelas: setas, Enter, 1–9, Esc.
//! - Apps abertos com `proc.spawn` (sem esperar); o desktop colhe os que
//!   terminam (`proc.wait` com prazo 0).
//!
//! Desenho: uma linha pronta é copiada para as outras (cópia de memória em
//! bloco, rápida mesmo no interpretador do Core).

use noto_sans_mono_bitmap::{FontWeight, RasterHeight, get_raster, get_raster_width};
use sora_sdk::App;
use sora_sdk::gfx::Surface;
use sora_sdk::input::{self, EventKind};
use sora_sdk::{proc, time, wm};

struct Desktop;

/// BGRA8.
type Color = [u8; 4];
const BG: Color = [0x4a, 0x3a, 0x2a, 255];
const BG_TEXT: Color = [0xd8, 0xd0, 0xc8, 255];
const BG_DIM: Color = [0x9a, 0x8a, 0x7a, 255];
const BAR: Color = [0x24, 0x1e, 0x18, 255];
const BTN: Color = [0x48, 0x40, 0x38, 255];
const BTN_FOCUS: Color = [0xb0, 0x78, 0x30, 255];
const TEXT: Color = [0xf0, 0xf0, 0xf0, 255];
const MENU: Color = [0x38, 0x30, 0x28, 255];
const MENU_SEL: Color = [0xb0, 0x78, 0x30, 255];

const BAR_H: u32 = 32;
const BTN_PAD: u32 = 4;
const APPS_W: u32 = 72;
const WIN_W: u32 = 168;
const ITEM_H: u32 = 28;
const MENU_W: u32 = 220;

/// (rótulo, app). Só os instalados aparecem.
const LAUNCH: &[(&str, &str)] = &[
    ("Terminal", "shell"),
    ("Editor", "edit"),
    ("Paint", "paint"),
    ("Gradiente", "gradient"),
    ("Cubo 3D", "cube"),
];

// Teclas (códigos HID).
const K_ENTER: u32 = 0x28;
const K_ESC: u32 = 0x29;
const K_SPACE: u32 = 0x2C;
const K_DOWN: u32 = 0x51;
const K_UP: u32 = 0x52;
const K_1: u32 = 0x1E;
const K_9: u32 = 0x26;

const FONT: RasterHeight = RasterHeight::Size16;
const WEIGHT: FontWeight = FontWeight::Regular;

struct Screen {
    w: u32,
    h: u32,
    px: Vec<u8>,
}

impl Screen {
    fn fill(&mut self, x: u32, y: u32, w: u32, h: u32, c: Color) {
        let (x1, y1) = ((x + w).min(self.w), (y + h).min(self.h));
        if x >= x1 || y >= y1 {
            return;
        }
        let stride = self.w as usize * 4;
        let (a, b) = (x as usize * 4, x1 as usize * 4);
        // Primeira linha pixel a pixel; as outras, copiando a primeira.
        let first = y as usize * stride;
        for p in self.px[first + a..first + b].chunks_exact_mut(4) {
            p.copy_from_slice(&c);
        }
        for row in y + 1..y1 {
            let at = row as usize * stride;
            self.px.copy_within(first + a..first + b, at + a);
        }
    }

    fn text(&mut self, x: u32, y: u32, s: &str, fg: Color, bg: Color, max_w: u32) -> u32 {
        let cw = get_raster_width(WEIGHT, FONT) as u32;
        let mut cx = x;
        for ch in s.chars() {
            if cx + cw > x + max_w || cx + cw > self.w {
                break;
            }
            let r = get_raster(ch, WEIGHT, FONT).or_else(|| get_raster('?', WEIGHT, FONT));
            if let Some(r) = r {
                for (dy, row) in r.raster().iter().enumerate() {
                    let yy = y as usize + dy;
                    if yy >= self.h as usize {
                        break;
                    }
                    for (dx, &a) in row.iter().enumerate() {
                        let i = (yy * self.w as usize + cx as usize + dx) * 4;
                        let blend = |f: u8, b: u8| {
                            (b as i32 + (f as i32 - b as i32) * a as i32 / 255) as u8
                        };
                        self.px[i..i + 4].copy_from_slice(&[
                            blend(fg[0], bg[0]),
                            blend(fg[1], bg[1]),
                            blend(fg[2], bg[2]),
                            255,
                        ]);
                    }
                }
            }
            cx += cw;
        }
        cx - x
    }
}

fn char_w() -> u32 {
    get_raster_width(WEIGHT, FONT) as u32
}

/// O que há embaixo de um clique.
enum Spot {
    Apps,
    Window(u32),
    Item(usize),
    Nothing,
}

struct State {
    screen: Screen,
    surface: Surface,
    items: Vec<(&'static str, &'static str)>,
    menu: bool,
    sel: usize,
    windows: Vec<wm::Window>,
    children: Vec<u32>,
    clock: String,
    status: String,
}

impl State {
    fn bar_y(&self) -> u32 {
        self.screen.h.saturating_sub(BAR_H)
    }

    fn menu_y(&self) -> u32 {
        self.bar_y()
            .saturating_sub(self.items.len() as u32 * ITEM_H + 8)
    }

    fn draw(&mut self) {
        let w = self.screen.w;
        let bar_y = self.bar_y();
        let my = self.menu_y();
        let s = &mut self.screen;
        s.fill(0, 0, w, bar_y, BG);
        let cw = char_w();
        s.text(48, 48, "SORAOS", BG_TEXT, BG, w);
        s.text(
            48,
            72,
            "Stellar Orbital Rust Atomic Operating System",
            BG_DIM,
            BG,
            w,
        );
        let hints = [
            "Apps (canto inferior esquerdo) abre o lançador.",
            "Sem janelas abertas: setas + Enter, ou 1-9, no teclado.",
            "Clique num botão da barra para trazer a janela para a frente.",
        ];
        for (i, t) in hints.iter().enumerate() {
            s.text(48, 112 + i as u32 * 20, t, BG_DIM, BG, w);
        }
        if !self.status.is_empty() {
            let st = self.status.clone();
            s.text(48, 184, &st, BG_TEXT, BG, w);
        }
        // Barra de tarefas.
        s.fill(0, bar_y, w, BAR_H, BAR);
        let ty = bar_y + (BAR_H - 16) / 2;
        let apps_bg = if self.menu { BTN_FOCUS } else { BTN };
        s.fill(
            BTN_PAD,
            bar_y + BTN_PAD,
            APPS_W,
            BAR_H - 2 * BTN_PAD,
            apps_bg,
        );
        s.text(
            BTN_PAD + (APPS_W - 4 * cw) / 2,
            ty,
            "Apps",
            TEXT,
            apps_bg,
            APPS_W,
        );
        let clock_w = self.clock.chars().count() as u32 * cw + 16;
        let mut x = APPS_W + 2 * BTN_PAD;
        for win in &self.windows {
            if x + WIN_W > w.saturating_sub(clock_w) {
                break;
            }
            let bg = if win.focused { BTN_FOCUS } else { BTN };
            s.fill(x, bar_y + BTN_PAD, WIN_W, BAR_H - 2 * BTN_PAD, bg);
            s.text(x + 8, ty, &win.title, TEXT, bg, WIN_W - 16);
            x += WIN_W + BTN_PAD;
        }
        let clock = self.clock.clone();
        s.text(
            w.saturating_sub(clock_w) + 8,
            ty,
            &clock,
            TEXT,
            BAR,
            clock_w,
        );
        // Lançador.
        if self.menu {
            let mh = self.items.len() as u32 * ITEM_H + 8;
            s.fill(BTN_PAD, my, MENU_W, mh, MENU);
            for (i, (label, _)) in self.items.iter().enumerate() {
                let iy = my + 4 + i as u32 * ITEM_H;
                let bg = if i == self.sel { MENU_SEL } else { MENU };
                s.fill(BTN_PAD + 4, iy, MENU_W - 8, ITEM_H, bg);
                let line = format!("{}  {label}", i + 1);
                s.text(
                    BTN_PAD + 12,
                    iy + (ITEM_H - 16) / 2,
                    &line,
                    TEXT,
                    bg,
                    MENU_W - 24,
                );
            }
        }
        let _ = self.surface.present(&self.screen.px, &[]);
    }

    fn spot(&self, x: i32, y: i32) -> Spot {
        let (x, y) = (x.max(0) as u32, y.max(0) as u32);
        if self.menu {
            let my = self.menu_y();
            if (BTN_PAD..BTN_PAD + MENU_W).contains(&x) && y >= my + 4 {
                let i = ((y - my - 4) / ITEM_H) as usize;
                if i < self.items.len() {
                    return Spot::Item(i);
                }
            }
        }
        if y < self.bar_y() {
            return Spot::Nothing;
        }
        if (BTN_PAD..BTN_PAD + APPS_W).contains(&x) {
            return Spot::Apps;
        }
        let mut bx = APPS_W + 2 * BTN_PAD;
        for win in &self.windows {
            if (bx..bx + WIN_W).contains(&x) {
                return Spot::Window(win.id);
            }
            bx += WIN_W + BTN_PAD;
        }
        Spot::Nothing
    }

    fn launch(&mut self, i: usize) {
        let Some(&(label, app)) = self.items.get(i) else {
            return;
        };
        self.menu = false;
        self.status = match proc::spawn(app, &[], &[]) {
            Ok(pid) => {
                self.children.push(pid);
                String::new()
            }
            Err(e) => format!("{label}: {e}"),
        };
    }

    /// Atualiza janelas, relógio e filhos; `true` se algo mudou na tela.
    fn refresh(&mut self) -> bool {
        let wins = wm::windows();
        let key = |v: &[wm::Window]| -> Vec<(u32, bool, String)> {
            v.iter()
                .map(|w| (w.id, w.focused, w.title.clone()))
                .collect()
        };
        let changed = key(&wins) != key(&self.windows);
        self.windows = wins;
        let (secs, _) = time::wall();
        let clock = format!("{:02}:{:02} UTC", secs / 3600 % 24, secs / 60 % 60);
        let tick = clock != self.clock;
        self.clock = clock;
        let mut ended = false;
        self.children.retain(|&pid| match proc::wait(pid, 0) {
            None => true,
            Some(_) => {
                ended = true;
                false
            }
        });
        changed || tick || ended
    }
}

impl App for Desktop {
    fn run() -> Result<(), String> {
        let surface = wm::desktop()?;
        let (w, h) = (surface.width(), surface.height());
        let installed = proc::list();
        let items: Vec<_> = LAUNCH
            .iter()
            .copied()
            .filter(|(_, app)| installed.iter().any(|a| a == app))
            .collect();
        let mut st = State {
            screen: Screen {
                w,
                h,
                px: vec![0; (w * h * 4) as usize],
            },
            surface,
            items,
            // Começa com o lançador aberto: dá para usar só com o teclado.
            menu: true,
            sel: 0,
            windows: Vec::new(),
            children: Vec::new(),
            clock: String::new(),
            status: String::new(),
        };
        st.refresh();
        st.draw();
        loop {
            let mut dirty = false;
            if let Some(ev) = input::wait(500) {
                dirty = true;
                match ev.kind {
                    EventKind::PointerDown if ev.code == 1 => match st.spot(ev.x, ev.y) {
                        Spot::Apps => st.menu = !st.menu,
                        Spot::Item(i) => st.launch(i),
                        Spot::Window(id) => {
                            st.menu = false;
                            let _ = wm::focus(id);
                        }
                        Spot::Nothing => st.menu = false,
                    },
                    EventKind::KeyDown => match ev.code {
                        K_ESC => st.menu = false,
                        K_SPACE if !st.menu => st.menu = true,
                        K_DOWN if st.menu => st.sel = (st.sel + 1) % st.items.len().max(1),
                        K_UP if st.menu => {
                            st.sel = (st.sel + st.items.len().max(1) - 1) % st.items.len().max(1)
                        }
                        K_ENTER if st.menu => st.launch(st.sel),
                        K_ENTER => st.menu = true,
                        k @ K_1..=K_9 => st.launch((k - K_1) as usize),
                        _ => dirty = false,
                    },
                    _ => dirty = false,
                }
            }
            if st.refresh() || dirty {
                st.draw();
            }
        }
    }
}

sora_sdk::export_app!(Desktop);
