//! Configurações: informações do sistema, tema, fuso/relógio e layout do teclado. Tudo passa por
//! `Host::set_pref` (a interface `sora:app/settings`), então vale para o sistema todo.

use sora_ui::kit::{Align, Canvas, Color, Fonts, Icon, Rect, Theme, Weight};

use crate::host::{Host, Language};
use crate::input::{Input, hid};
use crate::widgets::{ButtonStyle, TextField, button};
use crate::{Flow, Window};

const W: i32 = 600;
const H: i32 = 460;
const SIDE: i32 = 168;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Page {
    System,
    Appearance,
    Time,
    Keyboard,
    Language,
}

const PAGES: [(Page, &str, Icon); 5] = [
    (Page::System, "Sistema", Icon::Info),
    (Page::Appearance, "Aparência", Icon::Sun),
    (Page::Time, "Data e hora", Icon::Clock),
    (Page::Keyboard, "Teclado", Icon::Keyboard),
    (Page::Language, "Idioma · Language", Icon::Document),
];

/// Fusos oferecidos (minutos a leste de UTC). Sem horário de verão: o fuso é fixo.
pub const ZONES: [(&str, i32); 14] = [
    ("Fernando de Noronha", -120),
    ("Brasília", -180),
    ("Manaus", -240),
    ("Rio Branco", -300),
    ("Nova York", -300),
    ("Los Angeles", -480),
    ("UTC", 0),
    ("Londres", 0),
    ("Paris / Berlim", 60),
    ("Moscou", 180),
    ("Nova Délhi", 330),
    ("Pequim", 480),
    ("Tóquio", 540),
    ("Sydney", 600),
];

pub fn fmt_offset(min: i32) -> String {
    let sign = if min < 0 { '−' } else { '+' };
    let m = min.abs();
    if m % 60 == 0 { format!("UTC{sign}{}", m / 60) } else { format!("UTC{sign}{}:{:02}", m / 60, m % 60) }
}

pub struct Settings {
    page: Page,
    hot: Option<usize>,
    test: TextField,
    status: String,
    status_err: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self::new()
    }
}

impl Settings {
    pub fn new() -> Self {
        Self { page: Page::System, hot: None, test: TextField::default(), status: String::new(), status_err: false }
    }

    pub fn page(&self) -> Page {
        self.page
    }

    fn page_rect(i: usize) -> Rect {
        Rect::new(10, 64 + i as i32 * 44, SIDE - 20, 38)
    }

    fn content() -> Rect {
        Rect::new(SIDE + 24, 24, W - SIDE - 48, H - 48)
    }

    fn theme_rects() -> [Rect; 2] {
        let c = Self::content();
        let w = (c.w - 16) / 2;
        [Rect::new(c.x, c.y + 60, w, 150), Rect::new(c.x + w + 16, c.y + 60, w, 150)]
    }

    fn zone_rect(i: usize) -> Rect {
        let c = Self::content();
        let col = (i / 7) as i32;
        Rect::new(c.x + col * ((c.w) / 2 + 4), c.y + 120 + (i % 7) as i32 * 34, c.w / 2 - 4, 30)
    }

    fn h24_rect() -> Rect {
        let c = Self::content();
        Rect::new(c.x, c.y + 80, 220, 32)
    }

    fn layout_rect(i: usize) -> Rect {
        let c = Self::content();
        Rect::new(c.x, c.y + 60 + i as i32 * 62, c.w, 54)
    }

    fn test_rect() -> Rect {
        let c = Self::content();
        Rect::new(c.x, c.y + 60 + 2 * 62 + 30, c.w, 38)
    }

    fn set(&mut self, host: &mut dyn Host, key: &str, value: &str) {
        match host.set_pref(key, value) {
            Ok(()) => {
                host.log(&format!("config: {key}={value}"));
                self.status = String::new();
                self.status_err = false;
            }
            Err(e) => {
                self.status = e;
                self.status_err = true;
            }
        }
    }

