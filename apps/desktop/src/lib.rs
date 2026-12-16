//! `desktop` — o desktop shell do SORAOS, um app WASM comum feito com `sora-ui`.
//!
//! - Área de trabalho (`wm.desktop`): papel de parede com ondas.
//! - Barra de tarefas flutuante embaixo: botão do **lançador**, um botão por janela aberta (clique =
//!   traz para a frente; a da frente fica destacada), bandeja com teclado, relógio (UTC) e desligar.
//! - Lançador: busca por digitação, grade de aplicativos (só os instalados), setas, Enter, 1–9 (com
//!   a busca vazia) e Esc; abre com o botão ou pela barra de espaço quando não há janelas.
//! - Apps abertos com `proc.spawn` (sem esperar); o desktop colhe os que terminam (`proc.wait`
//!   com prazo 0).

use sora_sdk::App;
use sora_sdk::gfx::Surface;
use sora_sdk::input::{self, EventKind};
use sora_sdk::{proc, time, wm};
use sora_ui::kit::shell::{self, AppEntry, Hit, Task, Tray};
use sora_ui::kit::{Canvas, Color, Fonts, Icon, Rect, Theme};

struct Desktop;

/// (rótulo, app, ícone, cor). Só os instalados aparecem; a ordem vale para as teclas 1–9.
const LAUNCH: &[(&str, &str, Icon, u32)] = &[
    ("Terminal", "terminal", Icon::Terminal, 0xf0a44c),
    ("Editor", "editor", Icon::Pencil, 0x8fd86c),
    ("Paint", "paint", Icon::Image, 0xa58cf0),
    ("Gradiente", "degrade", Icon::Sun, 0xf06c8c),
    ("Cubo 3D", "cube", Icon::Grid, 0x6c9cf0),
    ("Discos", "disks", Icon::Storage, 0x3fd0b8),
    ("Arquivos", "files", Icon::Folder, 0xf0c84c),
    ("Notas", "notes", Icon::Pencil, 0xe8d86c),
    ("Calculadora", "calc", Icon::Calculator, 0x6cc8f0),
    ("Fotos", "photos", Icon::Image, 0xf08cc0),
    ("Monitor", "monitor", Icon::Grid, 0x6cf0a8),
    ("Relógio", "clock", Icon::Sun, 0xf0986c),
    ("Configurações", "settings", Icon::Gear, 0x9aa8b8),
    ("Instalador", "installer", Icon::Storage, 0x4cc8f0),
];

// Teclas (códigos HID).
const K_A: u32 = 0x04;
const K_Z: u32 = 0x1D;
const K_1: u32 = 0x1E;
const K_9: u32 = 0x26;
const K_ENTER: u32 = 0x28;
const K_ESC: u32 = 0x29;
const K_BACKSPACE: u32 = 0x2A;
const K_SPACE: u32 = 0x2C;
const K_RIGHT: u32 = 0x4F;
const K_LEFT: u32 = 0x50;
const K_DOWN: u32 = 0x51;
const K_UP: u32 = 0x52;

const COLS: usize = 5;

struct Entry {
    label: &'static str,
    app: &'static str,
    icon: Icon,
    tint: u32,
}

struct State {
    w: u32,
    h: u32,
    px: Vec<u8>,
    wallpaper: Vec<u8>,
    surface: Surface,
    fonts: Fonts,
    theme: Theme,
    items: Vec<Entry>,
    /// Lançador aberto, texto da busca e item destacado (índice na lista filtrada).
    menu: bool,
    query: String,
    sel: usize,
    windows: Vec<wm::Window>,
    children: Vec<u32>,
    time: String,
    date: String,
    status: String,
    hits: Vec<(Rect, Hit)>,
}

fn app_icon(app: &str) -> Icon {
    LAUNCH.iter().find(|l| l.1 == app).map_or(Icon::Grid, |l| l.2)
}

