//! Relógio: hora local (analógico + digital + data), cronômetro com voltas e temporizador.

use sora_ui::{Align, Canvas, Color, Fonts, Rect, Theme, Weight};

use crate::host::{Host, civil};
use crate::input::{Input, hid};
use crate::{Flow, Window};

const W: i32 = 360;
const H: i32 = 440;
const TABS_H: i32 = 44;

const DAYS: [&str; 7] = ["domingo", "segunda-feira", "terça-feira", "quarta-feira", "quinta-feira", "sexta-feira", "sábado"];
const MONTHS: [&str; 12] = [
    "janeiro", "fevereiro", "março", "abril", "maio", "junho", "julho", "agosto", "setembro", "outubro",
    "novembro", "dezembro",
];

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Tab {
    Clock,
    Stopwatch,
    Timer,
}

const TABS: [(Tab, &str); 3] = [(Tab::Clock, "Relógio"), (Tab::Stopwatch, "Cronômetro"), (Tab::Timer, "Timer")];

/// `mm:ss.cc` a partir de milissegundos.
pub fn fmt_stopwatch(ms: u64) -> String {
    let (m, s, c) = (ms / 60_000, ms / 1000 % 60, ms / 10 % 100);
    format!("{m:02}:{s:02}.{c:02}")
}

/// `mm:ss` (ou `h:mm:ss`) de segundos.
pub fn fmt_timer(secs: u64) -> String {
    if secs >= 3600 {
        format!("{}:{:02}:{:02}", secs / 3600, secs / 60 % 60, secs % 60)
    } else {
        format!("{:02}:{:02}", secs / 60, secs % 60)
    }
}

/// Hora e data locais já formatadas.
pub fn local_strings(secs: u64, offset_min: i32, h24: bool) -> (String, String, u32) {
    let local = secs as i64 + i64::from(offset_min) * 60;
    let (y, mo, d, h, mi, s, wd) = civil(local);
    let time = if h24 {
        format!("{h:02}:{mi:02}:{s:02}")
    } else {
        let h12 = if h % 12 == 0 { 12 } else { h % 12 };
        format!("{h12}:{mi:02}:{s:02} {}", if h < 12 { "AM" } else { "PM" })
    };
    let date = format!("{}, {d} de {} de {y}", DAYS[wd as usize], MONTHS[mo as usize - 1]);
    (time, date, s)
}

#[derive(Default)]
struct Stopwatch {
    /// Acumulado até a última parada.
    acc_ms: u64,
    /// Instante (monotônico) em que começou a rodar, se está rodando.
    since: Option<u64>,
    laps: Vec<u64>,
}

impl Stopwatch {
    fn elapsed(&self, now: u64) -> u64 {
        self.acc_ms + self.since.map_or(0, |s| now.saturating_sub(s))
    }
}

struct Timer {
    /// Duração configurada (s).
    total: u64,
    /// Restante quando parado/pausado (ms).
    left_ms: u64,
    since: Option<u64>,
    done: bool,
}

impl Timer {
    fn remaining_ms(&self, now: u64) -> u64 {
        self.left_ms.saturating_sub(self.since.map_or(0, |s| now.saturating_sub(s)))
    }
}

pub struct Clock {
    tab: Tab,
    sw: Stopwatch,
    timer: Timer,
    last_second: u32,
    hot_tab: Option<usize>,
}

impl Default for Clock {
    fn default() -> Self {
        Self::new()
    }
}

impl Clock {
    pub fn new() -> Self {
        Self {
            tab: Tab::Clock,
            sw: Stopwatch::default(),
            timer: Timer { total: 300, left_ms: 300_000, since: None, done: false },
            last_second: 99,
            hot_tab: None,
        }
    }

    pub fn tab(&self) -> Tab {
        self.tab
    }

    fn tab_rect(i: usize) -> Rect {
        let w = (W - 24) / 3;
        Rect::new(12 + i as i32 * w, 8, w - 4, TABS_H - 12)
    }

    fn toggle_stopwatch(&mut self, host: &dyn Host) {
        let now = host.monotonic_ms();
        match self.sw.since.take() {
            Some(s) => {
                self.sw.acc_ms += now.saturating_sub(s);
                host.log(&format!("clock: cronômetro {}", fmt_stopwatch(self.sw.acc_ms)));
            }
            None => self.sw.since = Some(now),
        }
    }

