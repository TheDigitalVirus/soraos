//! Monitor do sistema: dados que a ABI realmente oferece — edição/ABI, tempo ligado do app,
//! janelas abertas (clique foca), apps instalados e um gráfico do número de janelas ao longo do tempo.
//!
//! CPU e memória ficam de fora até existir uma interface de métricas na ABI (sem número inventado).

use sora_ui::{Align, Canvas, Fonts, Rect, Theme, Weight};

use crate::host::{Host, WinInfo};
use crate::input::{Input, hid};
use crate::{Flow, Window};

const W: i32 = 420;
const H: i32 = 480;
const ROW_H: i32 = 28;
const HISTORY: usize = 60;

pub struct Monitor {
    start_ms: Option<u64>,
    last_sample: u64,
    windows: Vec<WinInfo>,
    apps: Vec<String>,
    info: Vec<(String, String)>,
    /// Número de janelas a cada segundo (os últimos [`HISTORY`] s).
    history: Vec<u32>,
    hot_row: Option<usize>,
}

impl Default for Monitor {
    fn default() -> Self {
        Self::new()
    }
}

/// `1 d 02:03:04`-style: `h:mm:ss` ou `m:ss`.
pub fn fmt_uptime(secs: u64) -> String {
    if secs >= 3600 {
        format!("{}:{:02}:{:02}", secs / 3600, secs / 60 % 60, secs % 60)
    } else {
        format!("{}:{:02}", secs / 60, secs % 60)
    }
}

impl Monitor {
    pub fn new() -> Self {
        Self { start_ms: None, last_sample: 0, windows: Vec::new(), apps: Vec::new(), info: Vec::new(), history: Vec::new(), hot_row: None }
    }

    fn refresh(&mut self, host: &dyn Host) {
        self.windows = host.windows();
        // Mais recente (frente) primeiro.
        self.windows.reverse();
        self.apps = host.apps();
        self.info = host.system();
        self.history.push(self.windows.len() as u32);
        if self.history.len() > HISTORY {
            self.history.remove(0);
        }
    }

    fn list_rect() -> Rect {
        Rect::new(16, 236, W - 32, ROW_H * 6)
    }

    fn row_at(&self, x: i32, y: i32) -> Option<usize> {
        let r = Self::list_rect();
        if !r.contains(x, y) {
            return None;
        }
        let i = ((y - r.y) / ROW_H) as usize;
        (i < self.windows.len()).then_some(i)
    }

    pub fn window_count(&self) -> usize {
        self.windows.len()
    }
}

impl Window for Monitor {
    fn title(&self) -> String {
        "Monitor".into()
    }

    fn size(&self) -> (u32, u32) {
        (W as u32, H as u32)
    }

    fn tick_ms(&self) -> Option<u32> {
        Some(500)
    }

    fn start(&mut self, host: &mut dyn Host) {
        self.start_ms = Some(host.monotonic_ms());
        self.last_sample = host.monotonic_ms();
        self.refresh(host);
        host.log(&format!("monitor: {} janela(s), {} app(s)", self.windows.len(), self.apps.len()));
    }

    fn tick(&mut self, host: &mut dyn Host) -> Flow {
        let now = host.monotonic_ms();
        self.start_ms.get_or_insert(now);
        if now.saturating_sub(self.last_sample) >= 1000 || self.history.is_empty() {
            self.last_sample = now;
            self.refresh(host);
            host.log(&format!("monitor: {} janela(s), {} app(s)", self.windows.len(), self.apps.len()));
            return Flow::Redraw;
        }
        Flow::Idle
    }

    fn event(&mut self, ev: Input, host: &mut dyn Host) -> Flow {
        match ev {
            Input::Close => Flow::Quit,
            Input::Key { code: hid::ESC, .. } => Flow::Quit,
            Input::Key { code: hid::F5, .. } => {
                self.refresh(host);
                Flow::Redraw
            }
            Input::PointerMove { x, y } => {
                let hot = self.row_at(x, y);
                if hot != self.hot_row {
                    self.hot_row = hot;
                    Flow::Redraw
                } else {
                    Flow::Idle
                }
            }
            Input::PointerDown { x, y, button: 1 } => {
                if let Some(i) = self.row_at(x, y) {
                    let w = &self.windows[i];
                    match host.focus(w.id) {
                        Ok(()) => host.log(&format!("monitor: foco em {}", w.app)),
                        Err(e) => host.log(&format!("monitor: foco falhou: {e}")),
                    }
                    self.refresh(host);
                    return Flow::Redraw;
                }
                Flow::Idle
            }
            _ => Flow::Idle,
        }
    }

