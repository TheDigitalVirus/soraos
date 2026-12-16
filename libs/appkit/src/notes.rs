//! Notas: várias notas em `notas/nNNNN.txt` (pasta pessoal), lista à esquerda, editor à direita.
//! Salva sozinho (ao parar de digitar, ao trocar de nota e ao fechar).

use sora_ui::kit::{Align, Canvas, Fonts, Rect, Theme, Weight};

use crate::host::Host;
use crate::input::{Input, hid};
use crate::widgets::{ButtonStyle, TextArea, button, clamp_scroll, scroll_to_row};
use crate::{Flow, Window};

const W: i32 = 640;
const H: i32 = 440;
const SIDE: i32 = 200;
const ROW_H: i32 = 46;
const DIR: &str = "notas";
/// Espera sem digitar antes de salvar.
const AUTOSAVE_MS: u64 = 800;

struct Note {
    /// Nome do arquivo (`n0001.txt`, 8.3 como exige a pasta pessoal).
    file: String,
    text: String,
}

fn title_of(text: &str) -> String {
    text.lines().map(str::trim).find(|l| !l.is_empty()).map_or_else(|| "Nota vazia".to_string(), str::to_string)
}

fn file_for(n: u32) -> String {
    format!("n{n:04}.txt")
}

fn number_of(file: &str) -> Option<u32> {
    file.strip_prefix("n")?.strip_suffix(".txt")?.parse().ok()
}

pub struct Notes {
    notes: Vec<Note>,
    sel: usize,
    area: TextArea,
    dirty_since: Option<u64>,
    side_scroll: i32,
    hot: Option<usize>,
    /// Pedido de exclusão aguardando confirmação.
    confirm_delete: bool,
    error: Option<String>,
    /// Fontes próprias para medir texto nos eventos (o desenho recebe as do host).
    fonts: Fonts,
}

impl Default for Notes {
    fn default() -> Self {
        Self::new()
    }
}

impl Notes {
    pub fn new() -> Self {
        Self {
            notes: Vec::new(),
            sel: 0,
            area: TextArea::default(),
            dirty_since: None,
            side_scroll: 0,
            hot: None,
            confirm_delete: false,
            error: None,
            fonts: Fonts::new(),
        }
    }

    pub fn note_count(&self) -> usize {
        self.notes.len()
    }

    pub fn current_text(&self) -> String {
        self.area.text()
    }

    fn load(&mut self, host: &mut dyn Host) {
        let _ = host.mkdir(DIR);
        let mut files: Vec<String> = host
            .list(DIR)
            .unwrap_or_default()
            .into_iter()
            .filter(|e| !e.is_dir && number_of(&e.name).is_some())
            .map(|e| e.name)
            .collect();
        files.sort();
        for f in files {
            let text = host.read(&format!("{DIR}/{f}")).map(|b| String::from_utf8_lossy(&b).into_owned()).unwrap_or_default();
            self.notes.push(Note { file: f, text });
        }
        if self.notes.is_empty() {
            self.new_note(host);
        } else {
            // Mais recente (maior número) primeiro na lista: seleciona a última salva.
            self.sel = self.notes.len() - 1;
            self.area = TextArea::new(&self.notes[self.sel].text);
        }
        host.log(&format!("notas: {} nota(s)", self.notes.len()));
    }

    /// Grava o texto do editor na nota atual (se mudou).
    fn flush(&mut self, host: &mut dyn Host) {
        if self.dirty_since.take().is_none() {
            return;
        }
        let text = self.area.text();
        let Some(n) = self.notes.get_mut(self.sel) else { return };
        n.text = text.clone();
        match host.write(&format!("{DIR}/{}", n.file), text.as_bytes()) {
            Ok(()) => {
                self.error = None;
                host.log(&format!("notas: salvou {} ({})", n.file, title_of(&text)));
            }
            Err(e) => self.error = Some(format!("Não foi possível salvar: {e}")),
        }
    }

    fn new_note(&mut self, host: &mut dyn Host) {
        self.flush(host);
        let next = self.notes.iter().filter_map(|n| number_of(&n.file)).max().unwrap_or(0) + 1;
        let file = file_for(next);
        if let Err(e) = host.write(&format!("{DIR}/{file}"), b"") {
            self.error = Some(format!("Não foi possível criar: {e}"));
            return;
        }
        self.notes.push(Note { file, text: String::new() });
        self.sel = self.notes.len() - 1;
        self.area = TextArea::default();
        self.confirm_delete = false;
        self.scroll_list_to_sel();
    }