/// "Thu 3 Dec" a partir dos segundos desde 1970 (UTC).
fn date_label(secs: u64) -> String {
    let days = (secs / 86400) as i64;
    const WEEK: [&str; 7] = ["Thu", "Fri", "Sat", "Sun", "Mon", "Tue", "Wed"];
    const MONTH: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
    // Dias desde 1970-01-01 → data civil (algoritmo de Howard Hinnant).
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let _ = era;
    format!("{} {} {}", WEEK[days.rem_euclid(7) as usize], d, MONTH[(m - 1) as usize])
}

impl State {
    fn filtered(&self) -> Vec<&Entry> {
        let q = self.query.to_lowercase();
        self.items.iter().filter(|e| q.is_empty() || e.label.to_lowercase().contains(&q)).collect()
    }

    fn draw(&mut self) {
        self.px.copy_from_slice(&self.wallpaper);
        let (w, h) = (self.w, self.h);
        let theme = self.theme;
        let tasks: Vec<Task> = self
            .windows
            .iter()
            .map(|win| Task { title: win.title.clone(), icon: app_icon(&win.app), active: win.focused })
            .collect();
        let tray = Tray { cpu: -1.0, mem: -1.0, layout: "US".into(), time: self.time.clone(), date: self.date.clone() };
        let list: Vec<AppEntry> = self
            .filtered()
            .iter()
            .map(|e| AppEntry { name: e.label.into(), icon: e.icon, tint: Color::hex(e.tint) })
            .collect();
        let sel = self.sel.min(list.len().saturating_sub(1));
        let mut cv = Canvas::new(&mut self.px, w, h);
        let mut hits = Vec::new();
        if self.menu {
            let r = shell::launcher_rect(w as i32, h as i32);
            hits = shell::draw_launcher(&mut cv, &mut self.fonts, &theme, r, &self.query, &list, sel, ("SORAOS", "Stellar Orbital"));
            if !self.status.is_empty() {
                let st = self.status.clone();
                self.fonts.draw(&mut cv, sora_ui::kit::Weight::Regular, 12.0, r.x + 27, r.y + 120 + 2 * 104 + 8, &st, theme.danger);
            }
        }
        // A barra por último: o lançador sobe por cima do papel de parede, a barra por cima de tudo.
        let mut bar = shell::draw_taskbar(&mut cv, &mut self.fonts, &theme, &tasks, &tray, self.menu);
        bar.extend(hits);
        // O lançador pode ter coberto o botão: a barra vale primeiro.
        self.hits = bar;
        let _ = self.surface.present(&self.px, &[]);
    }

    fn hit(&self, x: i32, y: i32) -> Option<Hit> {
        // Mais para o fim da lista = desenhado por último; o lançador vem depois da barra na lista.
        self.hits.iter().rev().find(|(r, _)| r.contains(x, y)).map(|(_, h)| *h)
    }

    fn launch(&mut self, i: usize) {
        let Some((label, app)) = self.filtered().get(i).map(|e| (e.label, e.app)) else {
            return;
        };
        self.menu = false;
        self.query.clear();
        self.sel = 0;
        self.status = match proc::spawn(app, &[], &[]) {
            Ok(pid) => {
                self.children.push(pid);
                String::new()
            }
            Err(e) => format!("{label}: {e}"),
        };
    }

    fn open_menu(&mut self) {
        self.menu = true;
        self.query.clear();
        self.sel = 0;
    }