    fn click(&mut self, x: i32, y: i32, host: &mut dyn Host) -> bool {
        for (i, (p, ..)) in PAGES.iter().enumerate() {
            if Self::page_rect(i).contains(x, y) {
                self.page = *p;
                return true;
            }
        }
        match self.page {
            Page::System => return false,
            Page::Appearance => {
                for (i, v) in ["dark", "light"].iter().enumerate() {
                    if Self::theme_rects()[i].contains(x, y) {
                        self.set(host, "theme", v);
                        return true;
                    }
                }
            }
            Page::Time => {
                if Self::h24_rect().contains(x, y) {
                    let v = if host.clock_24h() { "false" } else { "true" };
                    self.set(host, "clock-24h", v);
                    return true;
                }
                for (i, (_, off)) in ZONES.iter().enumerate() {
                    if Self::zone_rect(i).contains(x, y) {
                        self.set(host, "utc-offset", &off.to_string());
                        return true;
                    }
                }
            }
            Page::Keyboard => {
                for (i, v) in ["us", "br-abnt2"].iter().enumerate() {
                    if Self::layout_rect(i).contains(x, y) {
                        self.set(host, "layout", v);
                        return true;
                    }
                }
            }
            Page::Language => {
                for (i, v) in ["pt-BR", "en"].iter().enumerate() {
                    if Self::layout_rect(i).contains(x, y) {
                        self.set(host, "language", v);
                        return true;
                    }
                }
            }
        }
        false
    }
}

impl Window for Settings {
    fn title(&self) -> String {
        "Configurações".into()
    }

    fn size(&self) -> (u32, u32) {
        (W as u32, H as u32)
    }

    fn tick_ms(&self) -> Option<u32> {
        // Para a prévia da hora na aba de data e hora.
        Some(500)
    }

    fn tick(&mut self, _host: &mut dyn Host) -> Flow {
        if self.page == Page::Time { Flow::Redraw } else { Flow::Idle }
    }

    fn event(&mut self, ev: Input, host: &mut dyn Host) -> Flow {
        match ev {
            Input::Close => Flow::Quit,
            Input::PointerMove { x, y } => {
                let hot = (0..PAGES.len()).find(|i| Self::page_rect(*i).contains(x, y));
                if hot != self.hot {
                    self.hot = hot;
                    Flow::Redraw
                } else {
                    Flow::Idle
                }
            }
            Input::PointerDown { x, y, button: 1 } => {
                if self.click(x, y, host) { Flow::Redraw } else { Flow::Idle }
            }
            Input::Key { code, ctrl: false, alt: false, .. } => {
                if self.page == Page::Keyboard {
                    // Campo de teste de teclado: o que sai dele mostra o layout em uso.
                    return if self.test.key(&ev) { Flow::Redraw } else { Flow::Idle };
                }
                match code {
                    hid::ESC => Flow::Quit,
                    hid::UP | hid::DOWN => {
                        let i = PAGES.iter().position(|p| p.0 == self.page).unwrap_or(0);
                        let n = if code == hid::UP { (i + PAGES.len() - 1) % PAGES.len() } else { (i + 1) % PAGES.len() };
                        self.page = PAGES[n].0;
                        Flow::Redraw
                    }
                    _ => Flow::Idle,
                }
            }
            _ => Flow::Idle,
        }
    }