    fn select(&mut self, i: usize, host: &mut dyn Host) {
        if i >= self.notes.len() || i == self.sel {
            return;
        }
        self.flush(host);
        self.sel = i;
        self.area = TextArea::new(&self.notes[i].text);
        self.confirm_delete = false;
    }

    fn delete_current(&mut self, host: &mut dyn Host) {
        if self.notes.is_empty() {
            return;
        }
        let n = self.notes.remove(self.sel);
        self.dirty_since = None;
        match host.remove(&format!("{DIR}/{}", n.file)) {
            Ok(()) => host.log(&format!("notas: excluiu {}", n.file)),
            Err(e) => self.error = Some(format!("Não foi possível excluir: {e}")),
        }
        self.confirm_delete = false;
        if self.notes.is_empty() {
            self.new_note(host);
        } else {
            self.sel = self.sel.min(self.notes.len() - 1);
            self.area = TextArea::new(&self.notes[self.sel].text);
        }
    }

    fn list_rect() -> Rect {
        Rect::new(0, 56, SIDE, H - 56)
    }

    fn row_at(&self, x: i32, y: i32) -> Option<usize> {
        let l = Self::list_rect();
        if !l.contains(x, y) {
            return None;
        }
        // Lista da mais recente para a mais antiga.
        let k = ((y - l.y + self.side_scroll) / ROW_H) as usize;
        (k < self.notes.len()).then(|| self.notes.len() - 1 - k)
    }

    fn scroll_list_to_sel(&mut self) {
        let k = (self.notes.len() - 1 - self.sel) as i32;
        self.side_scroll = scroll_to_row(self.side_scroll, k, ROW_H, Self::list_rect().h);
    }

    fn new_btn() -> Rect {
        Rect::new(SIDE - 84, 12, 72, 32)
    }

    fn delete_btn() -> Rect {
        Rect::new(W - 112, 12, 100, 32)
    }

    fn area_rect() -> Rect {
        Rect::new(SIDE + 1, 56, W - SIDE - 1, H - 56)
    }
}

impl Window for Notes {
    fn title(&self) -> String {
        "Notas".into()
    }

    fn size(&self) -> (u32, u32) {
        (W as u32, H as u32)
    }

    fn tick_ms(&self) -> Option<u32> {
        Some(250)
    }

    fn start(&mut self, host: &mut dyn Host) {
        self.load(host);
    }

    fn tick(&mut self, host: &mut dyn Host) -> Flow {
        match self.dirty_since {
            Some(t) if host.monotonic_ms().saturating_sub(t) >= AUTOSAVE_MS => {
                self.flush(host);
                Flow::Redraw
            }
            _ => Flow::Idle,
        }
    }

