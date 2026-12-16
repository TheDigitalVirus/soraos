//! Monitor do sistema, com duas abas: **Visão geral** (CPU, memória e rede ao longo do tempo,
//! processador, tempo ligado, processos, threads e trocas de contexto) e **Processos** (tabela
//! ordenável com filtro e detalhes). Os números vêm de `sora:app/sysinfo` (ADR-026); as janelas e
//! os apps instalados, de `wm`/`proc`. Encerrar processo ainda não tem ABI: o botão fica inativo.

use sora_ui::kit::{Align, Canvas, Color, Fonts, Rect, Theme, Weight};

use crate::host::{Host, ProcInfo, Stats, WinInfo};
use crate::input::{Input, hid};
use crate::widgets::{ButtonStyle, TextField, button, clamp_scroll, scroll_to_row, scrollbar};
use crate::{Flow, Window};

const W: i32 = 760;
const H: i32 = 520;
const TAB_H: i32 = 40;
const FOOT_H: i32 = 34;
const ROW_H: i32 = 26;
const HISTORY: usize = 120;
const INTERVALS: [u32; 3] = [500, 1000, 2000];

/// `h:mm:ss` ou `m:ss`.
pub fn fmt_uptime(secs: u64) -> String {
    if secs >= 3600 {
        format!("{}:{:02}:{:02}", secs / 3600, secs / 60 % 60, secs % 60)
    } else {
        format!("{}:{:02}", secs / 60, secs % 60)
    }
}

/// `18,0 MiB`.
pub fn fmt_mib(b: u64) -> String {
    format!("{:.1} MiB", b as f64 / (1024.0 * 1024.0)).replace('.', ",")
}

fn fmt_rate(bps: u64) -> String {
    if bps < 1024 {
        format!("{bps} B/s")
    } else if bps < 1024 * 1024 {
        format!("{:.1} KB/s", bps as f64 / 1024.0).replace('.', ",")
    } else {
        format!("{:.1} MB/s", bps as f64 / 1048576.0).replace('.', ",")
    }
}

fn fmt_pct(permille: u32) -> String {
    format!("{:.1} %", permille as f64 / 10.0).replace('.', ",")
}