    fn toggle_timer(&mut self, host: &dyn Host) {
        let now = host.monotonic_ms();
        if self.timer.done {
            self.reset_timer();
            return;
        }
        match self.timer.since.take() {
            Some(s) => self.timer.left_ms = self.timer.left_ms.saturating_sub(now.saturating_sub(s)),
            None => {
                if self.timer.left_ms == 0 {
                    return;
                }
                host.log(&format!("clock: timer iniciado {}", fmt_timer(self.timer.left_ms.div_ceil(1000))));
                self.timer.since = Some(now);
            }
        }
    }

    fn reset_timer(&mut self) {
        self.timer.left_ms = self.timer.total * 1000;
        self.timer.since = None;
        self.timer.done = false;
    }

    fn adjust_timer(&mut self, delta_s: i64) {
        if self.timer.since.is_some() || self.timer.done {
            return;
        }
        self.timer.total = (self.timer.total as i64 + delta_s).clamp(10, 99 * 3600) as u64;
        self.timer.left_ms = self.timer.total * 1000;
    }

    fn running(&self) -> bool {
        self.sw.since.is_some() || self.timer.since.is_some()
    }
}

impl Window for Clock {
    fn title(&self) -> String {
        "Relógio".into()
    }

    fn size(&self) -> (u32, u32) {
        (W as u32, H as u32)
    }

    fn tick_ms(&self) -> Option<u32> {
        Some(if self.running() { 40 } else { 250 })
    }

    fn tick(&mut self, host: &mut dyn Host) -> Flow {
        let now = host.monotonic_ms();
        if self.timer.since.is_some() && self.timer.remaining_ms(now) == 0 {
            self.timer.since = None;
            self.timer.left_ms = 0;
            self.timer.done = true;
            host.log("clock: timer terminou");
            return Flow::Redraw;
        }
        if self.running() && self.tab != Tab::Clock {
            return Flow::Redraw;
        }
        let (_, _, s) = local_strings(host.wall_secs(), host.utc_offset_min(), true);
        if self.tab == Tab::Clock && s != self.last_second {
            self.last_second = s;
            return Flow::Redraw;
        }
        Flow::Idle
    }

    fn event(&mut self, ev: Input, host: &mut dyn Host) -> Flow {
        match ev {
            Input::Close => Flow::Quit,
            Input::PointerMove { x, y } => {
                let hot = (0..3).find(|i| Self::tab_rect(*i).contains(x, y));
                if hot != self.hot_tab {
                    self.hot_tab = hot;
                    return Flow::Redraw;
                }
                Flow::Idle
            }
            Input::PointerDown { x, y, button: 1 } => {
                if let Some(i) = (0..3).find(|i| Self::tab_rect(*i).contains(x, y)) {
                    self.tab = TABS[i].0;
                    return Flow::Redraw;
                }
                // Botões grandes da aba (primário à direita, secundário à esquerda).
                let (left, right) = (action_rect(false), action_rect(true));
                let key = if right.contains(x, y) {
                    Some(hid::SPACE)
                } else if left.contains(x, y) {
                    Some(if self.tab == Tab::Stopwatch { 0x0F } else { 0x15 }) // L / R
                } else {
                    None
                };
                match key {
                    Some(k) => self.event(Input::Key { code: k, ch: None, shift: false, ctrl: false, alt: false }, host),
                    None => Flow::Idle,
                }
            }
            Input::Key { code, ctrl: false, alt: false, .. } => {
                match code {
                    0x1E => self.tab = Tab::Clock,
                    0x1F => self.tab = Tab::Stopwatch,
                    0x20 => self.tab = Tab::Timer,
                    hid::TAB => {
                        let i = TABS.iter().position(|t| t.0 == self.tab).unwrap_or(0);
                        self.tab = TABS[(i + 1) % 3].0;
                    }
                    hid::ESC => return Flow::Quit,
                    _ => match self.tab {
                        Tab::Clock => return Flow::Idle,
                        Tab::Stopwatch => match code {
                            hid::SPACE => self.toggle_stopwatch(host),
                            0x15 => self.sw = Stopwatch::default(), // R
                            0x0F => {
                                // L: volta
                                if self.sw.since.is_some() {
                                    let t = self.sw.elapsed(host.monotonic_ms());
                                    self.sw.laps.push(t);
                                    host.log(&format!("clock: volta {} {}", self.sw.laps.len(), fmt_stopwatch(t)));
                                }
                            }
                            _ => return Flow::Idle,
                        },
                        Tab::Timer => match code {
                            hid::SPACE | hid::ENTER => self.toggle_timer(host),
                            0x15 => self.reset_timer(),
                            hid::UP => self.adjust_timer(60),
                            hid::DOWN => self.adjust_timer(-60),
                            hid::RIGHT => self.adjust_timer(10),
                            hid::LEFT => self.adjust_timer(-10),
                            _ => return Flow::Idle,
                        },
                    },
                }
                Flow::Redraw
            }
            _ => Flow::Idle,
        }
    }