    fn event(&mut self, ev: Input, host: &mut dyn Host) -> Flow {
        match ev {
            Input::Close => {
                self.flush(host);
                Flow::Quit
            }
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
                if Self::new_btn().contains(x, y) {
                    self.new_note(host);
                } else if Self::delete_btn().contains(x, y) {
                    if self.confirm_delete {
                        self.delete_current(host);
                    } else {
                        self.confirm_delete = true;
                    }
                } else if let Some(i) = self.row_at(x, y) {
                    self.select(i, host);
                } else if Self::area_rect().contains(x, y) {
                    let a = Self::area_rect();
                    self.area.click(&mut self.fonts, a.w - 24, x - a.x - 12, y - a.y - 8);
                    self.confirm_delete = false;
                } else {
                    return Flow::Idle;
                }
                Flow::Redraw
            }
            Input::Key { code, ctrl, alt, .. } => {
                if ctrl && !alt {
                    match code {
                        hid::N => self.new_note(host),
                        hid::S => self.flush(host),
                        _ => return Flow::Idle,
                    }
                    return Flow::Redraw;
                }
                if code == hid::ESC {
                    self.flush(host);
                    return Flow::Quit;
                }
                let a = Self::area_rect();
                let mut edited = false;
                let changed = self.area.key(&ev, &mut self.fonts, a.w - 24, &mut edited);
                if edited {
                    self.dirty_since = Some(host.monotonic_ms());
                    self.confirm_delete = false;
                }
                if changed { Flow::Redraw } else { Flow::Idle }
            }
            _ => Flow::Idle,
        }
    }

    fn draw(&mut self, cv: &mut Canvas, fonts: &mut Fonts, t: &Theme, _host: &dyn Host) {
        cv.fill_rect(cv.bounds(), t.surface);
        // Barra lateral.
        let side = Rect::new(0, 0, SIDE, H);
        cv.fill_rect(side, t.surface2);
        fonts.draw_in(cv, Rect::new(16, 12, 100, 32), Align::Left, Weight::SemiBold, 18.0, "Notas", t.text);
        button(cv, fonts, t, Self::new_btn(), "Nova", ButtonStyle::Accent, false, false);
        let l = Self::list_rect();
        let old = cv.set_clip(l);
        for (k, i) in (0..self.notes.len()).rev().enumerate() {
            let r = Rect::new(l.x + 6, l.y + k as i32 * ROW_H - self.side_scroll, SIDE - 12, ROW_H - 4);
            if r.bottom() < l.y || r.y > l.bottom() {
                continue;
            }
            if i == self.sel {
                cv.fill_rrect(r, 9, t.accent_bg);
            } else if self.hot == Some(i) {
                cv.fill_rrect(r, 9, t.surface3);
            }
            let text = if i == self.sel { self.area.text() } else { self.notes[i].text.clone() };
            let title = fonts.fit(Weight::SemiBold, 14.0, &title_of(&text), r.w - 20);
            fonts.draw_in(cv, Rect::new(r.x + 10, r.y + 4, r.w - 20, 20), Align::Left, Weight::SemiBold, 14.0, &title, if i == self.sel { t.accent } else { t.text });
            let n = text.chars().filter(|c| !c.is_whitespace()).count();
            fonts.draw_in(cv, Rect::new(r.x + 10, r.y + 22, r.w - 20, 16), Align::Left, Weight::Regular, 11.0, &format!("{n} caracteres"), t.dim);
        }
        cv.restore_clip(old);
        // Cabeçalho do editor.
        let status = match (&self.error, self.dirty_since.is_some()) {
            (Some(e), _) => e.clone(),
            (None, true) => "Salvando…".into(),
            (None, false) => "Salvo".into(),
        };
        let col = if self.error.is_some() { t.danger } else { t.dim };
        fonts.draw_in(cv, Rect::new(SIDE + 16, 12, 260, 32), Align::Left, Weight::Regular, 13.0, &status, col);
        let (label, style) = if self.confirm_delete { ("Confirmar?", ButtonStyle::Accent) } else { ("Excluir", ButtonStyle::Normal) };
        button(cv, fonts, t, Self::delete_btn(), label, style, false, false);
        cv.fill_rect(Rect::new(SIDE, 0, 1, H), t.border);
        cv.fill_rect(Rect::new(SIDE + 1, 55, W - SIDE - 1, 1), t.border);
        self.area.draw(cv, fonts, t, Self::area_rect(), true);
        let _ = clamp_scroll(0, 0, 0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::host::DirEntry;
    use std::cell::Cell;
    use std::collections::BTreeMap;

    #[derive(Default)]
    struct Fs {
        mono: Cell<u64>,
        files: BTreeMap<String, Vec<u8>>,
        logs: std::cell::RefCell<Vec<String>>,
        fail_write: bool,
    }
    impl Host for Fs {
        fn wall_secs(&self) -> u64 {
            0
        }
        fn monotonic_ms(&self) -> u64 {
            self.mono.get()
        }
        fn log(&self, m: &str) {
            self.logs.borrow_mut().push(m.into());
        }
        fn read(&self, p: &str) -> Result<Vec<u8>, String> {
            self.files.get(p).cloned().ok_or_else(|| "não existe".into())
        }
        fn write(&mut self, p: &str, d: &[u8]) -> Result<(), String> {
            if self.fail_write {
                return Err("disco cheio".into());
            }
            self.files.insert(p.into(), d.to_vec());
            Ok(())
        }
        fn list(&self, p: &str) -> Result<Vec<DirEntry>, String> {
            let pre = format!("{p}/");
            Ok(self
                .files
                .iter()
                .filter_map(|(k, v)| k.strip_prefix(&pre).map(|n| DirEntry { name: n.into(), is_dir: false, size: v.len() as u64 }))
                .collect())
        }
        fn mkdir(&mut self, _: &str) -> Result<(), String> {
            Ok(())
        }
        fn remove(&mut self, p: &str) -> Result<(), String> {
            self.files.remove(p).map(|_| ()).ok_or_else(|| "não existe".into())
        }
    }

    fn typ(n: &mut Notes, h: &mut Fs, s: &str) {
        for c in s.chars() {
            let code = if c == '\n' { hid::ENTER } else { 0x04 };
            n.event(Input::Key { code, ch: Some(c), shift: false, ctrl: false, alt: false }, h);
        }
    }

    fn ctrl(n: &mut Notes, h: &mut Fs, code: u32) {
        n.event(Input::Key { code, ch: None, shift: false, ctrl: true, alt: false }, h);
    }

    #[test]
    fn first_run_creates_note_and_autosaves() {
        let (mut n, mut h) = (Notes::new(), Fs::default());
        n.start(&mut h);
        assert_eq!(n.note_count(), 1);
        assert!(h.files.contains_key("notas/n0001.txt"));
        typ(&mut n, &mut h, "olá\nmundo");
        // Ainda não salvou (espera parar de digitar).
        assert_eq!(h.files["notas/n0001.txt"], b"");
        h.mono.set(500);
        assert_eq!(n.tick(&mut h), Flow::Idle);
        h.mono.set(1000);
        assert_eq!(n.tick(&mut h), Flow::Redraw);
        assert_eq!(h.files["notas/n0001.txt"], "olá\nmundo".as_bytes());
        assert!(h.logs.borrow().iter().any(|l| l == "notas: salvou n0001.txt (olá)"));
    }

    #[test]
    fn switch_flushes_and_reload_restores() {
        let (mut n, mut h) = (Notes::new(), Fs::default());
        n.start(&mut h);
        typ(&mut n, &mut h, "primeira");
        ctrl(&mut n, &mut h, hid::N); // salva a primeira e cria a segunda
        assert_eq!(n.note_count(), 2);
        assert_eq!(h.files["notas/n0001.txt"], b"primeira");
        typ(&mut n, &mut h, "segunda");
        n.event(Input::Close, &mut h);
        assert_eq!(h.files["notas/n0002.txt"], b"segunda");
        // Reabre: carrega as duas, seleciona a última.
        let mut n2 = Notes::new();
        n2.start(&mut h);
        assert_eq!(n2.note_count(), 2);
        assert_eq!(n2.current_text(), "segunda");
        let r = Notes::list_rect();
        // Lista é da mais recente para a mais antiga: linha 1 = primeira.
        n2.event(Input::PointerDown { x: r.x + 10, y: r.y + ROW_H + 5, button: 1 }, &mut h);
        assert_eq!(n2.current_text(), "primeira");
    }

    #[test]
    fn delete_needs_confirmation() {
        let (mut n, mut h) = (Notes::new(), Fs::default());
        n.start(&mut h);
        typ(&mut n, &mut h, "a");
        ctrl(&mut n, &mut h, hid::N);
        typ(&mut n, &mut h, "b");
        let d = Notes::delete_btn();
        n.event(Input::PointerDown { x: d.x + 5, y: d.y + 5, button: 1 }, &mut h);
        assert_eq!(n.note_count(), 2, "primeiro clique só pede confirmação");
        n.event(Input::PointerDown { x: d.x + 5, y: d.y + 5, button: 1 }, &mut h);
        assert_eq!(n.note_count(), 1);
        assert!(!h.files.contains_key("notas/n0002.txt"));
        assert_eq!(n.current_text(), "a");
    }

    #[test]
    fn write_failure_is_reported_not_lost() {
        let (mut n, mut h) = (Notes::new(), Fs::default());
        n.start(&mut h);
        h.fail_write = true;
        typ(&mut n, &mut h, "x");
        ctrl(&mut n, &mut h, hid::S);
        assert_eq!(n.error.as_deref(), Some("Não foi possível salvar: disco cheio"));
        assert_eq!(n.current_text(), "x", "o texto continua no editor");
    }

    #[test]
    fn draws() {
        let (mut n, mut h) = (Notes::new(), Fs::default());
        n.start(&mut h);
        typ(&mut n, &mut h, "teste de desenho");
        let (w, hh) = n.size();
        let mut px = vec![0u8; (w * hh * 4) as usize];
        let mut cv = Canvas::new(&mut px, w, hh);
        n.draw(&mut cv, &mut Fonts::new(), &Theme::dark(), &h);
        let distinct: std::collections::HashSet<[u8; 4]> = px.chunks_exact(4).map(|p| [p[0], p[1], p[2], p[3]]).collect();
        assert!(distinct.len() > 8);
    }
}