    fn draw(&mut self, cv: &mut Canvas, fonts: &mut Fonts, t: &Theme, host: &dyn Host) {
        cv.fill_rect(cv.bounds(), t.surface);
        cv.fill_rect(Rect::new(0, 0, SIDE, H), t.surface2);
        fonts.draw_in(cv, Rect::new(18, 18, SIDE - 30, 32), Align::Left, Weight::SemiBold, 18.0, "Configurações", t.text);
        for (i, (p, label, icon)) in PAGES.iter().enumerate() {
            let r = Self::page_rect(i);
            let active = *p == self.page;
            if active {
                cv.fill_rrect(r, 9, t.accent_bg);
            } else if self.hot == Some(i) {
                cv.fill_rrect(r, 9, t.surface3);
            }
            let col = if active { t.accent } else { t.text };
            icon.draw(cv, r.x + 12, r.y + 10, 18, 1.6, col);
            fonts.draw_in(cv, Rect::new(r.x + 40, r.y, r.w - 44, r.h), Align::Left, Weight::SemiBold, 14.0, label, col);
        }
        let c = Self::content();
        let title = PAGES.iter().find(|p| p.0 == self.page).map_or("", |p| p.1);
        fonts.draw_in(cv, Rect::new(c.x, c.y, c.w, 32), Align::Left, Weight::SemiBold, 22.0, title, t.text);
        match self.page {
            Page::System => {
                let mut rows = host.system();
                rows.push(("Apps instalados".into(), host.apps().len().to_string()));
                rows.push(("Janelas abertas".into(), host.windows().len().to_string()));
                rows.push(("Tema".into(), (if host.dark() { "Escuro" } else { "Claro" }).into()));
                rows.push(("Fuso".into(), fmt_offset(host.utc_offset_min())));
                rows.push(("Teclado".into(), (if host.layout() == "br-abnt2" { "Português (ABNT2)" } else { "Inglês (EUA)" }).into()));
                for (i, (k, v)) in rows.iter().enumerate() {
                    let r = Rect::new(c.x, c.y + 56 + i as i32 * 40, c.w, 36);
                    cv.fill_rrect(r, 9, t.surface2);
                    fonts.draw_in(cv, Rect::new(r.x + 14, r.y, 200, r.h), Align::Left, Weight::Regular, 14.0, k, t.dim);
                    fonts.draw_in(cv, Rect::new(r.x, r.y, r.w - 14, r.h), Align::Right, Weight::SemiBold, 14.0, v, t.text);
                }
            }
            Page::Appearance => {
                let dark = host.dark();
                for (i, (label, preview_bg, preview_fg)) in [("Escuro", Theme::dark(), Color::hex(0xe6ecec)), ("Claro", Theme::light(), Color::hex(0x1b2222))]
                    .iter()
                    .enumerate()
                {
                    let r = Self::theme_rects()[i];
                    let selected = dark == (i == 0);
                    cv.fill_rrect(r, 14, if selected { t.accent } else { t.border });
                    cv.fill_rrect(r.inset(2), 12, preview_bg.surface);
                    let bar = Rect::new(r.x + 14, r.y + 14, r.w - 28, 18);
                    cv.fill_rrect(bar, 6, preview_bg.surface3);
                    cv.fill_rrect(Rect::new(r.x + 14, r.y + 44, (r.w - 28) * 2 / 3, 10), 4, *preview_fg);
                    cv.fill_rrect(Rect::new(r.x + 14, r.y + 62, (r.w - 28) / 2, 10), 4, preview_bg.dim);
                    cv.fill_rrect(Rect::new(r.x + 14, r.y + 90, 60, 24), 8, preview_bg.accent);
                    fonts.draw_in(cv, Rect::new(r.x, r.bottom() - 30, r.w, 24), Align::Center, Weight::SemiBold, 14.0, label, preview_bg.text);
                }
            }
            Page::Time => {
                let h24 = host.clock_24h();
                let r = Self::h24_rect();
                button(cv, fonts, t, r, if h24 { "Relógio de 24 horas ✓" } else { "Relógio de 12 horas ✓" }, ButtonStyle::Normal, false, false);
                let (time, date, _) = crate::clock::local_strings(host.wall_secs(), host.utc_offset_min(), h24, host.language());
                fonts.draw_in(cv, Rect::new(c.x + 236, c.y + 76, c.w - 236, 40), Align::Right, Weight::SemiBold, 22.0, &time, t.text);
                fonts.draw_in(cv, Rect::new(c.x + 236, c.y + 100, c.w - 236, 20), Align::Right, Weight::Regular, 12.0, &date, t.dim);
                let cur = host.utc_offset_min();
                for (i, (name, off)) in ZONES.iter().enumerate() {
                    let r = Self::zone_rect(i);
                    let selected = *off == cur && ZONES.iter().position(|z| z.1 == cur) == Some(i);
                    cv.fill_rrect(r, 8, if selected { t.accent_bg } else { t.surface2 });
                    let col = if selected { t.accent } else { t.text };
                    fonts.draw_in(cv, Rect::new(r.x + 10, r.y, r.w - 90, r.h), Align::Left, Weight::Regular, 13.0, name, col);
                    fonts.draw_in(cv, Rect::new(r.x, r.y, r.w - 10, r.h), Align::Right, Weight::Regular, 12.0, &fmt_offset(*off), t.dim);
                }
                fonts.draw_in(cv, Rect::new(c.x, c.bottom() - 22, c.w, 20), Align::Left, Weight::Regular, 11.0, "O fuso é fixo (sem horário de verão).", t.dim);
            }
            Page::Keyboard => {
                let cur = host.layout();
                for (i, (code, name, sub)) in [("us", "Inglês (EUA)", "QWERTY padrão"), ("br-abnt2", "Português (ABNT2)", "ç, acentos com tecla morta (´ ` ~ ^ ¨)")].iter().enumerate() {
                    let r = Self::layout_rect(i);
                    let selected = cur == *code;
                    cv.fill_rrect(r, 11, if selected { t.accent } else { t.border });
                    cv.fill_rrect(r.inset(2), 9, if selected { t.accent_bg } else { t.surface2 });
                    fonts.draw_in(cv, Rect::new(r.x + 16, r.y + 8, r.w - 32, 22), Align::Left, Weight::SemiBold, 15.0, name, if selected { t.accent } else { t.text });
                    fonts.draw_in(cv, Rect::new(r.x + 16, r.y + 29, r.w - 32, 18), Align::Left, Weight::Regular, 12.0, sub, t.dim);
                }
                fonts.draw_in(cv, Rect::new(c.x, Self::test_rect().y - 24, c.w, 20), Align::Left, Weight::Regular, 12.0, "Teste o teclado:", t.dim);
                self.test.draw(cv, fonts, t, Self::test_rect(), true, "digite aqui (ex.: ação, você, ~a)");
            }
            Page::Language => {
                let cur = host.language();
                for (i, (lang, name, sub)) in [
                    (Language::PtBr, "Português (Brasil)", "nomes de dias e meses, data por extenso"),
                    (Language::En, "English", "day and month names, long date"),
                ]
                .iter()
                .enumerate()
                {
                    let r = Self::layout_rect(i);
                    let selected = cur == *lang;
                    cv.fill_rrect(r, 11, if selected { t.accent } else { t.border });
                    cv.fill_rrect(r.inset(2), 9, if selected { t.accent_bg } else { t.surface2 });
                    fonts.draw_in(cv, Rect::new(r.x + 16, r.y + 8, r.w - 32, 22), Align::Left, Weight::SemiBold, 15.0, name, if selected { t.accent } else { t.text });
                    fonts.draw_in(cv, Rect::new(r.x + 16, r.y + 29, r.w - 32, 18), Align::Left, Weight::Regular, 12.0, sub, t.dim);
                }
                let (_, date, _) = crate::clock::local_strings(host.wall_secs(), host.utc_offset_min(), host.clock_24h(), cur);
                fonts.draw_in(cv, Rect::new(c.x, c.y + 60 + 2 * 62 + 8, c.w, 20), Align::Left, Weight::Regular, 12.0, &date, t.dim);
                fonts.draw_in(cv, Rect::new(c.x, c.bottom() - 44, c.w, 32), Align::Left, Weight::Regular, 11.0, "Por enquanto só datas e nomes de dias e meses mudam; os demais textos continuam em português. / For now only dates, weekday and month names change; other texts stay in Portuguese.", t.dim);
            }
        }
        if !self.status.is_empty() {
            let col = if self.status_err { t.danger } else { t.dim };
            fonts.draw_in(cv, Rect::new(c.x, c.bottom() - 4, c.w, 20), Align::Left, Weight::Regular, 12.0, &self.status, col);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use sora_host_common::settings::Prefs;
    use std::cell::RefCell;

    /// Host com preferências de verdade (a mesma validação do sistema).
    struct H {
        prefs: RefCell<Prefs>,
        logs: RefCell<Vec<String>>,
    }
    impl H {
        fn new() -> Self {
            Self { prefs: RefCell::new(Prefs::default()), logs: Default::default() }
        }
    }
    impl Host for H {
        fn wall_secs(&self) -> u64 {
            1_797_006_605
        }
        fn monotonic_ms(&self) -> u64 {
            0
        }
        fn log(&self, m: &str) {
            self.logs.borrow_mut().push(m.into());
        }
        fn dark(&self) -> bool {
            self.prefs.borrow().dark
        }
        fn layout(&self) -> String {
            self.prefs.borrow().layout.code().into()
        }
        fn utc_offset_min(&self) -> i32 {
            self.prefs.borrow().utc_offset_min
        }
        fn clock_24h(&self) -> bool {
            self.prefs.borrow().clock_24h
        }
        fn language(&self) -> Language {
            self.prefs.borrow().language
        }
        fn set_pref(&mut self, k: &str, v: &str) -> Result<(), String> {
            self.prefs.borrow_mut().set(k, v)
        }
    }

    fn click(s: &mut Settings, h: &mut H, r: Rect) {
        s.event(Input::PointerDown { x: r.x + r.w / 2, y: r.y + r.h / 2, button: 1 }, h);
    }

    #[test]
    fn each_option_changes_the_real_preference() {
        let (mut s, mut h) = (Settings::new(), H::new());
        // Tema.
        click(&mut s, &mut h, Settings::page_rect(1));
        assert_eq!(s.page(), Page::Appearance);
        click(&mut s, &mut h, Settings::theme_rects()[1]);
        assert!(!h.prefs.borrow().dark);
        click(&mut s, &mut h, Settings::theme_rects()[0]);
        assert!(h.prefs.borrow().dark);
        // Fuso e relógio.
        click(&mut s, &mut h, Settings::page_rect(2));
        click(&mut s, &mut h, Settings::zone_rect(1)); // Brasília
        assert_eq!(h.prefs.borrow().utc_offset_min, -180);
        click(&mut s, &mut h, Settings::zone_rect(10)); // Nova Délhi
        assert_eq!(h.prefs.borrow().utc_offset_min, 330);
        click(&mut s, &mut h, Settings::h24_rect());
        assert!(!h.prefs.borrow().clock_24h);
        click(&mut s, &mut h, Settings::h24_rect());
        assert!(h.prefs.borrow().clock_24h);
        // Teclado.
        click(&mut s, &mut h, Settings::page_rect(3));
        click(&mut s, &mut h, Settings::layout_rect(1));
        assert_eq!(h.layout(), "br-abnt2");
        assert!(h.logs.borrow().iter().any(|l| l == "config: layout=br-abnt2"));
        // Idioma.
        click(&mut s, &mut h, Settings::page_rect(4));
        assert_eq!(s.page(), Page::Language);
        click(&mut s, &mut h, Settings::layout_rect(1));
        assert_eq!(h.language(), Language::En);
        assert!(h.logs.borrow().iter().any(|l| l == "config: language=en"));
        let (_, date, _) = crate::clock::local_strings(h.wall_secs(), 0, true, h.language());
        assert_eq!(date, "Friday, December 11, 2026");
        click(&mut s, &mut h, Settings::layout_rect(0));
        assert_eq!(h.language(), Language::PtBr);
        // Aba Sistema não muda nada.
        let before = *h.prefs.borrow();
        click(&mut s, &mut h, Settings::page_rect(0));
        click(&mut s, &mut h, Settings::content());
        assert_eq!(*h.prefs.borrow(), before);
    }

    #[test]
    fn rejected_value_shows_error_and_keeps_state() {
        struct Deny;
        impl Host for Deny {
            fn wall_secs(&self) -> u64 {
                0
            }
            fn monotonic_ms(&self) -> u64 {
                0
            }
        }
        let (mut s, mut h) = (Settings::new(), Deny);
        s.event(Input::PointerDown { x: Settings::page_rect(1).x + 5, y: Settings::page_rect(1).y + 5, button: 1 }, &mut h);
        let r = Settings::theme_rects()[1];
        s.event(Input::PointerDown { x: r.x + 5, y: r.y + 5, button: 1 }, &mut h);
        assert!(s.status_err && s.status.contains("indisponíveis"));
    }

    #[test]
    fn offsets_and_draw_every_page() {
        assert_eq!(fmt_offset(-180), "UTC−3");
        assert_eq!(fmt_offset(330), "UTC+5:30");
        assert_eq!(fmt_offset(0), "UTC+0");
        // Todo fuso oferecido é aceito pelo sistema.
        for (_, off) in ZONES {
            assert!(Prefs::default().set("utc-offset", &off.to_string()).is_ok(), "{off}");
        }
        let (mut s, mut h) = (Settings::new(), H::new());
        let (w, hh) = s.size();
        let mut fonts = Fonts::new();
        for dark in [true, false] {
            h.prefs.borrow_mut().dark = dark;
            let theme = if dark { Theme::dark() } else { Theme::light() };
            for page in 0..4 {
                click(&mut s, &mut h, Settings::page_rect(page));
                let mut px = vec![0u8; (w * hh * 4) as usize];
                let mut cv = Canvas::new(&mut px, w, hh);
                s.draw(&mut cv, &mut fonts, &theme, &h);
                let distinct: std::collections::HashSet<[u8; 4]> = px.chunks_exact(4).map(|p| [p[0], p[1], p[2], p[3]]).collect();
                assert!(distinct.len() > 8, "página {page} tema {dark}");
            }
        }
    }
}