    fn draw(&mut self, cv: &mut Canvas, fonts: &mut Fonts, t: &Theme, host: &dyn Host) {
        cv.fill_rect(cv.bounds(), t.surface);
        for (i, (tab, label)) in TABS.iter().enumerate() {
            let r = Self::tab_rect(i);
            let active = *tab == self.tab;
            if active {
                cv.fill_rrect(r, 9, t.accent_bg);
            } else if self.hot_tab == Some(i) {
                cv.fill_rrect(r, 9, t.surface2);
            }
            let col = if active { t.accent } else { t.dim };
            fonts.draw_in(cv, r, Align::Center, Weight::SemiBold, 14.0, label, col);
        }
        let now = host.monotonic_ms();
        let body = Rect::new(0, TABS_H + 8, W, H - TABS_H - 8);
        match self.tab {
            Tab::Clock => draw_clock(cv, fonts, t, body, host),
            Tab::Stopwatch => {
                let big = fmt_stopwatch(self.sw.elapsed(now));
                fonts.draw_in(cv, Rect::new(0, body.y + 20, W, 70), Align::Center, Weight::SemiBold, 54.0, &big, t.text);
                let running = self.sw.since.is_some();
                action_buttons(cv, fonts, t, if running { "Volta" } else { "Zerar" }, if running { "Parar" } else { "Iniciar" }, running);
                let list = Rect::new(24, body.y + 100, W - 48, 150);
                let old = cv.set_clip(list);
                for (i, lap) in self.sw.laps.iter().rev().take(6).enumerate() {
                    let n = self.sw.laps.len() - i;
                    let y = list.y + i as i32 * 24;
                    fonts.draw_in(cv, Rect::new(list.x, y, 80, 22), Align::Left, Weight::Regular, 14.0, &format!("Volta {n}"), t.dim);
                    fonts.draw_in(cv, Rect::new(list.x, y, list.w, 22), Align::Right, Weight::Regular, 14.0, &fmt_stopwatch(*lap), t.text);
                }
                cv.restore_clip(old);
            }
            Tab::Timer => {
                let secs = if self.timer.since.is_some() {
                    self.timer.remaining_ms(now).div_ceil(1000)
                } else {
                    self.timer.left_ms.div_ceil(1000)
                };
                let col = if self.timer.done { t.danger } else { t.text };
                let shown = if self.timer.done { "Acabou!".to_string() } else { fmt_timer(secs) };
                fonts.draw_in(cv, Rect::new(0, body.y + 20, W, 70), Align::Center, Weight::SemiBold, 54.0, &shown, col);
                // Barra de progresso.
                let bar = Rect::new(40, body.y + 104, W - 80, 8);
                cv.fill_rrect(bar, 4, t.surface3);
                let total_ms = (self.timer.total * 1000).max(1);
                let left = if self.timer.since.is_some() { self.timer.remaining_ms(now) } else { self.timer.left_ms };
                let w = (bar.w as u64 * left.min(total_ms) / total_ms) as i32;
                if w > 0 {
                    cv.fill_rrect(Rect::new(bar.x, bar.y, w.max(8), bar.h), 4, t.accent);
                }
                let running = self.timer.since.is_some();
                let primary = if self.timer.done { "OK" } else if running { "Pausar" } else { "Iniciar" };
                action_buttons(cv, fonts, t, "Zerar", primary, running);
                fonts.draw_in(
                    cv,
                    Rect::new(0, body.y + 130, W, 24),
                    Align::Center,
                    Weight::Regular,
                    13.0,
                    "↑ ↓ minutos · ← → 10 s",
                    t.dim,
                );
            }
        }
    }
}