fn state_name(s: u8) -> &'static str {
    if s == sora_host_common::sysinfo::STATE_RUNNING { "Executando" } else { "Dormindo" }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Tab {
    Overview,
    Processes,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Col {
    Name,
    Pid,
    State,
    Cpu,
    Memory,
    Threads,
}

#[derive(Clone, Copy, Default)]
struct Sample {
    cpu: u32,
    mem_used: u64,
    rx: u64,
    tx: u64,
}

pub struct Monitor {
    tab: Tab,
    interval: usize,
    last_sample: u64,
    start_ms: Option<u64>,
    stats: Stats,
    prev_net: Option<(u64, u64, u64)>,
    history: Vec<Sample>,
    procs: Vec<ProcInfo>,
    windows: Vec<WinInfo>,
    apps: Vec<String>,
    filter: TextField,
    filter_focus: bool,
    sort: Col,
    asc: bool,
    sel_pid: Option<u32>,
    scroll: i32,
    hot: Option<usize>,
    mouse: (i32, i32),
    sampled_ms: u64,
}

impl Default for Monitor {
    fn default() -> Self {
        Self::new()
    }
}

impl Monitor {
    pub fn new() -> Self {
        Self {
            tab: Tab::Overview,
            interval: 1,
            last_sample: 0,
            start_ms: None,
            stats: Stats::default(),
            prev_net: None,
            history: Vec::new(),
            procs: Vec::new(),
            windows: Vec::new(),
            apps: Vec::new(),
            filter: TextField::default(),
            filter_focus: false,
            sort: Col::Cpu,
            asc: false,
            sel_pid: None,
            scroll: 0,
            hot: None,
            mouse: (-1, -1),
            sampled_ms: 0,
        }
    }

    pub fn window_count(&self) -> usize {
        self.windows.len()
    }

    pub fn samples(&self) -> usize {
        self.history.len()
    }

    fn refresh(&mut self, host: &dyn Host) {
        let t0 = host.monotonic_ms();
        self.windows = host.windows();
        self.windows.reverse();
        self.apps = host.apps();
        self.stats = host.sys_stats();
        self.procs = host.sys_procs();
        let (rx, tx) = (self.stats.net_rx, self.stats.net_tx);
        let (rrate, trate) = match self.prev_net {
            Some((prx, ptx, pt)) => {
                let dt = t0.saturating_sub(pt).max(1);
                (rx.saturating_sub(prx) * 1000 / dt, tx.saturating_sub(ptx) * 1000 / dt)
            }
            None => (0, 0),
        };
        self.prev_net = Some((rx, tx, t0));
        self.history.push(Sample {
            cpu: self.stats.cpu_permille,
            mem_used: self.stats.mem_total.saturating_sub(self.stats.mem_free),
            rx: rrate,
            tx: trate,
        });
        if self.history.len() > HISTORY {
            self.history.remove(0);
        }
        self.sampled_ms = host.monotonic_ms().saturating_sub(t0);
    }

    /// Processos visíveis (filtro e ordem).
    fn visible(&self) -> Vec<&ProcInfo> {
        let needle = self.filter.text.trim().to_lowercase();
        let mut v: Vec<&ProcInfo> = self
            .procs
            .iter()
            .filter(|p| needle.is_empty() || p.name.to_lowercase().contains(&needle) || p.pid.to_string().contains(&needle))
            .collect();
        let (key, asc) = (self.sort, self.asc);
        v.sort_by(|a, b| {
            let o = match key {
                Col::Name => a.name.to_lowercase().cmp(&b.name.to_lowercase()),
                Col::Pid => a.pid.cmp(&b.pid),
                Col::State => a.state.cmp(&b.state),
                Col::Cpu => a.cpu_permille.cmp(&b.cpu_permille),
                Col::Memory => a.memory.cmp(&b.memory),
                Col::Threads => a.threads.cmp(&b.threads),
            };
            (if asc { o } else { o.reverse() }).then(a.pid.cmp(&b.pid))
        });
        v
    }

    // --- geometria ---------------------------------------------------------------------------

    fn tab_rect(i: i32) -> Rect {
        Rect::new(16 + i * 128, 6, 120, 28)
    }
    fn list_rect() -> Rect {
        Rect::new(16, TAB_H + 58 + 26, W - 32, H - TAB_H - 58 - 26 - FOOT_H - 84)
    }
    fn head_y() -> i32 {
        TAB_H + 58
    }
    fn col_x(c: Col) -> i32 {
        match c {
            Col::Name => 28,
            Col::Pid => 330,
            Col::State => 400,
            Col::Cpu => 510,
            Col::Memory => 590,
            Col::Threads => 690,
        }
    }
    fn col_at(x: i32, y: i32) -> Option<Col> {
        if y < Self::head_y() || y >= Self::head_y() + 26 {
            return None;
        }
        [Col::Threads, Col::Memory, Col::Cpu, Col::State, Col::Pid, Col::Name].into_iter().find(|&c| x >= Self::col_x(c) - 8)
    }
    fn filter_rect() -> Rect {
        Rect::new(16, TAB_H + 12, 320, 32)
    }
    fn end_btn() -> Rect {
        Rect::new(W - 16 - 150, TAB_H + 12, 150, 32)
    }
    fn interval_rect(i: usize) -> Rect {
        Rect::new(W - 16 - 3 * 58 + i as i32 * 58, H - FOOT_H + 5, 54, 24)
    }
    fn row_at(&self, x: i32, y: i32) -> Option<usize> {
        let l = Self::list_rect();
        if !l.contains(x, y) {
            return None;
        }
        let i = ((y - l.y + self.scroll) / ROW_H) as usize;
        (i < self.visible().len()).then_some(i)
    }

    fn set_interval(&mut self, i: usize) {
        self.interval = i.min(2);
    }

    fn card(cv: &mut Canvas, fonts: &mut Fonts, t: &Theme, r: Rect, title: &str, value: &str) {
        cv.fill_rrect(r, 10, t.surface2);
        fonts.draw_in(cv, Rect::new(r.x + 12, r.y + 6, r.w - 24, 18), Align::Left, Weight::Regular, 12.0, title, t.dim);
        fonts.draw_in(cv, Rect::new(r.x + 12, r.y + 22, r.w - 24, 28), Align::Left, Weight::SemiBold, 18.0, value, t.text);
    }

    /// Gráfico de área com os valores em `[0, max]`.
    fn chart(cv: &mut Canvas, t: &Theme, r: Rect, values: &[f64], max: f64, color: Color) {
        cv.fill_rrect(r, 8, t.surface);
        for q in 1..4 {
            cv.fill_rect(Rect::new(r.x, r.y + r.h * q / 4, r.w, 1), t.border);
        }
        if values.is_empty() || max <= 0.0 {
            return;
        }
        let step = r.w as f32 / (HISTORY as f32 - 1.0);
        let off = HISTORY - values.len();
        let pt = |i: usize, v: f64| (r.x as f32 + (off + i) as f32 * step, r.bottom() as f32 - 1.0 - (v / max).clamp(0.0, 1.0) as f32 * (r.h - 3) as f32);
        for i in 0..values.len() {
            let (x, y) = pt(i, values[i]);
            let x1 = if i + 1 < values.len() { pt(i + 1, values[i + 1]).0 } else { x + step };
            let w = ((x1 - x).ceil() as i32).max(1);
            let h = r.bottom() - y as i32;
            if h > 0 {
                cv.fill_rect(Rect::new(x as i32, y as i32, w, h), Color::rgba(color.r, color.g, color.b, 46));
            }
        }
        for i in 1..values.len() {
            let (a, b) = (pt(i - 1, values[i - 1]), pt(i, values[i]));
            cv.line(a.0, a.1, b.0, b.1, 1.8, color);
        }
    }
}

impl Window for Monitor {
    fn title(&self) -> String {
        "Monitor do sistema".into()
    }

    fn size(&self) -> (u32, u32) {
        (W as u32, H as u32)
    }

    fn tick_ms(&self) -> Option<u32> {
        Some(INTERVALS[self.interval].min(500))
    }

    fn start(&mut self, host: &mut dyn Host) {
        self.start_ms = Some(host.monotonic_ms());
        self.last_sample = host.monotonic_ms();
        self.refresh(host);
        host.log(&format!("monitor: {} janela(s), {} app(s)", self.windows.len(), self.apps.len()));
        host.log(&format!("monitor: {} processo(s), {} CPU(s)", self.procs.len(), self.stats.cpus));
    }

    fn tick(&mut self, host: &mut dyn Host) -> Flow {
        let now = host.monotonic_ms();
        if now.saturating_sub(self.last_sample) >= u64::from(INTERVALS[self.interval]) || self.history.is_empty() {
            self.last_sample = now;
            self.refresh(host);
            return Flow::Redraw;
        }
        Flow::Idle
    }

    fn event(&mut self, ev: Input, host: &mut dyn Host) -> Flow {
        match ev {
            Input::Close => Flow::Quit,
            Input::PointerMove { x, y } => {
                self.mouse = (x, y);
                self.hot = if self.tab == Tab::Processes { self.row_at(x, y) } else { None };
                Flow::Redraw
            }
            Input::PointerDown { x, y, button: 1 } => {
                self.filter_focus = false;
                for (i, tab) in [Tab::Overview, Tab::Processes].into_iter().enumerate() {
                    if Self::tab_rect(i as i32).contains(x, y) {
                        self.tab = tab;
                        return Flow::Redraw;
                    }
                }
                for i in 0..3 {
                    if Self::interval_rect(i).contains(x, y) {
                        self.set_interval(i);
                        return Flow::Redraw;
                    }
                }
                if self.tab == Tab::Processes {
                    if Self::filter_rect().contains(x, y) {
                        self.filter_focus = true;
                    } else if let Some(c) = Self::col_at(x, y) {
                        if self.sort == c {
                            self.asc = !self.asc;
                        } else {
                            self.sort = c;
                            self.asc = matches!(c, Col::Name | Col::Pid);
                        }
                    } else if let Some(i) = self.row_at(x, y) {
                        self.sel_pid = self.visible().get(i).map(|p| p.pid);
                    }
                }
                Flow::Redraw
            }
            Input::Key { code, ctrl, .. } => {
                if self.tab == Tab::Processes && self.filter_focus {
                    match code {
                        hid::ESC => {
                            self.filter = TextField::default();
                            self.filter_focus = false;
                        }
                        hid::ENTER | hid::KEYPAD_ENTER => self.filter_focus = false,
                        _ => {
                            self.filter.key(&ev);
                        }
                    }
                    return Flow::Redraw;
                }
                match code {
                    hid::ESC => return Flow::Quit,
                    hid::F5 => self.refresh(host),
                    hid::TAB => self.tab = if self.tab == Tab::Overview { Tab::Processes } else { Tab::Overview },
                    hid::F if ctrl && self.tab == Tab::Processes => self.filter_focus = true,
                    hid::UP | hid::DOWN if self.tab == Tab::Processes => {
                        let v = self.visible();
                        if v.is_empty() {
                            return Flow::Idle;
                        }
                        let cur = self.sel_pid.and_then(|p| v.iter().position(|q| q.pid == p));
                        let n = match (code, cur) {
                            (hid::UP, Some(i)) => i.saturating_sub(1),
                            (hid::DOWN, Some(i)) => (i + 1).min(v.len() - 1),
                            _ => 0,
                        };
                        self.sel_pid = Some(v[n].pid);
                        self.scroll = scroll_to_row(self.scroll, n as i32, ROW_H, Self::list_rect().h);
                    }
                    _ => return Flow::Idle,
                }
                Flow::Redraw
            }
            _ => Flow::Idle,
        }
    }

    fn draw(&mut self, cv: &mut Canvas, fonts: &mut Fonts, t: &Theme, host: &dyn Host) {
        let (mx, my) = self.mouse;
        cv.fill_rect(cv.bounds(), t.surface);
        // Abas.
        for (i, (tab, label)) in [(Tab::Overview, "Visão geral"), (Tab::Processes, "Processos")].into_iter().enumerate() {
            let r = Self::tab_rect(i as i32);
            let on = self.tab == tab;
            if on {
                cv.fill_rrect(r, 8, t.accent_bg);
            } else if r.contains(mx, my) {
                cv.fill_rrect(r, 8, t.surface2);
            }
            fonts.draw_in(cv, r, Align::Center, Weight::SemiBold, 14.0, label, if on { t.accent } else { t.dim });
        }
        cv.fill_rect(Rect::new(0, TAB_H - 1, W, 1), t.border);

        let s = &self.stats;
        let total = s.mem_total.max(1);
        let used = s.mem_total.saturating_sub(s.mem_free);
        match self.tab {
            Tab::Overview => {
                let secs = HISTORY as u64 * u64::from(INTERVALS[self.interval]) / 1000;
                let span = if secs >= 120 { "2 minutos".to_string() } else { format!("{secs} s") };
                // CPU.
                let c = Rect::new(16, TAB_H + 12, 480, 138);
                cv.fill_rrect(c, 12, t.surface2);
                fonts.draw_in(cv, Rect::new(c.x + 14, c.y + 8, 200, 20), Align::Left, Weight::SemiBold, 14.0, "CPU", t.text);
                fonts.draw_in(cv, Rect::new(c.x, c.y + 8, c.w - 14, 20), Align::Right, Weight::SemiBold, 14.0, &fmt_pct(s.cpu_permille), t.accent);
                let cpu: Vec<f64> = self.history.iter().map(|h| f64::from(h.cpu) / 10.0).collect();
                Self::chart(cv, t, Rect::new(c.x + 12, c.y + 32, c.w - 24, 78), &cpu, 100.0, t.accent);
                let sub = format!("Últimos {span} · {} CPU · {} processos", s.cpus.max(1), self.procs.len());
                fonts.draw_in(cv, Rect::new(c.x + 14, c.bottom() - 24, c.w - 28, 20), Align::Left, Weight::Regular, 12.0, &sub, t.dim);
                // Memória.
                let m = Rect::new(16, c.bottom() + 8, 480, 150);
                cv.fill_rrect(m, 12, t.surface2);
                fonts.draw_in(cv, Rect::new(m.x + 14, m.y + 8, 200, 20), Align::Left, Weight::SemiBold, 14.0, "Memória", t.text);
                let mem_txt = format!("{} / {}", fmt_mib(used), fmt_mib(s.mem_total));
                fonts.draw_in(cv, Rect::new(m.x, m.y + 8, m.w - 14, 20), Align::Right, Weight::SemiBold, 14.0, &mem_txt, t.text);
                let mv: Vec<f64> = self.history.iter().map(|h| h.mem_used as f64).collect();
                Self::chart(cv, t, Rect::new(m.x + 12, m.y + 32, m.w - 24, 70), &mv, total as f64, Color::rgb(0x6c, 0x9c, 0xf0));
                // Barra empilhada: apps / kernel / livre.
                let bar = Rect::new(m.x + 14, m.y + 110, m.w - 28, 10);
                cv.fill_rrect(bar, 5, t.border);
                let wa = (s.mem_apps * bar.w as u64 / total) as i32;
                let wk = (s.mem_kernel * bar.w as u64 / total) as i32;
                if wa > 0 {
                    cv.fill_rrect(Rect::new(bar.x, bar.y, wa.max(6), bar.h), 5, Color::rgb(0x6c, 0x9c, 0xf0));
                }
                if wk > 0 {
                    cv.fill_rrect(Rect::new(bar.x + wa, bar.y, wk.max(6), bar.h), 5, Color::rgb(0xf0, 0xb0, 0x4c));
                }
                let legend = format!("Apps {} · Kernel {} · Livre {}", fmt_mib(s.mem_apps), fmt_mib(s.mem_kernel), fmt_mib(s.mem_free));
                fonts.draw_in(cv, Rect::new(m.x + 14, m.bottom() - 24, m.w - 28, 20), Align::Left, Weight::Regular, 12.0, &legend, t.dim);
                // Rede.
                let n = Rect::new(16, m.bottom() + 8, 480, H - FOOT_H - (m.bottom() + 8) - 8);
                cv.fill_rrect(n, 12, t.surface2);
                let last = self.history.last().copied().unwrap_or_default();
                fonts.draw_in(cv, Rect::new(n.x + 14, n.y + 6, 120, 20), Align::Left, Weight::SemiBold, 14.0, "Rede", t.text);
                let rt = format!("↓ {}   ↑ {}", fmt_rate(last.rx), fmt_rate(last.tx));
                fonts.draw_in(cv, Rect::new(n.x, n.y + 6, n.w - 14, 20), Align::Right, Weight::Regular, 13.0, &rt, t.dim);
                let peak = self.history.iter().map(|h| h.rx.max(h.tx)).max().unwrap_or(0).max(1024) as f64;
                let rx: Vec<f64> = self.history.iter().map(|h| h.rx as f64).collect();
                let tx: Vec<f64> = self.history.iter().map(|h| h.tx as f64).collect();
                let cr = Rect::new(n.x + 12, n.y + 30, n.w - 24, n.h - 40);
                Self::chart(cv, t, cr, &rx, peak, Color::rgb(0x4c, 0xd0, 0x8c));
                for i in 1..tx.len() {
                    let step = cr.w as f32 / (HISTORY as f32 - 1.0);
                    let off = (HISTORY - tx.len()) as f32;
                    let y = |v: f64| cr.bottom() as f32 - 1.0 - (v / peak).clamp(0.0, 1.0) as f32 * (cr.h - 3) as f32;
                    cv.line(cr.x as f32 + (off + i as f32 - 1.0) * step, y(tx[i - 1]), cr.x as f32 + (off + i as f32) * step, y(tx[i]), 1.8, Color::rgb(0xf0, 0x6c, 0x8c));
                }
                // Coluna da direita.
                let x = 508;
                let w = W - 16 - x;
                let up = s.uptime_ms / 1000;
                let threads: u32 = self.procs.iter().map(|p| p.threads).sum();
                let cards = [
                    ("Tempo ligado", fmt_uptime(up)),
                    ("Processos", self.procs.len().to_string()),
                    ("Threads", threads.to_string()),
                    ("Trocas de contexto", s.switches.to_string()),
                ];
                for (i, (k, v)) in cards.iter().enumerate() {
                    Self::card(cv, fonts, t, Rect::new(x, TAB_H + 12 + i as i32 * 62, w, 54), k, v);
                }
                let p = Rect::new(x, TAB_H + 12 + 4 * 62, w, H - FOOT_H - (TAB_H + 12 + 4 * 62) - 8);
                cv.fill_rrect(p, 12, t.surface2);
                fonts.draw_in(cv, Rect::new(p.x + 14, p.y + 8, p.w - 28, 20), Align::Left, Weight::SemiBold, 14.0, "Processador", t.text);
                let cpus = s.cpus.max(1);
                for i in 0..cpus.min(8) {
                    let y = p.y + 38 + i as i32 * 22;
                    fonts.draw_in(cv, Rect::new(p.x + 14, y, 40, 16), Align::Left, Weight::Regular, 12.0, &format!("CPU {i}"), t.dim);
                    let b = Rect::new(p.x + 58, y + 3, p.w - 58 - 56, 10);
                    cv.fill_rrect(b, 5, t.border);
                    // O Core mede o conjunto; cada linha mostra a carga média por CPU.
                    let w = (s.cpu_permille.min(1000) as i32 * b.w / 1000).max(0);
                    if w > 0 {
                        cv.fill_rrect(Rect::new(b.x, b.y, w.max(6), b.h), 5, t.accent);
                    }
                    fonts.draw_in(cv, Rect::new(b.right() + 6, y, 46, 16), Align::Right, Weight::Regular, 12.0, &fmt_pct(s.cpu_permille), t.text);
                }
            }
            Tab::Processes => {
                self.filter.draw(cv, fonts, t, Self::filter_rect(), self.filter_focus, "Filtrar por nome ou PID");
                button(cv, fonts, t, Self::end_btn(), "Encerrar processo", ButtonStyle::Normal, false, false);
                cv.fill_rrect(Self::end_btn(), 9, Color::rgba(t.surface.r, t.surface.g, t.surface.b, 140));
                // Cabeçalho.
                let hy = Self::head_y();
                let heads = [(Col::Name, "Nome"), (Col::Pid, "PID"), (Col::State, "Estado"), (Col::Cpu, "CPU"), (Col::Memory, "Memória"), (Col::Threads, "Threads")];
                for (c, label) in heads {
                    fonts.draw_in(cv, Rect::new(Self::col_x(c), hy, 110, 26), Align::Left, Weight::SemiBold, 12.0, label, t.dim);
                    if self.sort == c {
                        let w = fonts.measure(Weight::SemiBold, 12.0, label);
                        let g = if self.asc { crate::widgets::Glyph::Up } else { crate::widgets::Glyph::Down };
                        crate::widgets::glyph(cv, g, Rect::new(Self::col_x(c) + w + 2, hy + 4, 18, 18), t.dim);
                    }
                }
                cv.fill_rect(Rect::new(16, hy + 25, W - 32, 1), t.border);
                // Linhas.
                let l = Self::list_rect();
                self.scroll = clamp_scroll(self.scroll, self.visible().len() as i32 * ROW_H, l.h);
                let vis = self.visible();
                let old = cv.set_clip(l);
                if vis.is_empty() {
                    fonts.draw_in(cv, Rect::new(l.x, l.y + 30, l.w, 22), Align::Center, Weight::Regular, 14.0, "Nenhum processo", t.dim);
                }
                for (i, p) in vis.iter().enumerate() {
                    let r = Rect::new(l.x, l.y + i as i32 * ROW_H - self.scroll, l.w - 10, ROW_H - 2);
                    if r.bottom() < l.y || r.y > l.bottom() {
                        continue;
                    }
                    if self.sel_pid == Some(p.pid) {
                        cv.fill_rrect(r, 7, t.accent_bg);
                    } else if self.hot == Some(i) {
                        cv.fill_rrect(r, 7, t.surface2);
                    }
                    let cell = |cv: &mut Canvas, fonts: &mut Fonts, c: Col, w: i32, text: &str, color: Color| {
                        let tx = fonts.fit(Weight::Regular, 13.0, text, w);
                        fonts.draw_in(cv, Rect::new(Self::col_x(c), r.y, w, r.h), Align::Left, Weight::Regular, 13.0, &tx, color);
                    };
                    cell(cv, fonts, Col::Name, 290, &p.name, t.text);
                    cell(cv, fonts, Col::Pid, 60, &p.pid.to_string(), t.dim);
                    cell(cv, fonts, Col::State, 100, state_name(p.state), t.dim);
                    cell(cv, fonts, Col::Cpu, 70, &fmt_pct(p.cpu_permille), t.text);
                    cell(cv, fonts, Col::Memory, 90, &fmt_mib(p.memory), t.text);
                    cell(cv, fonts, Col::Threads, 50, &p.threads.to_string(), t.dim);
                }
                cv.restore_clip(old);
                scrollbar(cv, t, l, vis.len() as i32 * ROW_H, self.scroll);
                // Detalhes.
                let d = Rect::new(16, l.bottom() + 8, W - 32, 76);
                cv.fill_rrect(d, 10, t.surface2);
                match self.sel_pid.and_then(|pid| self.procs.iter().find(|p| p.pid == pid)) {
                    Some(p) => {
                        fonts.draw_in(cv, Rect::new(d.x + 14, d.y + 6, d.w - 28, 24), Align::Left, Weight::SemiBold, 15.0, &p.name, t.text);
                        let line = format!(
                            "PID {} · {} · CPU {} · Memória {} · {} thread(s)",
                            p.pid,
                            state_name(p.state),
                            fmt_pct(p.cpu_permille),
                            fmt_mib(p.memory),
                            p.threads
                        );
                        fonts.draw_in(cv, Rect::new(d.x + 14, d.y + 32, d.w - 28, 20), Align::Left, Weight::Regular, 13.0, &line, t.dim);
                        fonts.draw_in(cv, Rect::new(d.x + 14, d.y + 52, d.w - 28, 18), Align::Left, Weight::Regular, 11.0, "Encerrar processos ainda não tem interface na ABI.", t.dim);
                    }
                    None => fonts.draw_in(cv, d, Align::Center, Weight::Regular, 13.0, "Selecione um processo para ver os detalhes", t.dim),
                }
            }
        }

        // Rodapé: intervalo e custo do próprio monitor.
        let f = Rect::new(0, H - FOOT_H, W, FOOT_H);
        cv.fill_rect(f, t.surface2);
        cv.fill_rect(Rect::new(0, f.y, W, 1), t.border);
        let me = self.procs.iter().find(|p| p.name.contains("monitor")).map_or(0, |p| p.cpu_permille);
        let cost = format!("Monitor: {} CPU · {} ms por atualização", fmt_pct(me), self.sampled_ms);
        fonts.draw_in(cv, Rect::new(16, f.y, 420, f.h), Align::Left, Weight::Regular, 12.0, &cost, t.dim);
        let _ = host;
        fonts.draw_in(cv, Rect::new(W - 16 - 3 * 58 - 130, f.y, 124, f.h), Align::Right, Weight::Regular, 12.0, "Atualizar a cada", t.dim);
        for (i, label) in ["0,5 s", "1 s", "2 s"].into_iter().enumerate() {
            let r = Self::interval_rect(i);
            let on = self.interval == i;
            cv.fill_rrect(r, 8, if on { t.accent_bg } else if r.contains(mx, my) { t.surface3 } else { t.surface });
            fonts.draw_in(cv, r, Align::Center, Weight::SemiBold, 12.0, label, if on { t.accent } else { t.dim });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::{Cell, RefCell};

    struct Fake {
        mono: Cell<u64>,
        wins: RefCell<Vec<WinInfo>>,
        focused: RefCell<Vec<u32>>,
        logs: RefCell<Vec<String>>,
        stats: Cell<Stats>,
    }
    impl Host for Fake {
        fn wall_secs(&self) -> u64 {
            0
        }
        fn monotonic_ms(&self) -> u64 {
            self.mono.get()
        }
        fn log(&self, m: &str) {
            self.logs.borrow_mut().push(m.into());
        }
        fn windows(&self) -> Vec<WinInfo> {
            self.wins.borrow().clone()
        }
        fn apps(&self) -> Vec<String> {
            vec!["calc".into(), "clock".into(), "monitor".into()]
        }
        fn focus(&mut self, id: u32) -> Result<(), String> {
            self.focused.borrow_mut().push(id);
            Ok(())
        }
        fn sys_stats(&self) -> Stats {
            self.stats.get()
        }
        fn sys_procs(&self) -> Vec<ProcInfo> {
            let p = |pid, name: &str, cpu, memory, threads| ProcInfo { pid, name: name.into(), state: 0, threads, cpu_permille: cpu, memory };
            vec![p(1, "kernel", 10, 4 << 20, 3), p(2, "monitor", 25, 2 << 20, 1), p(3, "calc", 0, 1 << 20, 1)]
        }
    }

    fn fake() -> Fake {
        let w = |id, app: &str, focused| WinInfo { id, app: app.into(), title: app.into(), focused };
        let stats = Stats { uptime_ms: 75_000, mem_total: 497 << 20, mem_apps: 10 << 20, mem_kernel: 8 << 20, mem_free: 479 << 20, cpus: 1, cpu_permille: 130, ..Stats::default() };
        Fake {
            mono: Cell::new(0),
            wins: RefCell::new(vec![w(1, "monitor", false), w(2, "calc", true)]),
            focused: Default::default(),
            logs: Default::default(),
            stats: Cell::new(stats),
        }
    }

    fn click(m: &mut Monitor, h: &mut Fake, r: Rect) {
        m.event(Input::PointerDown { x: r.x + 4, y: r.y + 4, button: 1 }, h);
    }

    #[test]
    fn samples_with_selected_interval() {
        let (mut m, mut h) = (Monitor::new(), fake());
        m.start(&mut h);
        assert_eq!(m.window_count(), 2);
        assert_eq!(h.logs.borrow()[0], "monitor: 2 janela(s), 3 app(s)");
        assert_eq!(h.logs.borrow()[1], "monitor: 3 processo(s), 1 CPU(s)");
        h.mono.set(400);
        assert_eq!(m.tick(&mut h), Flow::Idle, "antes de 1 s não amostra");
        h.mono.set(1100);
        assert_eq!(m.tick(&mut h), Flow::Redraw);
        assert_eq!(m.samples(), 2);
        // Intervalo de 0,5 s.
        click(&mut m, &mut h, Monitor::interval_rect(0));
        h.mono.set(1700);
        assert_eq!(m.tick(&mut h), Flow::Redraw);
        assert_eq!(m.samples(), 3);
        // Intervalo de 2 s.
        click(&mut m, &mut h, Monitor::interval_rect(2));
        h.mono.set(2800);
        assert_eq!(m.tick(&mut h), Flow::Idle);
        h.mono.set(3800);
        assert_eq!(m.tick(&mut h), Flow::Redraw);
    }

    #[test]
    fn processes_filter_sort_select() {
        let (mut m, mut h) = (Monitor::new(), fake());
        m.start(&mut h);
        click(&mut m, &mut h, Monitor::tab_rect(1));
        assert_eq!(m.tab, Tab::Processes);
        let names = |m: &Monitor| m.visible().iter().map(|p| p.name.clone()).collect::<Vec<_>>();
        assert_eq!(names(&m), ["monitor", "kernel", "calc"], "CPU decrescente por padrão");
        // Cabeçalho Nome: crescente; de novo: decrescente.
        let x = Monitor::col_x(Col::Name) + 2;
        m.event(Input::PointerDown { x, y: Monitor::head_y() + 4, button: 1 }, &mut h);
        assert_eq!(names(&m), ["calc", "kernel", "monitor"]);
        m.event(Input::PointerDown { x, y: Monitor::head_y() + 4, button: 1 }, &mut h);
        assert_eq!(names(&m), ["monitor", "kernel", "calc"]);
        // Filtro por nome e por PID.
        click(&mut m, &mut h, Monitor::filter_rect());
        for c in "KER".chars() {
            m.event(Input::Key { code: 0x04, ch: Some(c), shift: false, ctrl: false, alt: false }, &mut h);
        }
        assert_eq!(names(&m), ["kernel"]);
        m.event(Input::Key { code: hid::ESC, ch: None, shift: false, ctrl: false, alt: false }, &mut h);
        assert_eq!(m.visible().len(), 3);
        // Seleção com o teclado.
        m.event(Input::Key { code: hid::DOWN, ch: None, shift: false, ctrl: false, alt: false }, &mut h);
        assert_eq!(m.sel_pid, Some(2));
        m.event(Input::Key { code: hid::DOWN, ch: None, shift: false, ctrl: false, alt: false }, &mut h);
        assert_eq!(m.sel_pid, Some(1));
    }

    #[test]
    fn draws_both_tabs_and_history_is_bounded() {
        let (mut m, h) = (Monitor::new(), fake());
        for _ in 0..150 {
            m.refresh(&h);
        }
        assert_eq!(m.samples(), HISTORY);
        let (w, hh) = m.size();
        let mut px = vec![0u8; (w * hh * 4) as usize];
        let mut fonts = Fonts::new();
        for tab in [Tab::Overview, Tab::Processes] {
            m.tab = tab;
            m.sel_pid = Some(2);
            for dark in [true, false] {
                let t = if dark { Theme::dark() } else { Theme::light() };
                m.draw(&mut Canvas::new(&mut px, w, hh), &mut fonts, &t, &h);
            }
            let distinct: std::collections::HashSet<[u8; 4]> = px.chunks_exact(4).map(|p| [p[0], p[1], p[2], p[3]]).collect();
            assert!(distinct.len() > 8);
        }
        assert_eq!(fmt_uptime(75), "1:15");
        assert_eq!(fmt_uptime(3725), "1:02:05");
        assert_eq!(fmt_mib(18 << 20), "18,0 MiB");
        assert_eq!(fmt_pct(125), "12,5 %");
    }
}
