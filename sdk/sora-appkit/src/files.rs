//! Arquivos: navega pela pasta pessoal, cria pastas, exclui e abre arquivos no app certo
//! (imagens no Fotos, o resto no Editor).

use sora_ui::{Align, Canvas, Color, Fonts, Icon, Rect, Theme, Weight};

use crate::host::{DirEntry, Host};
use crate::input::{Input, hid};
use crate::widgets::{ButtonStyle, TextField, button, clamp_scroll, scroll_to_row, scrollbar};
use crate::{Flow, Window};

const W: i32 = 600;
const H: i32 = 440;
const TOP: i32 = 56;
const ROW_H: i32 = 32;
const STATUS_H: i32 = 28;
const DOUBLE_MS: u64 = 500;

/// Junta `dir` e `name` (`dir` vazio = raiz da pasta pessoal).
pub fn join(dir: &str, name: &str) -> String {
    if dir.is_empty() { name.to_string() } else { format!("{dir}/{name}") }
}

/// Pasta acima (`a/b` → `a`; raiz continua raiz).
pub fn parent(dir: &str) -> String {
    dir.rsplit_once('/').map_or_else(String::new, |(p, _)| p.to_string())
}

pub fn fmt_size(b: u64) -> String {
    const KIB: u64 = 1024;
    if b < KIB {
        format!("{b} B")
    } else if b < KIB * KIB {
        format!("{:.1} KB", b as f64 / KIB as f64)
    } else {
        format!("{:.1} MB", b as f64 / (KIB * KIB) as f64)
    }
}

/// Qual app abre o arquivo.
pub fn opener(name: &str) -> &'static str {
    match name.rsplit_once('.').map(|(_, e)| e) {
        Some("bmp" | "ppm" | "pbm" | "pgm") => "photos",
        _ => "edit",
    }
}

pub struct Files {
    dir: String,
    entries: Vec<DirEntry>,
    sel: usize,
    scroll: i32,
    hot: Option<usize>,
    last_click: Option<(usize, u64)>,
    /// Campo "nova pasta" aberto.
    new_dir: Option<TextField>,
    confirm_delete: bool,
    status: String,
    status_err: bool,
    fonts: Fonts,
}

impl Default for Files {
    fn default() -> Self {
        Self::new()
    }
}

impl Files {
    pub fn new() -> Self {
        Self {
            dir: String::new(),
            entries: Vec::new(),
            sel: 0,
            scroll: 0,
            hot: None,
            last_click: None,
            new_dir: None,
            confirm_delete: false,
            status: String::new(),
            status_err: false,
            fonts: Fonts::new(),
        }
    }

    pub fn dir(&self) -> &str {
        &self.dir
    }

    pub fn names(&self) -> Vec<&str> {
        self.entries.iter().map(|e| e.name.as_str()).collect()
    }

    fn say(&mut self, msg: impl Into<String>, err: bool) {
        self.status = msg.into();
        self.status_err = err;
    }

    fn reload(&mut self, host: &dyn Host) {
        match host.list(&self.dir) {
            Ok(mut v) => {
                v.sort_by(|a, b| b.is_dir.cmp(&a.is_dir).then_with(|| a.name.cmp(&b.name)));
                self.entries = v;
                self.sel = self.sel.min(self.entries.len().saturating_sub(1));
                let n = self.entries.len();
                self.say(if n == 1 { "1 item".to_string() } else { format!("{n} itens") }, false);
            }
            Err(e) => {
                self.entries.clear();
                self.say(format!("Não foi possível abrir a pasta: {e}"), true);
            }
        }
        self.confirm_delete = false;
        self.scroll = clamp_scroll(self.scroll, self.entries.len() as i32 * ROW_H, Self::list_rect().h);
    }

    fn go(&mut self, dir: String, host: &dyn Host) {
        self.dir = dir;
        self.sel = 0;
        self.scroll = 0;
        self.reload(host);
        host.log(&format!("arquivos: pasta /{} ({} itens)", self.dir, self.entries.len()));
    }

    fn open_selected(&mut self, host: &mut dyn Host) {
        let Some(e) = self.entries.get(self.sel).cloned() else { return };
        let path = join(&self.dir, &e.name);
        if e.is_dir {
            self.go(path, host);
        } else {
            let app = opener(&e.name);
            match host.spawn(app, std::slice::from_ref(&path)) {
                Ok(()) => {
                    host.log(&format!("arquivos: abriu {path} em {app}"));
                    self.say(format!("Aberto em {app}: {}", e.name), false);
                }
                Err(err) => self.say(format!("Não foi possível abrir: {err}"), true),
            }
        }
    }