fn action_rect(primary: bool) -> Rect {
    let y = H - 150;
    if primary { Rect::new(W / 2 + 10, y, 110, 48) } else { Rect::new(W / 2 - 120, y, 110, 48) }
}

fn action_buttons(cv: &mut Canvas, fonts: &mut Fonts, t: &Theme, secondary: &str, primary: &str, running: bool) {
    use crate::widgets::{ButtonStyle, button};
    // Os botões ficam acima da lista de voltas só no cronômetro: posição fixa no rodapé.
    button(cv, fonts, t, action_rect(false), secondary, ButtonStyle::Normal, false, false);
    let style = if running { ButtonStyle::Normal } else { ButtonStyle::Accent };
    button(cv, fonts, t, action_rect(true), primary, style, false, false);
}

fn draw_clock(cv: &mut Canvas, fonts: &mut Fonts, t: &Theme, body: Rect, host: &dyn Host) {
    let secs = host.wall_secs();
    let (time, date, _) = local_strings(secs, host.utc_offset_min(), host.clock_24h());
    let local = secs as i64 + i64::from(host.utc_offset_min()) * 60;
    let (_, _, _, h, m, s, _) = civil(local);
    let (cx, cy, r) = (W as f32 / 2.0, body.y as f32 + 118.0, 100.0);
    cv.fill_circle(cx, cy, r + 4.0, t.surface3);
    cv.fill_circle(cx, cy, r, t.surface2);
    for i in 0..60 {
        let a = i as f32 * core::f32::consts::TAU / 60.0;
        let (sn, cs) = (a.sin(), -a.cos());
        let long = i % 5 == 0;
        let (r0, r1) = (if long { r - 14.0 } else { r - 8.0 }, r - 3.0);
        cv.line(cx + sn * r0, cy + cs * r0, cx + sn * r1, cy + cs * r1, if long { 2.5 } else { 1.0 }, if long { t.text } else { t.dim });
    }
    let hand = |cv: &mut Canvas, frac: f32, len: f32, w: f32, c: Color| {
        let a = frac * core::f32::consts::TAU;
        cv.line(cx, cy, cx + a.sin() * len, cy - a.cos() * len, w, c);
    };
    hand(cv, ((h % 12) as f32 + m as f32 / 60.0) / 12.0, r * 0.5, 5.0, t.text);
    hand(cv, (m as f32 + s as f32 / 60.0) / 60.0, r * 0.75, 3.5, t.text);
    hand(cv, s as f32 / 60.0, r * 0.85, 1.5, t.accent);
    cv.fill_circle(cx, cy, 5.0, t.accent);
    fonts.draw_in(cv, Rect::new(0, body.y + 232, W, 50), Align::Center, Weight::SemiBold, 38.0, &time, t.text);
    fonts.draw_in(cv, Rect::new(0, body.y + 284, W, 24), Align::Center, Weight::Regular, 15.0, &date, t.dim);
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    struct Fake {
        mono: Cell<u64>,
        wall: u64,
        offset: i32,
        logs: std::cell::RefCell<Vec<String>>,
    }
    impl Fake {
        fn new() -> Self {
            // 2026-12-11 16:30:05 UTC
            Self { mono: Cell::new(1000), wall: 1_797_006_605, offset: 0, logs: Default::default() }
        }
        fn advance(&self, ms: u64) {
            self.mono.set(self.mono.get() + ms);
        }
    }
    impl Host for Fake {
        fn wall_secs(&self) -> u64 {
            self.wall
        }
        fn monotonic_ms(&self) -> u64 {
            self.mono.get()
        }
        fn utc_offset_min(&self) -> i32 {
            self.offset
        }
        fn log(&self, m: &str) {
            self.logs.borrow_mut().push(m.to_string());
        }
    }

    fn key(c: &mut Clock, h: &mut Fake, code: u32) -> Flow {
        c.event(Input::Key { code, ch: None, shift: false, ctrl: false, alt: false }, h)
    }

    #[test]
    fn formats() {
        assert_eq!(fmt_stopwatch(61_230), "01:01.23");
        assert_eq!(fmt_timer(75), "01:15");
        assert_eq!(fmt_timer(3_725), "1:02:05");
        let (t, d, s) = local_strings(1_797_006_605, -180, true);
        assert_eq!((t.as_str(), d.as_str(), s), ("13:30:05", "sexta-feira, 11 de dezembro de 2026", 5));
        let (t12, ..) = local_strings(1_797_006_605, 0, false);
        assert_eq!(t12, "4:30:05 PM");
        let (midnight, ..) = local_strings(1_797_000_000 - 1_797_000_000 % 86_400, 0, false);
        assert!(midnight.starts_with("12:00:00 AM"), "{midnight}");
    }

    #[test]
    fn stopwatch_runs_laps_and_stops() {
        let (mut c, mut h) = (Clock::new(), Fake::new());
        key(&mut c, &mut h, 0x1F);
        assert_eq!(c.tab(), Tab::Stopwatch);
        key(&mut c, &mut h, hid::SPACE);
        h.advance(1500);
        key(&mut c, &mut h, 0x0F); // volta
        h.advance(2250);
        key(&mut c, &mut h, hid::SPACE); // para
        h.advance(5000); // parado: não conta
        assert_eq!(c.sw.elapsed(h.monotonic_ms()), 3750);
        assert_eq!(
            *h.logs.borrow(),
            ["clock: volta 1 00:01.50", "clock: cronômetro 00:03.75"]
        );
        key(&mut c, &mut h, 0x15); // zera
        assert_eq!(c.sw.elapsed(h.monotonic_ms()), 0);
    }

    #[test]
    fn timer_counts_down_and_finishes() {
        let (mut c, mut h) = (Clock::new(), Fake::new());
        key(&mut c, &mut h, 0x20);
        // 5 min padrão; -2 min; +10 s.
        key(&mut c, &mut h, hid::DOWN);
        key(&mut c, &mut h, hid::DOWN);
        key(&mut c, &mut h, hid::RIGHT);
        assert_eq!(c.timer.total, 190);
        key(&mut c, &mut h, hid::SPACE);
        assert_eq!(h.logs.borrow()[0], "clock: timer iniciado 03:10");
        h.advance(100_000);
        assert_eq!(c.tick(&mut h), Flow::Redraw);
        assert!(!c.timer.done);
        // Ajuste durante a contagem é ignorado.
        key(&mut c, &mut h, hid::UP);
        assert_eq!(c.timer.total, 190);
        h.advance(100_000);
        assert_eq!(c.tick(&mut h), Flow::Redraw);
        assert!(c.timer.done);
        assert_eq!(h.logs.borrow().last().unwrap(), "clock: timer terminou");
        // Espaço depois de acabar volta ao tempo configurado.
        key(&mut c, &mut h, hid::SPACE);
        assert!(!c.timer.done);
        assert_eq!(c.timer.left_ms, 190_000);
    }

    #[test]
    fn tabs_by_mouse_and_tick_only_redraws_on_second_change() {
        let (mut c, mut h) = (Clock::new(), Fake::new());
        let r = Clock::tab_rect(1);
        c.event(Input::PointerDown { x: r.x + 5, y: r.y + 5, button: 1 }, &mut h);
        assert_eq!(c.tab(), Tab::Stopwatch);
        key(&mut c, &mut h, 0x1E);
        assert_eq!(c.tab(), Tab::Clock);
        assert_eq!(c.tick(&mut h), Flow::Redraw); // primeiro segundo visto
        assert_eq!(c.tick(&mut h), Flow::Idle);
        h.wall += 1;
        assert_eq!(c.tick(&mut h), Flow::Redraw);
    }

    #[test]
    fn draws_every_tab() {
        let (mut c, h) = (Clock::new(), Fake::new());
        let (w, hh) = c.size();
        let mut fonts = Fonts::new();
        for tab in [0x1E, 0x1F, 0x20] {
            let mut host = Fake::new();
            key(&mut c, &mut host, tab);
            let mut px = vec![0u8; (w * hh * 4) as usize];
            let mut cv = Canvas::new(&mut px, w, hh);
            c.draw(&mut cv, &mut fonts, &Theme::dark(), &h);
            let distinct: std::collections::HashSet<[u8; 4]> = px.chunks_exact(4).map(|p| [p[0], p[1], p[2], p[3]]).collect();
            assert!(distinct.len() > 8, "aba {tab}: {} cores", distinct.len());
        }
    }
}