    /// Atualiza janelas, relógio e filhos; `true` se algo mudou na tela.
    fn refresh(&mut self) -> bool {
        let wins = wm::windows();
        let key = |v: &[wm::Window]| -> Vec<(u32, bool, String)> {
            v.iter().map(|w| (w.id, w.focused, w.title.clone())).collect()
        };
        let changed = key(&wins) != key(&self.windows);
        self.windows = wins;
        let (secs, _) = time::wall();
        let t = format!("{:02}:{:02}", secs / 3600 % 24, secs / 60 % 60);
        let d = date_label(secs);
        let tick = t != self.time || d != self.date;
        self.time = t;
        self.date = d;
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

    /// Trata uma tecla; `true` se a tela precisa ser redesenhada.
    fn key(&mut self, code: u32) -> bool {
        let n = self.filtered().len();
        match code {
            K_ESC => {
                let was = self.menu;
                self.menu = false;
                self.query.clear();
                was
            }
            K_SPACE if !self.menu => {
                self.open_menu();
                true
            }
            K_ENTER if self.menu => {
                self.launch(self.sel);
                true
            }
            K_ENTER => {
                self.open_menu();
                true
            }
            K_BACKSPACE if self.menu => {
                self.query.pop();
                self.sel = 0;
                true
            }
            K_RIGHT if self.menu && n > 0 => {
                self.sel = (self.sel + 1) % n;
                true
            }
            K_LEFT if self.menu && n > 0 => {
                self.sel = (self.sel + n - 1) % n;
                true
            }
            K_DOWN if self.menu && n > 0 => {
                self.sel = if self.sel + COLS < n { self.sel + COLS } else { (self.sel + 1) % n };
                true
            }
            K_UP if self.menu && n > 0 => {
                self.sel = if self.sel >= COLS { self.sel - COLS } else { (self.sel + n - 1) % n };
                true
            }
            // Com a busca vazia, 1–9 abrem o item pelo número; com texto, digitar busca.
            k @ K_1..=K_9 if self.query.is_empty() => {
                self.launch((k - K_1) as usize);
                true
            }
            k @ K_A..=K_Z => {
                if !self.menu {
                    self.open_menu();
                }
                self.query.push((b'a' + (k - K_A) as u8) as char);
                self.sel = 0;
                true
            }
            K_SPACE if !self.query.is_empty() => {
                self.query.push(' ');
                true
            }
            _ => false,
        }
    }
}

impl App for Desktop {
    fn run() -> Result<(), String> {
        let surface = wm::desktop()?;
        let (w, h) = (surface.width(), surface.height());
        let installed = proc::list();
        let items: Vec<Entry> = LAUNCH
            .iter()
            .filter(|(_, app, _, _)| installed.iter().any(|a| a == app))
            .map(|&(label, app, icon, tint)| Entry { label, app, icon, tint })
            .collect();
        let theme = Theme::dark();
        let mut st = State {
            w,
            h,
            px: vec![0; (w * h * 4) as usize],
            wallpaper: shell::wallpaper(w, h, &theme),
            surface,
            fonts: Fonts::new(),
            theme,
            items,
            // Começa com o lançador aberto: dá para usar só com o teclado.
            menu: true,
            query: String::new(),
            sel: 0,
            windows: Vec::new(),
            children: Vec::new(),
            time: String::new(),
            date: String::new(),
            status: String::new(),
            hits: Vec::new(),
        };
        st.refresh();
        st.draw();
        loop {
            let mut dirty = false;
            if let Some(ev) = input::wait(500) {
                match ev.kind {
                    EventKind::PointerDown if ev.code == 1 => {
                        dirty = true;
                        match st.hit(ev.x, ev.y) {
                            Some(Hit::Launcher) => {
                                if st.menu {
                                    st.menu = false;
                                } else {
                                    st.open_menu();
                                }
                            }
                            Some(Hit::App(i)) => st.launch(i),
                            Some(Hit::Task(i)) => {
                                st.menu = false;
                                if let Some(win) = st.windows.get(i) {
                                    let _ = wm::focus(win.id);
                                }
                            }
                            Some(Hit::Search) => {}
                            Some(Hit::Power) | None => st.menu = false,
                        }
                    }
                    EventKind::KeyDown => dirty = st.key(ev.code),
                    _ => {}
                }
            }
            if st.refresh() || dirty {
                st.draw();
            }
        }
    }
}

sora_sdk::export_app!(Desktop);