    fn draw(&mut self, cv: &mut Canvas, fonts: &mut Fonts, t: &Theme, host: &dyn Host) {
        let now = host.monotonic_ms();
        cv.fill_rect(cv.bounds(), t.surface);
        // Cartões de resumo.
        let up = now.saturating_sub(self.start_ms.unwrap_or(now)) / 1000;
        let mut cards: Vec<(String, String)> = self.info.clone();
        cards.push(("Janelas".into(), self.windows.len().to_string()));
        cards.push(("Apps instalados".into(), self.apps.len().to_string()));
        cards.push(("Monitor aberto há".into(), fmt_uptime(up)));
        let cw = (W - 32 - 8) / 2;
        for (i, (k, v)) in cards.iter().enumerate() {
            let r = Rect::new(16 + (i as i32 % 2) * (cw + 8), 16 + (i as i32 / 2) * 62, cw, 54);
            cv.fill_rrect(r, 10, t.surface2);
            fonts.draw_in(cv, Rect::new(r.x + 12, r.y + 6, r.w - 24, 20), Align::Left, Weight::Regular, 12.0, k, t.dim);
            fonts.draw_in(cv, Rect::new(r.x + 12, r.y + 24, r.w - 24, 26), Align::Left, Weight::SemiBold, 18.0, v, t.text);
        }
        // Gráfico: janelas ao longo do tempo.
        let g = Rect::new(16, 148, W - 32, 64);
        cv.fill_rrect(g, 10, t.surface2);
        fonts.draw_in(cv, Rect::new(g.x + 10, g.y + 4, 200, 16), Align::Left, Weight::Regular, 11.0, "janelas abertas (60 s)", t.dim);
        let max = self.history.iter().copied().max().unwrap_or(1).max(2) as f32;
        let inner = Rect::new(g.x + 10, g.y + 22, g.w - 20, g.h - 30);
        let step = inner.w as f32 / (HISTORY as f32 - 1.0);
        let off = HISTORY - self.history.len();
        let pt = |i: usize, v: u32| {
            (
                inner.x as f32 + (off + i) as f32 * step,
                inner.bottom() as f32 - v as f32 / max * inner.h as f32,
            )
        };
        for i in 1..self.history.len() {
            let (a, b) = (pt(i - 1, self.history[i - 1]), pt(i, self.history[i]));
            cv.line(a.0, a.1, b.0, b.1, 2.0, t.accent);
        }
        // Lista de janelas.
        fonts.draw_in(cv, Rect::new(16, 214, 200, 20), Align::Left, Weight::SemiBold, 13.0, "Janelas", t.text);
        let l = Self::list_rect();
        if self.windows.is_empty() {
            fonts.draw_in(cv, l, Align::Left, Weight::Regular, 14.0, "Nenhuma janela aberta.", t.dim);
        }
        for (i, w) in self.windows.iter().take(6).enumerate() {
            let r = Rect::new(l.x, l.y + i as i32 * ROW_H, l.w, ROW_H - 2);
            if self.hot_row == Some(i) {
                cv.fill_rrect(r, 7, t.surface2);
            }
            let name = fonts.fit(Weight::Regular, 14.0, &format!("{} — {}", w.app, w.title), r.w - 70);
            fonts.draw_in(cv, Rect::new(r.x + 8, r.y, r.w - 70, r.h), Align::Left, Weight::Regular, 14.0, &name, t.text);
            if w.focused {
                fonts.draw_in(cv, Rect::new(r.x, r.y, r.w - 8, r.h), Align::Right, Weight::SemiBold, 12.0, "em foco", t.accent);
            }
        }
        fonts.draw_in(cv, Rect::new(16, H - 30, W - 32, 20), Align::Left, Weight::Regular, 11.0, "Clique numa janela para trazê-la à frente · F5 atualiza", t.dim);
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
        fn system(&self) -> Vec<(String, String)> {
            vec![("Edição".into(), "Core".into())]
        }
        fn focus(&mut self, id: u32) -> Result<(), String> {
            self.focused.borrow_mut().push(id);
            Ok(())
        }
    }

    fn fake() -> Fake {
        let w = |id, app: &str, focused| WinInfo { id, app: app.into(), title: app.into(), focused };
        Fake {
            mono: Cell::new(0),
            wins: RefCell::new(vec![w(1, "monitor", false), w(2, "calc", true)]),
            focused: Default::default(),
            logs: Default::default(),
        }
    }

    #[test]
    fn samples_and_focuses() {
        let (mut m, mut h) = (Monitor::new(), fake());
        m.start(&mut h);
        assert_eq!(m.window_count(), 2);
        assert_eq!(h.logs.borrow()[0], "monitor: 2 janela(s), 3 app(s)");
        // Menos de 1 s depois: nada.
        h.mono.set(400);
        assert_eq!(m.tick(&mut h), Flow::Idle);
        assert_eq!(h.logs.borrow().len(), 1);
        h.wins.borrow_mut().push(WinInfo { id: 3, app: "clock".into(), title: "Relógio".into(), focused: false });
        h.mono.set(1200);
        assert_eq!(m.tick(&mut h), Flow::Redraw);
        assert_eq!(m.history, [2, 3]);
        // A frente (última da ABI) vem primeiro: linha 0 = clock (id 3).
        let r = Monitor::list_rect();
        m.event(Input::PointerDown { x: r.x + 5, y: r.y + 5, button: 1 }, &mut h);
        assert_eq!(*h.focused.borrow(), [3]);
        // Clique fora das linhas existentes: nada.
        let before = h.focused.borrow().len();
        m.event(Input::PointerDown { x: r.x + 5, y: r.y + ROW_H * 5, button: 1 }, &mut h);
        assert_eq!(h.focused.borrow().len(), before);
    }

    #[test]
    fn history_is_bounded_and_draws() {
        let (mut m, h) = (Monitor::new(), fake());
        for _ in 0..90 {
            m.refresh(&h);
        }
        assert_eq!(m.history.len(), HISTORY);
        let (w, hh) = m.size();
        let mut px = vec![0u8; (w * hh * 4) as usize];
        let mut cv = Canvas::new(&mut px, w, hh);
        m.draw(&mut cv, &mut Fonts::new(), &Theme::dark(), &h);
        let distinct: std::collections::HashSet<[u8; 4]> = px.chunks_exact(4).map(|p| [p[0], p[1], p[2], p[3]]).collect();
        assert!(distinct.len() > 8);
        assert_eq!(fmt_uptime(75), "1:15");
        assert_eq!(fmt_uptime(3725), "1:02:05");
    }
}