    fn delete_selected(&mut self, host: &mut dyn Host) {
        let Some(e) = self.entries.get(self.sel).cloned() else { return };
        if !self.confirm_delete {
            self.confirm_delete = true;
            self.say(format!("Excluir “{}”? Aperte Excluir de novo para confirmar.", e.name), false);
            return;
        }
        let path = join(&self.dir, &e.name);
        match host.remove(&path) {
            Ok(()) => {
                host.log(&format!("arquivos: excluiu {path}"));
                self.reload(host);
                self.say(format!("Excluído: {}", e.name), false);
            }
            Err(err) => {
                self.confirm_delete = false;
                self.say(format!("Não foi possível excluir: {err}"), true);
            }
        }
    }

    fn create_dir(&mut self, host: &mut dyn Host) {
        let Some(f) = self.new_dir.take() else { return };
        let name = f.text.trim().to_string();
        if name.is_empty() {
            return;
        }
        let path = join(&self.dir, &name);
        match host.mkdir(&path) {
            Ok(()) => {
                host.log(&format!("arquivos: criou {path}"));
                self.reload(host);
                if let Some(i) = self.entries.iter().position(|e| e.name == name) {
                    self.sel = i;
                }
            }
            Err(e) => {
                self.say(format!("Não foi possível criar a pasta: {e}"), true);
                self.new_dir = Some(f);
            }
        }
    }

    fn list_rect() -> Rect {
        Rect::new(0, TOP, W, H - TOP - STATUS_H)
    }

    fn row_at(&self, x: i32, y: i32) -> Option<usize> {
        let l = Self::list_rect();
        if !l.contains(x, y) {
            return None;
        }
        let i = ((y - l.y + self.scroll) / ROW_H) as usize;
        (i < self.entries.len()).then_some(i)
    }

    fn up_btn() -> Rect {
        Rect::new(12, 12, 40, 32)
    }
    fn new_btn() -> Rect {
        Rect::new(W - 232, 12, 108, 32)
    }
    fn del_btn() -> Rect {
        Rect::new(W - 116, 12, 104, 32)
    }

    fn go_up(&mut self, host: &dyn Host) {
        if !self.dir.is_empty() {
            let from = self.dir.rsplit('/').next().unwrap_or("").to_string();
            let p = parent(&self.dir);
            self.go(p, host);
            if let Some(i) = self.entries.iter().position(|e| e.name == from) {
                self.sel = i;
            }
        }
    }

    fn keep_visible(&mut self) {
        self.scroll = scroll_to_row(self.scroll, self.sel as i32, ROW_H, Self::list_rect().h);
    }
}

impl Window for Files {
    fn title(&self) -> String {
        "Arquivos".into()
    }

    fn size(&self) -> (u32, u32) {
        (W as u32, H as u32)
    }

    fn start(&mut self, host: &mut dyn Host) {
        self.go(String::new(), host);
    }

    fn event(&mut self, ev: Input, host: &mut dyn Host) -> Flow {
        match ev {
            Input::Close => Flow::Quit,
            Input::PointerMove { x, y } => {
                let hot = self.row_at(x, y);
                if hot != self.hot {
                    self.hot = hot;
                    Flow::Redraw
                } else {
                    Flow::Idle
                }
            }
            Input::PointerDown { x, y, button: 1 } => {
                if Self::up_btn().contains(x, y) {
                    self.go_up(host);
                } else if Self::new_btn().contains(x, y) {
                    self.new_dir = Some(TextField::default());
                    self.confirm_delete = false;
                } else if Self::del_btn().contains(x, y) {
                    self.delete_selected(host);
                } else if let Some(i) = self.row_at(x, y) {
                    let now = host.monotonic_ms();
                    let double = self.last_click.is_some_and(|(r, t)| r == i && now.saturating_sub(t) <= DOUBLE_MS);
                    self.sel = i;
                    self.confirm_delete = false;
                    self.last_click = Some((i, now));
                    if double {
                        self.last_click = None;
                        self.open_selected(host);
                    }
                } else {
                    return Flow::Idle;
                }
                Flow::Redraw
            }
            Input::Key { code, ctrl, alt, .. } => {
                if let Some(f) = &mut self.new_dir {
                    match code {
                        hid::ESC => self.new_dir = None,
                        hid::ENTER | hid::KEYPAD_ENTER => self.create_dir(host),
                        _ => {
                            f.key(&ev);
                        }
                    }
                    return Flow::Redraw;
                }
                if ctrl && !alt {
                    if code == hid::N {
                        self.new_dir = Some(TextField::default());
                        return Flow::Redraw;
                    }
                    return Flow::Idle;
                }
                let n = self.entries.len();
                match code {
                    hid::ESC => return Flow::Quit,
                    hid::UP => self.sel = self.sel.saturating_sub(1),
                    hid::DOWN => self.sel = (self.sel + 1).min(n.saturating_sub(1)),
                    hid::HOME => self.sel = 0,
                    hid::END => self.sel = n.saturating_sub(1),
                    hid::PAGE_UP => self.sel = self.sel.saturating_sub(8),
                    hid::PAGE_DOWN => self.sel = (self.sel + 8).min(n.saturating_sub(1)),
                    hid::ENTER | hid::KEYPAD_ENTER => self.open_selected(host),
                    hid::BACKSPACE => self.go_up(host),
                    hid::DELETE => self.delete_selected(host),
                    hid::F5 => self.reload(host),
                    _ => return Flow::Idle,
                }
                self.confirm_delete = self.confirm_delete && matches!(code, hid::DELETE);
                self.keep_visible();
                Flow::Redraw
            }
            _ => Flow::Idle,
        }
    }

    fn draw(&mut self, cv: &mut Canvas, fonts: &mut Fonts, t: &Theme, _host: &dyn Host) {
        cv.fill_rect(cv.bounds(), t.surface);
        button(cv, fonts, t, Self::up_btn(), "↑", ButtonStyle::Normal, false, false);
        let path = format!("Início/{}", self.dir.replace('/', "/"));
        let path = fonts.fit(Weight::SemiBold, 15.0, path.trim_end_matches('/'), W - 12 - 40 - 16 - 232 - 12);
        fonts.draw_in(cv, Rect::new(64, 12, W - 64 - 240, 32), Align::Left, Weight::SemiBold, 15.0, &path, t.text);
        button(cv, fonts, t, Self::new_btn(), "Nova pasta", ButtonStyle::Normal, false, false);
        let del = if self.confirm_delete { ("Confirmar?", ButtonStyle::Accent) } else { ("Excluir", ButtonStyle::Normal) };
        button(cv, fonts, t, Self::del_btn(), del.0, del.1, false, false);
        cv.fill_rect(Rect::new(0, TOP - 1, W, 1), t.border);

        let l = Self::list_rect();
        let old = cv.set_clip(l);
        if self.entries.is_empty() {
            fonts.draw_in(cv, Rect::new(0, l.y + 40, W, 24), Align::Center, Weight::Regular, 15.0, "Pasta vazia", t.dim);
        }
        for (i, e) in self.entries.iter().enumerate() {
            let r = Rect::new(8, l.y + i as i32 * ROW_H - self.scroll, W - 16, ROW_H - 2);
            if r.bottom() < l.y || r.y > l.bottom() {
                continue;
            }
            if i == self.sel {
                cv.fill_rrect(r, 8, t.accent_bg);
            } else if self.hot == Some(i) {
                cv.fill_rrect(r, 8, t.surface2);
            }
            let icon = if e.is_dir { Icon::Folder } else { Icon::Document };
            let ic = if e.is_dir { t.accent } else { t.dim };
            icon.draw(cv, r.x + 10, r.y + 6, 18, 1.6, ic);
            let name = fonts.fit(Weight::Regular, 14.0, &e.name, r.w - 150);
            fonts.draw_in(cv, Rect::new(r.x + 38, r.y, r.w - 150, r.h), Align::Left, Weight::Regular, 14.0, &name, t.text);
            if !e.is_dir {
                fonts.draw_in(cv, Rect::new(r.x, r.y, r.w - 12, r.h), Align::Right, Weight::Regular, 13.0, &fmt_size(e.size), t.dim);
            }
        }
        // Campo “nova pasta” sobre a lista.
        if let Some(f) = &self.new_dir {
            let box_r = Rect::new(60, l.y + 16, W - 120, 72);
            cv.shadow(box_r, 12, 18, 6, Color::rgba(0, 0, 0, 120));
            cv.fill_rrect(box_r, 12, t.surface2);
            fonts.draw_in(cv, Rect::new(box_r.x + 14, box_r.y + 6, box_r.w - 28, 22), Align::Left, Weight::SemiBold, 13.0, "Nome da nova pasta (Enter cria, Esc cancela)", t.dim);
            f.draw(cv, fonts, t, Rect::new(box_r.x + 14, box_r.y + 30, box_r.w - 28, 32), true, "ex.: fotos");
        }
        cv.restore_clip(old);
        scrollbar(cv, t, l, self.entries.len() as i32 * ROW_H, self.scroll);
        let sb = Rect::new(0, H - STATUS_H, W, STATUS_H);
        cv.fill_rect(sb, t.surface2);
        let col = if self.status_err { t.danger } else { t.dim };
        let msg = fonts.fit(Weight::Regular, 12.0, &self.status, W - 24);
        fonts.draw_in(cv, Rect::new(12, sb.y, W - 24, sb.h), Align::Left, Weight::Regular, 12.0, &msg, col);
        let _ = &self.fonts;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::{Cell, RefCell};
    use std::collections::BTreeMap;

    /// Sistema de arquivos em memória: `None` = pasta.
    #[derive(Default)]
    struct Mem {
        mono: Cell<u64>,
        fs: BTreeMap<String, Option<Vec<u8>>>,
        spawned: Vec<(String, Vec<String>)>,
        logs: RefCell<Vec<String>>,
    }
    impl Host for Mem {
        fn wall_secs(&self) -> u64 {
            0
        }
        fn monotonic_ms(&self) -> u64 {
            self.mono.get()
        }
        fn log(&self, m: &str) {
            self.logs.borrow_mut().push(m.into());
        }
        fn list(&self, p: &str) -> Result<Vec<DirEntry>, String> {
            if !p.is_empty() && !matches!(self.fs.get(p), Some(None)) {
                return Err(format!("não existe: {p}"));
            }
            Ok(self
                .fs
                .iter()
                .filter_map(|(k, v)| {
                    let rest = if p.is_empty() { Some(k.as_str()) } else { k.strip_prefix(&format!("{p}/")) }?;
                    (!rest.contains('/')).then(|| DirEntry { name: rest.into(), is_dir: v.is_none(), size: v.as_ref().map_or(0, |d| d.len() as u64) })
                })
                .collect())
        }
        fn mkdir(&mut self, p: &str) -> Result<(), String> {
            if self.fs.contains_key(p) {
                return Err(format!("já existe: {p}"));
            }
            self.fs.insert(p.into(), None);
            Ok(())
        }
        fn remove(&mut self, p: &str) -> Result<(), String> {
            self.fs.remove(p).map(|_| ()).ok_or_else(|| "não existe".into())
        }
        fn spawn(&mut self, app: &str, args: &[String]) -> Result<(), String> {
            self.spawned.push((app.into(), args.to_vec()));
            Ok(())
        }
    }

    fn sample() -> Mem {
        let mut m = Mem::default();
        m.fs.insert("docs".into(), None);
        m.fs.insert("docs/a.txt".into(), Some(b"abc".to_vec()));
        m.fs.insert("foto.bmp".into(), Some(vec![0; 2048]));
        m.fs.insert("zeta.txt".into(), Some(vec![]));
        m
    }

    fn key(f: &mut Files, h: &mut Mem, code: u32) {
        f.event(Input::Key { code, ch: None, shift: false, ctrl: false, alt: false }, h);
    }

    #[test]
    fn helpers() {
        assert_eq!(join("", "a"), "a");
        assert_eq!(join("a/b", "c"), "a/b/c");
        assert_eq!(parent("a/b"), "a");
        assert_eq!(parent("a"), "");
        assert_eq!(parent(""), "");
        assert_eq!(fmt_size(10), "10 B");
        assert_eq!(fmt_size(1536), "1.5 KB");
        assert_eq!(fmt_size(3 * 1024 * 1024), "3.0 MB");
        assert_eq!(opener("x.bmp"), "photos");
        assert_eq!(opener("x.txt"), "edit");
        assert_eq!(opener("semext"), "edit");
    }

    #[test]
    fn browse_open_and_up() {
        let (mut f, mut h) = (Files::new(), sample());
        f.start(&mut h);
        assert_eq!(f.names(), ["docs", "foto.bmp", "zeta.txt"], "pastas primeiro, depois por nome");
        key(&mut f, &mut h, hid::ENTER); // entra em docs
        assert_eq!((f.dir(), f.names()), ("docs", vec!["a.txt"]));
        key(&mut f, &mut h, hid::ENTER); // abre a.txt
        assert_eq!(h.spawned, [("edit".to_string(), vec!["docs/a.txt".to_string()])]);
        key(&mut f, &mut h, hid::BACKSPACE);
        assert_eq!(f.dir(), "");
        assert_eq!(f.sel, 0, "volta com a pasta de onde veio selecionada");
        key(&mut f, &mut h, hid::DOWN);
        key(&mut f, &mut h, hid::ENTER);
        assert_eq!(h.spawned[1], ("photos".to_string(), vec!["foto.bmp".to_string()]));
    }

    #[test]
    fn double_click_opens_single_selects() {
        let (mut f, mut h) = (Files::new(), sample());
        f.start(&mut h);
        let r = Files::list_rect();
        let (x, y) = (r.x + 50, r.y + 2);
        f.event(Input::PointerDown { x, y, button: 1 }, &mut h);
        assert_eq!(f.dir(), "");
        h.mono.set(200);
        f.event(Input::PointerDown { x, y, button: 1 }, &mut h);
        assert_eq!(f.dir(), "docs");
        // Dois cliques lentos não abrem.
        let (mut f, mut h) = (Files::new(), sample());
        f.start(&mut h);
        f.event(Input::PointerDown { x, y, button: 1 }, &mut h);
        h.mono.set(2000);
        f.event(Input::PointerDown { x, y, button: 1 }, &mut h);
        assert_eq!(f.dir(), "");
    }

    #[test]
    fn create_folder_and_delete_with_confirmation() {
        let (mut f, mut h) = (Files::new(), sample());
        f.start(&mut h);
        f.event(Input::PointerDown { x: Files::new_btn().x + 3, y: Files::new_btn().y + 3, button: 1 }, &mut h);
        for c in "fotos".chars() {
            f.event(Input::Key { code: 0x09, ch: Some(c), shift: false, ctrl: false, alt: false }, &mut h);
        }
        key(&mut f, &mut h, hid::ENTER);
        assert!(h.fs.contains_key("fotos"));
        assert_eq!(f.names()[f.sel], "fotos", "a pasta nova fica selecionada");
        // Nome repetido: erro e o campo continua aberto.
        f.event(Input::Key { code: 0, ch: None, shift: false, ctrl: true, alt: false }, &mut h);
        f.event(Input::Key { code: hid::N, ch: None, shift: false, ctrl: true, alt: false }, &mut h);
        for c in "fotos".chars() {
            f.event(Input::Key { code: 0x09, ch: Some(c), shift: false, ctrl: false, alt: false }, &mut h);
        }
        key(&mut f, &mut h, hid::ENTER);
        assert!(f.status_err && f.new_dir.is_some());
        key(&mut f, &mut h, hid::ESC);
        assert!(f.new_dir.is_none());
        // Exclusão: precisa de duas vezes.
        let i = f.names().iter().position(|n| *n == "zeta.txt").unwrap();
        f.sel = i;
        key(&mut f, &mut h, hid::DELETE);
        assert!(h.fs.contains_key("zeta.txt"));
        key(&mut f, &mut h, hid::DELETE);
        assert!(!h.fs.contains_key("zeta.txt"));
        // Mexer na seleção cancela a confirmação.
        f.sel = 0;
        key(&mut f, &mut h, hid::DELETE);
        key(&mut f, &mut h, hid::DOWN);
        key(&mut f, &mut h, hid::DELETE);
        assert!(h.fs.contains_key("foto.bmp"));
    }

    #[test]
    fn draws_with_prompt_and_empty() {
        let mut h = sample();
        let mut f = Files::new();
        f.start(&mut h);
        f.new_dir = Some(TextField::new("abc"));
        let (w, hh) = f.size();
        let mut px = vec![0u8; (w * hh * 4) as usize];
        let mut cv = Canvas::new(&mut px, w, hh);
        f.draw(&mut cv, &mut Fonts::new(), &Theme::dark(), &h);
        let distinct: std::collections::HashSet<[u8; 4]> = px.chunks_exact(4).map(|p| [p[0], p[1], p[2], p[3]]).collect();
        assert!(distinct.len() > 8);
        // Pasta inexistente vira mensagem de erro, não pânico.
        f.go("nada".into(), &h);
        assert!(f.status_err && f.entries.is_empty());
    }
}
