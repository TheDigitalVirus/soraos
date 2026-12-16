//! Editor de texto: barra de ferramentas, menu ≡, números de linha, quebra de linha, zoom,
//! desfazer/refazer, localizar/substituir, ir para a linha e barra de estado. Abre e grava na
//! pasta pessoal (`host.read/write`, caminhos relativos a ela).

use std::collections::HashMap;

use sora_ui::kit::{Align, Canvas, Color, Fonts, Icon, Rect, Theme, Weight};

use crate::host::Host;
use crate::input::{Input, hid};
use crate::widgets::{Glyph, TextField, clamp_scroll, icon_button, menu_item, scrollbar};
use crate::{Flow, Window};

const W: i32 = 800;
const H: i32 = 540;
const TOOL_H: i32 = 40;
const BAR_H: i32 = 42;
const STATUS_H: i32 = 26;
const BASE_FONT: f32 = 14.0;
const TAB: usize = 4;
const UNDO_MAX: usize = 200;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct VLine {
    start: usize,
    end: usize,
    /// Número (1-based) da linha lógica.
    ln: usize,
    /// Primeira linha visual da linha lógica.
    first: bool,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Mode {
    Open,
    SaveAs,
    Find,
    Replace,
    Goto,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Kind {
    Typing,
    Other,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Act {
    New,
    NewWindow,
    Open,
    Save,
    SaveAs,
    Revert,
    Undo,
    Redo,
    Find,
    Replace,
    Goto,
    Wrap,
    Numbers,
    ZoomIn,
    ZoomOut,
    ZoomReset,
}

const MENU: &[(Option<Act>, &str, &str)] = &[
    (Some(Act::New), "Novo", "Ctrl+N"),
    (Some(Act::NewWindow), "Nova janela", "Ctrl+Shift+N"),
    (Some(Act::Open), "Abrir…", "Ctrl+O"),
    (Some(Act::Save), "Salvar", "Ctrl+S"),
    (Some(Act::SaveAs), "Salvar como…", "Ctrl+Shift+S"),
    (Some(Act::Revert), "Reverter", ""),
    (None, "", ""),
    (Some(Act::Undo), "Desfazer", "Ctrl+Z"),
    (Some(Act::Redo), "Refazer", "Ctrl+Y"),
    (None, "", ""),
    (Some(Act::Find), "Localizar…", "Ctrl+F"),
    (Some(Act::Replace), "Substituir…", "Ctrl+H"),
    (Some(Act::Goto), "Ir para a linha…", "Ctrl+G"),
    (None, "", ""),
    (Some(Act::Wrap), "Quebra de linha", "Alt+Z"),
    (Some(Act::Numbers), "Números de linha", ""),
    (None, "", ""),
    (Some(Act::ZoomIn), "Aumentar zoom", "Ctrl+="),
    (Some(Act::ZoomOut), "Diminuir zoom", "Ctrl+-"),
    (Some(Act::ZoomReset), "Tamanho real", "Ctrl+0"),
];

pub struct Editor {
    chars: Vec<char>,
    cursor: usize,
    /// Trecho destacado (resultado da busca).
    sel: Option<(usize, usize)>,
    want_x: Option<i32>,
    path: Option<String>,
    crlf: bool,
    dirty: bool,
    undo: Vec<(Vec<char>, usize)>,
    redo: Vec<(Vec<char>, usize)>,
    last_kind: Kind,
    wrap: bool,
    numbers: bool,
    zoom: i32,
    scroll: i32,
    hscroll: i32,
    menu: bool,
    prompt: Option<(Mode, TextField, TextField, bool)>,
    discard_armed: bool,
    status: String,
    status_err: bool,
    mouse: (i32, i32),
    fonts: Fonts,
    cw: HashMap<char, i32>,
    version: u64,
    cache: Option<((u64, i32, bool, i32), Vec<VLine>)>,
}

impl Default for Editor {
    fn default() -> Self {
        Self::new()
    }
}

impl Editor {
    pub fn new() -> Self {
        Self {
            chars: Vec::new(),
            cursor: 0,
            sel: None,
            want_x: None,
            path: None,
            crlf: false,
            dirty: false,
            undo: Vec::new(),
            redo: Vec::new(),
            last_kind: Kind::Other,
            wrap: true,
            numbers: true,
            zoom: 100,
            scroll: 0,
            hscroll: 0,
            menu: false,
            prompt: None,
            discard_armed: false,
            status: String::new(),
            status_err: false,
            mouse: (-1, -1),
            fonts: Fonts::new(),
            cw: HashMap::new(),
            version: 0,
            cache: None,
        }
    }

    // --- texto e arquivo ----------------------------------------------------------------------

    pub fn text(&self) -> String {
        self.chars.iter().collect()
    }

    pub fn path(&self) -> Option<&str> {
        self.path.as_deref()
    }

    pub fn is_dirty(&self) -> bool {
        self.dirty
    }

    pub fn zoom(&self) -> i32 {
        self.zoom
    }

    pub fn set_text(&mut self, s: &str) {
        self.chars = s.chars().collect();
        self.cursor = 0;
        self.sel = None;
        self.undo.clear();
        self.redo.clear();
        self.dirty = false;
        self.version += 1;
    }

    fn say(&mut self, m: impl Into<String>, err: bool) {
        self.status = m.into();
        self.status_err = err;
    }

    fn touch(&mut self) {
        self.version += 1;
        self.dirty = true;
        self.sel = None;
        self.discard_armed = false;
    }

    /// Guarda o estado atual para desfazer; digitação seguida vira um passo só.
    fn snap(&mut self, kind: Kind) {
        if !(kind == Kind::Typing && self.last_kind == Kind::Typing && !self.undo.is_empty()) {
            self.undo.push((self.chars.clone(), self.cursor));
            if self.undo.len() > UNDO_MAX {
                self.undo.remove(0);
            }
        }
        self.redo.clear();
        self.last_kind = kind;
    }

    fn do_undo(&mut self) {
        if let Some((c, cur)) = self.undo.pop() {
            self.redo.push((std::mem::replace(&mut self.chars, c), self.cursor));
            self.cursor = cur.min(self.chars.len());
            self.last_kind = Kind::Other;
            self.touch();
        }
    }

    fn do_redo(&mut self) {
        if let Some((c, cur)) = self.redo.pop() {
            self.undo.push((std::mem::replace(&mut self.chars, c), self.cursor));
            self.cursor = cur.min(self.chars.len());
            self.last_kind = Kind::Other;
            self.touch();
        }
    }

    fn insert(&mut self, c: char) {
        self.snap(Kind::Typing);
        self.chars.insert(self.cursor, c);
        self.cursor += 1;
        self.want_x = None;
        self.touch();
    }

    fn insert_str(&mut self, s: &str) {
        self.snap(Kind::Other);
        for c in s.chars() {
            self.chars.insert(self.cursor, c);
            self.cursor += 1;
        }
        self.want_x = None;
        self.touch();
    }

    fn backspace(&mut self) {
        if self.cursor > 0 {
            self.snap(Kind::Other);
            self.cursor -= 1;
            self.chars.remove(self.cursor);
            self.touch();
        }
        self.want_x = None;
    }

    fn delete(&mut self) {
        if self.cursor < self.chars.len() {
            self.snap(Kind::Other);
            self.chars.remove(self.cursor);
            self.touch();
        }
        self.want_x = None;
    }

    fn load(&mut self, path: &str, host: &dyn Host) -> Result<(), String> {
        let data = host.read(path)?;
        let text = String::from_utf8_lossy(&data).into_owned();
        self.crlf = text.contains("\r\n");
        self.set_text(&text.replace("\r\n", "\n"));
        self.path = Some(path.to_string());
        host.log(&format!("editor: abriu {path} ({} bytes)", data.len()));
        Ok(())
    }

    fn save_to(&mut self, path: &str, host: &mut dyn Host) -> Result<(), String> {
        let mut text = self.text();
        if self.crlf {
            text = text.replace('\n', "\r\n");
        }
        host.write(path, text.as_bytes())?;
        host.log(&format!("editor: salvou {path} ({} bytes)", text.len()));
        self.path = Some(path.to_string());
        self.dirty = false;
        Ok(())
    }

    /// Descartar alterações exige repetir o comando (a primeira vez só avisa).
    fn can_discard(&mut self) -> bool {
        if !self.dirty || self.discard_armed {
            self.discard_armed = false;
            return true;
        }
        self.discard_armed = true;
        self.say("Há alterações não salvas. Repita o comando para descartá-las.", true);
        false
    }

    // --- geometria e layout --------------------------------------------------------------------

    fn font(&self) -> f32 {
        BASE_FONT * self.zoom as f32 / 100.0
    }

    fn line_h(&self) -> i32 {
        (self.font() * 1.5).round() as i32
    }

    fn charw(&mut self, c: char) -> i32 {
        if c == '\n' {
            return 0;
        }
        let size = self.font();
        *self.cw.entry(c).or_insert_with(|| self.fonts.measure(Weight::Regular, size, &c.to_string()))
    }

    fn span_w(&mut self, a: usize, b: usize) -> i32 {
        (a..b.min(self.chars.len())).map(|i| self.charw(self.chars[i])).sum()
    }

    fn gutter(&mut self, lines: usize) -> i32 {
        if !self.numbers {
            return 10;
        }
        let digits = lines.max(1).to_string().len() as i32;
        let zero = self.charw('0');
        digits * zero + 26
    }

    fn top(&self) -> i32 {
        TOOL_H + if self.prompt.is_some() { BAR_H } else { 0 }
    }

    fn text_rect(&mut self) -> Rect {
        let n = self.logical_lines();
        let g = self.gutter(n);
        let t = self.top();
        Rect::new(g, t, W - g, H - t - STATUS_H)
    }

    fn logical_lines(&self) -> usize {
        self.chars.iter().filter(|&&c| c == '\n').count() + 1
    }

    fn layout(&mut self) -> Vec<VLine> {
        let n = self.logical_lines();
        let g = self.gutter(n);
        let width = W - g - 16;
        let key = (self.version, width, self.wrap, self.zoom);
        if let Some((k, v)) = &self.cache
            && *k == key
        {
            return v.clone();
        }
        let total = self.chars.len();
        let mut out = Vec::new();
        let mut start = 0;
        let mut ln = 1;
        loop {
            let mut lend = start;
            while lend < total && self.chars[lend] != '\n' {
                lend += 1;
            }
            if !self.wrap {
                out.push(VLine { start, end: lend, ln, first: true });
            } else {
                let mut s = start;
                let mut first = true;
                loop {
                    let mut e = s;
                    let mut w = 0;
                    while e < lend {
                        let cw = self.charw(self.chars[e]);
                        if w + cw > width && e > s {
                            break;
                        }
                        w += cw;
                        e += 1;
                    }
                    if e < lend
                        && let Some(sp) = (s..e).rev().find(|&i| self.chars[i] == ' ')
                        && sp > s
                    {
                        e = sp + 1;
                    }
                    if e >= lend {
                        out.push(VLine { start: s, end: lend, ln, first });
                        break;
                    }
                    out.push(VLine { start: s, end: e, ln, first });
                    first = false;
                    s = e;
                }
            }
            if lend >= total {
                break;
            }
            start = lend + 1;
            ln += 1;
        }
        self.cache = Some((key, out.clone()));
        out
    }

    fn line_of(lines: &[VLine], cursor: usize) -> usize {
        (0..lines.len()).find(|&i| lines.get(i + 1).is_none_or(|n| cursor < n.start)).unwrap_or(0)
    }

    fn col_at(&mut self, l: VLine, x: i32) -> usize {
        let mut best = l.start;
        let mut acc = 0;
        for c in l.start..l.end {
            let w = self.charw(self.chars[c]);
            if acc + w / 2 > x {
                return best;
            }
            acc += w;
            best = c + 1;
        }
        best.min(l.end)
    }

    /// (linha, coluna) 1-based do cursor.
    pub fn position(&mut self) -> (usize, usize) {
        let before = &self.chars[..self.cursor.min(self.chars.len())];
        let ln = before.iter().filter(|&&c| c == '\n').count() + 1;
        let col = before.iter().rev().take_while(|&&c| c != '\n').count() + 1;
        (ln, col)
    }

    fn keep_visible(&mut self) {
        let lines = self.layout();
        let r = self.text_rect();
        let ci = Self::line_of(&lines, self.cursor) as i32;
        let lh = self.line_h();
        let (top, bottom) = (ci * lh, ci * lh + lh);
        if top < self.scroll {
            self.scroll = top;
        } else if bottom > self.scroll + r.h - 8 {
            self.scroll = bottom - r.h + 8;
        }
        self.scroll = clamp_scroll(self.scroll, lines.len() as i32 * lh + 8, r.h);
        if !self.wrap {
            let l = lines[ci as usize];
            let x = self.span_w(l.start, self.cursor);
            let view = r.w - 24;
            if x < self.hscroll {
                self.hscroll = x;
            } else if x > self.hscroll + view {
                self.hscroll = x - view;
            }
        } else {
            self.hscroll = 0;
        }
    }

    // --- comandos -----------------------------------------------------------------------------

    fn open_prompt(&mut self, mode: Mode) {
        let a = match mode {
            Mode::Open => TextField::default(),
            Mode::SaveAs => TextField::new(self.path.as_deref().unwrap_or("sem-titulo.txt")),
            Mode::Goto => TextField::default(),
            Mode::Find | Mode::Replace => {
                // Aproveita a palavra sob o destaque, se houver.
                let seed = self.sel.map(|(a, b)| self.chars[a..b].iter().collect::<String>()).unwrap_or_default();
                TextField::new(&seed)
            }
        };
        self.prompt = Some((mode, a, TextField::default(), false));
        self.menu = false;
    }

    fn run(&mut self, act: Act, host: &mut dyn Host) -> Flow {
        self.menu = false;
        match act {
            Act::New => {
                if self.can_discard() {
                    self.set_text("");
                    self.path = None;
                    self.crlf = false;
                    self.say("Novo documento", false);
                }
            }
            Act::NewWindow => match host.spawn("editor", &[]) {
                Ok(()) => self.say("Nova janela aberta", false),
                Err(e) => self.say(format!("Não foi possível abrir outra janela: {e}"), true),
            },
            Act::Open => self.open_prompt(Mode::Open),
            Act::Save => match self.path.clone() {
                Some(p) => match self.save_to(&p, host) {
                    Ok(()) => self.say(format!("Salvo: {p}"), false),
                    Err(e) => self.say(format!("Não foi possível salvar: {e}"), true),
                },
                None => self.open_prompt(Mode::SaveAs),
            },
            Act::SaveAs => self.open_prompt(Mode::SaveAs),
            Act::Revert => match self.path.clone() {
                Some(p) if self.can_discard() => match self.load(&p, host) {
                    Ok(()) => self.say("Arquivo recarregado do disco", false),
                    Err(e) => self.say(format!("Não foi possível reler: {e}"), true),
                },
                Some(_) => {}
                None => self.say("O documento ainda não foi salvo.", true),
            },
            Act::Undo => self.do_undo(),
            Act::Redo => self.do_redo(),
            Act::Find => self.open_prompt(Mode::Find),
            Act::Replace => self.open_prompt(Mode::Replace),
            Act::Goto => self.open_prompt(Mode::Goto),
            Act::Wrap => {
                self.wrap = !self.wrap;
                self.version += 1;
            }
            Act::Numbers => {
                self.numbers = !self.numbers;
                self.version += 1;
            }
            Act::ZoomIn => self.set_zoom(self.zoom + 10),
            Act::ZoomOut => self.set_zoom(self.zoom - 10),
            Act::ZoomReset => self.set_zoom(100),
        }
        self.keep_visible();
        Flow::Redraw
    }

    fn set_zoom(&mut self, z: i32) {
        let z = z.clamp(50, 300);
        if z != self.zoom {
            self.zoom = z;
            self.cw.clear();
            self.version += 1;
        }
    }

    /// Próxima ocorrência de `needle` a partir de `from` (com volta ao início), sem diferenciar
    /// maiúsculas.
    fn find_from(&self, needle: &str, from: usize) -> Option<(usize, usize)> {
        let nd: Vec<char> = needle.to_lowercase().chars().collect();
        if nd.is_empty() || nd.len() > self.chars.len() {
            return None;
        }
        let hay: Vec<char> = self.chars.iter().map(|c| c.to_lowercase().next().unwrap_or(*c)).collect();
        let last = hay.len() - nd.len();
        (from..=last).chain(0..from.min(last + 1)).find(|&i| hay[i..i + nd.len()] == nd[..]).map(|i| (i, i + nd.len()))
    }

    fn find_next(&mut self, needle: &str) -> bool {
        let from = self.sel.map_or(self.cursor, |(_, b)| b);
        match self.find_from(needle, from) {
            Some((a, b)) => {
                self.sel = Some((a, b));
                self.cursor = b;
                self.want_x = None;
                self.keep_visible();
                self.say(format!("Encontrado em {}", self.line_number(a)), false);
                true
            }
            None => {
                self.say(format!("Não encontrado: {needle}"), true);
                false
            }
        }
    }

    fn line_number(&self, at: usize) -> String {
        format!("linha {}", self.chars[..at].iter().filter(|&&c| c == '\n').count() + 1)
    }

    fn replace_one(&mut self, needle: &str, with: &str) {
        let hit = match self.sel {
            Some((a, b)) if self.chars[a..b].iter().collect::<String>().to_lowercase() == needle.to_lowercase() => Some((a, b)),
            _ => self.find_from(needle, self.cursor),
        };
        if let Some((a, b)) = hit {
            self.snap(Kind::Other);
            let new: Vec<char> = with.chars().collect();
            let n = new.len();
            self.chars.splice(a..b, new);
            self.cursor = a + n;
            self.touch();
            self.sel = None;
            self.find_next(needle);
        } else {
            self.say(format!("Não encontrado: {needle}"), true);
        }
    }

    fn replace_all(&mut self, needle: &str, with: &str) {
        let nd = needle.to_lowercase();
        if nd.is_empty() {
            return;
        }
        let mut count = 0;
        let mut from = 0;
        let mut snapped = false;
        while let Some((a, b)) = self.find_from(needle, from) {
            if a < from {
                break;
            }
            if !snapped {
                self.snap(Kind::Other);
                snapped = true;
            }
            let new: Vec<char> = with.chars().collect();
            from = a + new.len();
            self.chars.splice(a..b, new);
            count += 1;
        }
        if count > 0 {
            self.cursor = self.cursor.min(self.chars.len());
            self.touch();
        }
        self.say(if count == 1 { "1 substituição".to_string() } else { format!("{count} substituições") }, count == 0);
    }

    fn goto_line(&mut self, n: usize) {
        let mut line = 1;
        let mut at = 0;
        while line < n {
            match self.chars[at..].iter().position(|&c| c == '\n') {
                Some(p) => {
                    at += p + 1;
                    line += 1;
                }
                None => break,
            }
        }
        self.cursor = at;
        self.sel = None;
        self.want_x = None;
        self.keep_visible();
        self.say(format!("Linha {line}"), false);
    }

    fn finish_prompt(&mut self, host: &mut dyn Host, ctrl: bool) {
        let Some((mode, a, b, second)) = self.prompt.take() else { return };
        let text = a.text.trim().to_string();
        match mode {
            Mode::Open => {
                if text.is_empty() {
                    return;
                }
                if !self.can_discard() {
                    self.prompt = Some((mode, a, b, second));
                    return;
                }
                match self.load(&text, host) {
                    Ok(()) => self.say(format!("Aberto: {text}"), false),
                    Err(e) => {
                        self.say(format!("Não foi possível abrir: {e}"), true);
                        self.prompt = Some((mode, a, b, second));
                    }
                }
            }
            Mode::SaveAs => {
                if text.is_empty() {
                    return;
                }
                match self.save_to(&text, host) {
                    Ok(()) => self.say(format!("Salvo: {text}"), false),
                    Err(e) => {
                        self.say(format!("Não foi possível salvar: {e}"), true);
                        self.prompt = Some((mode, a, b, second));
                    }
                }
            }
            Mode::Goto => match text.parse::<usize>() {
                Ok(n) if n >= 1 => self.goto_line(n),
                _ => {
                    self.say("Digite um número de linha.", true);
                    self.prompt = Some((mode, a, b, second));
                }
            },
            Mode::Find => {
                self.find_next(&a.text);
                self.prompt = Some((mode, a, b, second));
            }
            Mode::Replace => {
                if ctrl {
                    self.replace_all(&a.text, &b.text);
                } else if second {
                    self.replace_one(&a.text, &b.text);
                } else {
                    self.find_next(&a.text);
                }
                self.prompt = Some((mode, a, b, second));
            }
        }
    }

    // --- retângulos da interface -----------------------------------------------------------------

    fn tb(slot: i32) -> Rect {
        Rect::new(6 + slot * 34, 4, 32, 32)
    }
    fn zoom_minus() -> Rect {
        Rect::new(W - 130, 4, 32, 32)
    }
    fn zoom_plus() -> Rect {
        Rect::new(W - 38, 4, 32, 32)
    }
    fn wrap_btn() -> Rect {
        Rect::new(6 + 9 * 34 + 6, 6, 66, 28)
    }
    fn menu_rect() -> Rect {
        Rect::new(6, TOOL_H - 2, 280, MENU.len() as i32 * 26 + 12)
    }
    fn menu_row(i: usize) -> Rect {
        let m = Self::menu_rect();
        let y: i32 = MENU[..i].iter().map(|(a, ..)| if a.is_some() { 26 } else { 10 }).sum();
        Rect::new(m.x + 6, m.y + 6 + y, m.w - 12, if MENU[i].0.is_some() { 26 } else { 10 })
    }
    fn menu_at(x: i32, y: i32) -> Option<Act> {
        (0..MENU.len()).find_map(|i| MENU[i].0.filter(|_| Self::menu_row(i).contains(x, y)))
    }
    fn toolbar_act(x: i32, y: i32) -> Option<Act> {
        const SLOTS: [(i32, Act); 7] = [(1, Act::New), (2, Act::Open), (3, Act::Save), (5, Act::Undo), (6, Act::Redo), (8, Act::Find), (9, Act::Wrap)];
        if Self::wrap_btn().contains(x, y) {
            return Some(Act::Wrap);
        }
        SLOTS.iter().find(|(s, a)| *a != Act::Wrap && Self::tb(*s).contains(x, y)).map(|(_, a)| *a)
    }
}

impl Window for Editor {
    fn title(&self) -> String {
        "Editor".into()
    }

    fn size(&self) -> (u32, u32) {
        (W as u32, H as u32)
    }

    fn start(&mut self, host: &mut dyn Host) {
        if let Some(p) = host.args().first().cloned() {
            match self.load(&p, host) {
                Ok(()) => self.say(format!("Aberto: {p}"), false),
                Err(e) => {
                    self.path = Some(p.clone());
                    self.say(format!("Não foi possível abrir {p}: {e}"), true);
                }
            }
        } else {
            host.log("editor: documento novo");
        }
    }

    fn event(&mut self, ev: Input, host: &mut dyn Host) -> Flow {
        match ev {
            Input::Close => {
                if self.can_discard() {
                    Flow::Quit
                } else {
                    Flow::Redraw
                }
            }
            Input::PointerMove { x, y } => {
                self.mouse = (x, y);
                Flow::Redraw
            }
            Input::PointerDown { x, y, button: 1 } => {
                if self.menu {
                    let act = Self::menu_at(x, y);
                    self.menu = false;
                    return match act {
                        Some(a) => self.run(a, host),
                        None => Flow::Redraw,
                    };
                }
                if Self::tb(0).contains(x, y) {
                    self.menu = true;
                    return Flow::Redraw;
                }
                if Self::zoom_minus().contains(x, y) {
                    return self.run(Act::ZoomOut, host);
                }
                if Self::zoom_plus().contains(x, y) {
                    return self.run(Act::ZoomIn, host);
                }
                if let Some(a) = Self::toolbar_act(x, y) {
                    return self.run(a, host);
                }
                if y >= TOOL_H && y < self.top() {
                    // Clique na barra de comando: escolhe o campo do substituir.
                    if let Some((Mode::Replace, _, _, second)) = &mut self.prompt {
                        *second = x > W / 2;
                    }
                    return Flow::Redraw;
                }
                let r = self.text_rect();
                if r.contains(x, y) {
                    let lines = self.layout();
                    let i = (((y - r.y + self.scroll) / self.line_h()).max(0) as usize).min(lines.len() - 1);
                    self.cursor = self.col_at(lines[i], x - r.x - 6 + self.hscroll);
                    self.sel = None;
                    self.want_x = None;
                    self.last_kind = Kind::Other;
                }
                Flow::Redraw
            }
            Input::Key { code, ch, shift, ctrl, alt } => {
                if self.menu && code == hid::ESC {
                    self.menu = false;
                    return Flow::Redraw;
                }
                if let Some((mode, a, b, second)) = &mut self.prompt {
                    match code {
                        hid::ESC => self.prompt = None,
                        hid::ENTER | hid::KEYPAD_ENTER => self.finish_prompt(host, ctrl),
                        hid::TAB if *mode == Mode::Replace => *second = !*second,
                        hid::F3 if *mode == Mode::Find || *mode == Mode::Replace => {
                            let n = a.text.clone();
                            self.find_next(&n);
                        }
                        _ if ctrl => {
                            if let Some(act) = Self::shortcut(code, shift, alt) {
                                return self.run(act, host);
                            }
                        }
                        _ => {
                            let f = if *mode == Mode::Replace && *second { b } else { a };
                            f.key(&ev);
                        }
                    }
                    self.keep_visible();
                    return Flow::Redraw;
                }
                if (ctrl || alt) && let Some(act) = Self::shortcut_alt(code, shift, ctrl, alt) {
                    return self.run(act, host);
                }
                if code == hid::F3 {
                    // Repete a última busca com a palavra destacada.
                    if let Some((a, b)) = self.sel {
                        let n: String = self.chars[a..b].iter().collect();
                        self.find_next(&n);
                    }
                    return Flow::Redraw;
                }
                self.menu = false;
                let lines = self.layout();
                let n = self.chars.len();
                match code {
                    hid::BACKSPACE => self.backspace(),
                    hid::DELETE => self.delete(),
                    hid::ENTER | hid::KEYPAD_ENTER => {
                        // Mantém o recuo da linha anterior.
                        let l = lines[Self::line_of(&lines, self.cursor)];
                        let indent: String = self.chars[l.start..l.end].iter().take_while(|c| **c == ' ').collect();
                        self.insert_str(&format!("\n{indent}"));
                    }
                    hid::TAB => self.insert_str(&" ".repeat(TAB)),
                    hid::LEFT => {
                        self.cursor = self.cursor.saturating_sub(1);
                        self.want_x = None;
                        self.sel = None;
                    }
                    hid::RIGHT => {
                        self.cursor = (self.cursor + 1).min(n);
                        self.want_x = None;
                        self.sel = None;
                    }
                    hid::HOME | hid::END | hid::UP | hid::DOWN | hid::PAGE_UP | hid::PAGE_DOWN => {
                        self.sel = None;
                        let i = Self::line_of(&lines, self.cursor);
                        let l = lines[i];
                        match code {
                            hid::HOME => {
                                self.cursor = l.start;
                                self.want_x = None;
                            }
                            hid::END => {
                                self.cursor = l.end;
                                self.want_x = None;
                            }
                            _ => {
                                let page = ((self.text_rect().h / self.line_h()) - 1).max(1) as isize;
                                let step: isize = match code {
                                    hid::UP => -1,
                                    hid::DOWN => 1,
                                    hid::PAGE_UP => -page,
                                    _ => page,
                                };
                                let x = match self.want_x {
                                    Some(x) => x,
                                    None => {
                                        let x = self.span_w(l.start, self.cursor);
                                        self.want_x = Some(x);
                                        x
                                    }
                                };
                                let j = (i as isize + step).clamp(0, lines.len() as isize - 1) as usize;
                                self.cursor = self.col_at(lines[j], x);
                            }
                        }
                    }
                    _ => match ch {
                        Some(c) if !ctrl && !alt && !c.is_control() => self.insert(c),
                        _ => return Flow::Idle,
                    },
                }
                self.keep_visible();
                Flow::Redraw
            }
            _ => Flow::Idle,
        }
    }

    fn draw(&mut self, cv: &mut Canvas, fonts: &mut Fonts, t: &Theme, _host: &dyn Host) {
        let (mx, my) = self.mouse;
        let lines = self.layout();
        cv.fill_rect(cv.bounds(), t.surface);

        // Barra de ferramentas.
        cv.fill_rect(Rect::new(0, 0, W, TOOL_H), t.surface2.mix(t.surface, 0.4));
        cv.fill_rect(Rect::new(0, TOOL_H - 1, W, 1), t.border);
        let hot = |r: Rect| r.contains(mx, my) && !self.menu;
        icon_button(cv, t, Self::tb(0), Glyph::Menu, hot(Self::tb(0)) || self.menu, true);
        icon_button(cv, t, Self::tb(1), Glyph::NewFile, hot(Self::tb(1)), true);
        icon_button(cv, t, Self::tb(2), Glyph::OpenFolder, hot(Self::tb(2)), true);
        icon_button(cv, t, Self::tb(3), Glyph::Save, hot(Self::tb(3)), true);
        icon_button(cv, t, Self::tb(5), Glyph::Undo, hot(Self::tb(5)), !self.undo.is_empty());
        icon_button(cv, t, Self::tb(6), Glyph::Redo, hot(Self::tb(6)), !self.redo.is_empty());
        if hot(Self::tb(8)) {
            cv.fill_rrect(Self::tb(8), 8, t.surface3);
        }
        Icon::Search.draw(cv, Self::tb(8).x + 7, Self::tb(8).y + 7, 18, 1.6, t.text);
        let wb = Self::wrap_btn();
        cv.fill_rrect(wb, 8, if self.wrap { t.accent_bg } else if hot(wb) { t.surface3 } else { t.surface2 });
        fonts.draw_in(cv, wb, Align::Center, Weight::SemiBold, 13.0, "Quebra", if self.wrap { t.accent } else { t.text });
        icon_button(cv, t, Self::zoom_minus(), Glyph::Minus, hot(Self::zoom_minus()), self.zoom > 50);
        icon_button(cv, t, Self::zoom_plus(), Glyph::Plus, hot(Self::zoom_plus()), self.zoom < 300);
        let zl = format!("{}%", self.zoom);
        fonts.draw_in(cv, Rect::new(W - 98, 4, 60, 32), Align::Center, Weight::Regular, 13.0, &zl, t.dim);
        let name = self.path.as_deref().unwrap_or("Sem título");
        let title = format!("{}{}", name, if self.dirty { " •" } else { "" });
        let title = fonts.fit(Weight::SemiBold, 13.0, &title, W - 130 - (Self::wrap_btn().right() + 16) - 12);
        fonts.draw_in(cv, Rect::new(Self::wrap_btn().right() + 16, 4, W - 130 - Self::wrap_btn().right() - 20, 32), Align::Left, Weight::SemiBold, 13.0, &title, t.dim);

        // Barra de comando (abrir/salvar/localizar/substituir/ir para).
        let top = self.top();
        if let Some((mode, a, b, second)) = &self.prompt {
            let bar = Rect::new(0, TOOL_H, W, BAR_H);
            cv.fill_rect(bar, t.surface2);
            cv.fill_rect(Rect::new(0, bar.bottom() - 1, W, 1), t.border);
            let (label, hint) = match mode {
                Mode::Open => ("Abrir", "caminho na pasta pessoal"),
                Mode::SaveAs => ("Salvar como", "caminho na pasta pessoal"),
                Mode::Find => ("Localizar", "Enter: próximo · Esc fecha"),
                Mode::Replace => ("Substituir", "Tab: campo · Enter: próximo/trocar · Ctrl+Enter: todos"),
                Mode::Goto => ("Ir para a linha", "número"),
            };
            fonts.draw_in(cv, Rect::new(12, bar.y, 110, BAR_H), Align::Left, Weight::SemiBold, 13.0, label, t.text);
            if *mode == Mode::Replace {
                a.draw(cv, fonts, t, Rect::new(124, bar.y + 6, 250, 30), !*second, "localizar");
                b.draw(cv, fonts, t, Rect::new(382, bar.y + 6, 250, 30), *second, "substituir por");
                fonts.draw_in(cv, Rect::new(640, bar.y, W - 646, BAR_H), Align::Left, Weight::Regular, 11.0, "Tab: campo", t.dim);
            } else {
                a.draw(cv, fonts, t, Rect::new(124, bar.y + 6, W - 124 - 220, 30), true, hint);
                fonts.draw_in(cv, Rect::new(W - 208, bar.y, 200, BAR_H), Align::Right, Weight::Regular, 11.0, hint, t.dim);
            }
        }

        // Área de texto.
        let r = self.text_rect();
        let lh = self.line_h();
        let size = self.font();
        let gutter_w = r.x;
        if self.numbers {
            cv.fill_rect(Rect::new(0, top, gutter_w, r.h), t.surface2.mix(t.surface, 0.55));
        }
        let old = cv.set_clip(Rect::new(0, top, W, r.h));
        let ci = Self::line_of(&lines, self.cursor);
        let base_off = lh / 2 + (size * 0.365).round() as i32;
        for (i, l) in lines.iter().enumerate() {
            let y = top + i as i32 * lh - self.scroll;
            if y + lh < top || y > top + r.h {
                continue;
            }
            if i == ci {
                cv.fill_rect(Rect::new(r.x, y, r.w, lh), t.surface2.mix(t.surface, 0.5));
            }
            if self.numbers && l.first {
                let s = l.ln.to_string();
                let w = fonts.measure(Weight::Regular, size, &s);
                fonts.draw(cv, Weight::Regular, size, gutter_w - 12 - w, y + base_off, &s, if i == ci { t.text } else { t.dim });
            }
            let x0 = r.x + 6 - self.hscroll;
            if let Some((a, b)) = self.sel {
                let (sa, sb) = (a.max(l.start), b.min(l.end));
                if sa < sb {
                    let xa = x0 + self.span_w(l.start, sa);
                    let xb = x0 + self.span_w(l.start, sb);
                    cv.fill_rect(Rect::new(xa, y + 1, xb - xa, lh - 2), t.accent.mix(t.surface, 0.55));
                }
            }
            let clip = cv.set_clip(Rect::new(r.x, top, r.w, r.h));
            let s: String = self.chars[l.start..l.end].iter().collect();
            fonts.draw(cv, Weight::Regular, size, x0, y + base_off, &s, t.text);
            if i == ci {
                let cx = x0 + self.span_w(l.start, self.cursor);
                cv.fill_rect(Rect::new(cx, y + 3, 2, lh - 6), t.accent);
            }
            cv.restore_clip(clip);
        }
        cv.restore_clip(old);
        scrollbar(cv, t, Rect::new(r.x, top, r.w, r.h), lines.len() as i32 * lh + 8, self.scroll);

        // Barra de estado.
        let sb = Rect::new(0, H - STATUS_H, W, STATUS_H);
        cv.fill_rect(sb, t.surface2);
        cv.fill_rect(Rect::new(0, sb.y, W, 1), t.border);
        let (ln, col) = self.position();
        let total = self.logical_lines();
        let right = format!("Ln {ln}, Col {col}   ·   {total} linhas   ·   UTF-8   ·   {}   ·   {}%", if self.crlf { "CRLF" } else { "LF" }, self.zoom);
        let rw = fonts.measure(Weight::Regular, 12.0, &right);
        fonts.draw_in(cv, Rect::new(W - rw - 14, sb.y, rw + 2, sb.h), Align::Left, Weight::Regular, 12.0, &right, t.dim);
        let msg = fonts.fit(Weight::Regular, 12.0, &self.status, W - rw - 48);
        fonts.draw_in(cv, Rect::new(12, sb.y, W - rw - 40, sb.h), Align::Left, Weight::Regular, 12.0, &msg, if self.status_err { t.danger } else { t.dim });

        // Menu ≡.
        if self.menu {
            let m = Self::menu_rect();
            cv.shadow(m, 12, 20, 8, Color::rgba(0, 0, 0, 130));
            cv.fill_rrect(m, 12, t.border);
            cv.fill_rrect(m.inset(1), 11, t.surface2);
            for (i, (act, label, short)) in MENU.iter().enumerate() {
                let rr = Self::menu_row(i);
                match act {
                    None => cv.fill_rect(Rect::new(rr.x + 8, rr.y + 5, rr.w - 16, 1), t.border),
                    Some(a) => {
                        let enabled = match a {
                            Act::Undo => !self.undo.is_empty(),
                            Act::Redo => !self.redo.is_empty(),
                            Act::Revert => self.path.is_some(),
                            _ => true,
                        };
                        let checked = match a {
                            Act::Wrap => Some(self.wrap),
                            Act::Numbers => Some(self.numbers),
                            _ => None,
                        };
                        menu_item(cv, fonts, t, rr, label, short, checked, rr.contains(mx, my), enabled);
                    }
                }
            }
        }
    }
}

impl Editor {
    /// Atalhos com Ctrl (também na barra de comando).
    fn shortcut(code: u32, shift: bool, alt: bool) -> Option<Act> {
        Self::shortcut_alt(code, shift, true, alt)
    }

    fn shortcut_alt(code: u32, shift: bool, ctrl: bool, alt: bool) -> Option<Act> {
        if alt && !ctrl {
            return (code == hid::Z).then_some(Act::Wrap);
        }
        if !ctrl {
            return None;
        }
        Some(match code {
            hid::N if shift => Act::NewWindow,
            hid::N => Act::New,
            hid::O => Act::Open,
            hid::S if shift => Act::SaveAs,
            hid::S => Act::Save,
            hid::Z if shift => Act::Redo,
            hid::Z => Act::Undo,
            hid::Y => Act::Redo,
            hid::F => Act::Find,
            hid::H => Act::Replace,
            hid::G => Act::Goto,
            hid::EQUAL => Act::ZoomIn,
            hid::MINUS => Act::ZoomOut,
            hid::K0 => Act::ZoomReset,
            _ => return None,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::host::DirEntry;
    use std::cell::RefCell;
    use std::collections::BTreeMap;

    #[derive(Default)]
    struct Mem {
        files: BTreeMap<String, Vec<u8>>,
        args: Vec<String>,
        spawned: Vec<String>,
        logs: RefCell<Vec<String>>,
    }
    impl Host for Mem {
        fn wall_secs(&self) -> u64 {
            0
        }
        fn monotonic_ms(&self) -> u64 {
            0
        }
        fn args(&self) -> Vec<String> {
            self.args.clone()
        }
        fn log(&self, m: &str) {
            self.logs.borrow_mut().push(m.into());
        }
        fn read(&self, p: &str) -> Result<Vec<u8>, String> {
            self.files.get(p).cloned().ok_or_else(|| format!("não existe: {p}"))
        }
        fn write(&mut self, p: &str, d: &[u8]) -> Result<(), String> {
            self.files.insert(p.into(), d.to_vec());
            Ok(())
        }
        fn list(&self, _: &str) -> Result<Vec<DirEntry>, String> {
            Ok(vec![])
        }
        fn spawn(&mut self, app: &str, _: &[String]) -> Result<(), String> {
            self.spawned.push(app.into());
            Ok(())
        }
    }

    fn k(e: &mut Editor, h: &mut Mem, code: u32, ch: Option<char>, ctrl: bool, shift: bool) {
        e.event(Input::Key { code, ch, shift, ctrl, alt: false }, h);
    }
    fn typed(e: &mut Editor, h: &mut Mem, s: &str) {
        for c in s.chars() {
            if c == '\n' {
                k(e, h, hid::ENTER, None, false, false);
            } else {
                k(e, h, 0x04, Some(c), false, false);
            }
        }
    }

    #[test]
    fn type_undo_redo_and_position() {
        let (mut e, mut h) = (Editor::new(), Mem::default());
        e.start(&mut h);
        typed(&mut e, &mut h, "ola\nmundo");
        assert_eq!(e.text(), "ola\nmundo");
        assert_eq!(e.position(), (2, 6));
        assert!(e.is_dirty());
        k(&mut e, &mut h, hid::Z, None, true, false);
        k(&mut e, &mut h, hid::Z, None, true, false);
        assert!(e.text().len() < 9, "desfazer volta passos agrupados");
        for _ in 0..5 {
            k(&mut e, &mut h, hid::Z, None, true, false);
        }
        assert_eq!(e.text(), "");
        k(&mut e, &mut h, hid::Y, None, true, false);
        assert!(!e.text().is_empty());
    }

    #[test]
    fn save_open_roundtrip_crlf_and_revert() {
        let (mut e, mut h) = (Editor::new(), Mem::default());
        h.files.insert("a.txt".into(), b"um\r\ndois\r\n".to_vec());
        h.args = vec!["a.txt".into()];
        e.start(&mut h);
        assert_eq!(e.text(), "um\ndois\n");
        assert!(e.crlf && !e.is_dirty());
        typed(&mut e, &mut h, "x");
        k(&mut e, &mut h, hid::S, None, true, false);
        assert_eq!(h.files["a.txt"], b"xum\r\ndois\r\n");
        assert!(!e.is_dirty());
        // Salvar como: sem caminho abre a barra; Enter grava.
        let mut e2 = Editor::new();
        typed(&mut e2, &mut h, "novo");
        k(&mut e2, &mut h, hid::S, None, true, false);
        assert!(e2.prompt.is_some());
        k(&mut e2, &mut h, hid::ENTER, None, false, false);
        assert_eq!(h.files["sem-titulo.txt"], b"novo");
        // Reverter relê do disco; com alterações, pede para repetir.
        typed(&mut e2, &mut h, "!");
        e2.run(Act::Revert, &mut h);
        assert!(e2.is_dirty() && e2.status_err);
        e2.run(Act::Revert, &mut h);
        assert_eq!(e2.text(), "novo");
        // Abrir inexistente: erro e a barra continua.
        e2.run(Act::Open, &mut h);
        typed(&mut e2, &mut h, "nada.txt");
        k(&mut e2, &mut h, hid::ENTER, None, false, false);
        assert!(e2.status_err && e2.prompt.is_some());
    }

    #[test]
    fn find_replace_goto() {
        let (mut e, mut h) = (Editor::new(), Mem::default());
        e.set_text("Gato e gato\nOutro GATO");
        e.run(Act::Find, &mut h);
        typed(&mut e, &mut h, "gato");
        k(&mut e, &mut h, hid::ENTER, None, false, false);
        assert_eq!(e.sel, Some((0, 4)));
        k(&mut e, &mut h, hid::ENTER, None, false, false);
        assert_eq!(e.sel, Some((7, 11)));
        k(&mut e, &mut h, hid::ENTER, None, false, false);
        assert_eq!(e.sel, Some((18, 22)));
        k(&mut e, &mut h, hid::ENTER, None, false, false);
        assert_eq!(e.sel, Some((0, 4)), "volta ao começo");
        k(&mut e, &mut h, hid::ESC, None, false, false);
        e.sel = None;
        e.run(Act::Replace, &mut h);
        typed(&mut e, &mut h, "gato");
        k(&mut e, &mut h, hid::TAB, None, false, false);
        typed(&mut e, &mut h, "cão");
        k(&mut e, &mut h, hid::ENTER, None, true, false);
        assert_eq!(e.text(), "cão e cão\nOutro cão");
        k(&mut e, &mut h, hid::ESC, None, false, false);
        k(&mut e, &mut h, hid::Z, None, true, false);
        assert_eq!(e.text(), "Gato e gato\nOutro GATO", "substituir tudo é um passo só");
        e.run(Act::Goto, &mut h);
        typed(&mut e, &mut h, "2");
        k(&mut e, &mut h, hid::ENTER, None, false, false);
        assert_eq!(e.position(), (2, 1));
    }

    #[test]
    fn zoom_wrap_navigation_and_close() {
        let (mut e, mut h) = (Editor::new(), Mem::default());
        e.set_text(&"palavra ".repeat(200));
        let wrapped = e.layout().len();
        assert!(wrapped > 3);
        e.run(Act::Wrap, &mut h);
        assert_eq!(e.layout().len(), 1);
        e.run(Act::Wrap, &mut h);
        e.run(Act::ZoomIn, &mut h);
        assert_eq!(e.zoom(), 110);
        assert!(e.layout().len() > wrapped);
        for _ in 0..40 {
            e.run(Act::ZoomOut, &mut h);
        }
        assert_eq!(e.zoom(), 50);
        e.run(Act::ZoomReset, &mut h);
        assert_eq!(e.zoom(), 100);
        k(&mut e, &mut h, hid::DOWN, None, false, false);
        assert!(e.cursor > 0);
        k(&mut e, &mut h, hid::UP, None, false, false);
        k(&mut e, &mut h, hid::HOME, None, false, false);
        assert_eq!(e.cursor, 0);
        // Fechar com alterações pede confirmação.
        typed(&mut e, &mut h, "x");
        assert_eq!(e.event(Input::Close, &mut h), Flow::Redraw);
        assert_eq!(e.event(Input::Close, &mut h), Flow::Quit);
        e.run(Act::NewWindow, &mut h);
        assert_eq!(h.spawned, ["editor"]);
    }

    #[test]
    fn draws_menu_prompt_and_long_text() {
        let (mut e, mut h) = (Editor::new(), Mem::default());
        e.set_text(&"linha de teste\n".repeat(80));
        e.menu = true;
        let (w, hh) = e.size();
        let mut px = vec![0u8; (w * hh * 4) as usize];
        let mut fonts = Fonts::new();
        for dark in [true, false] {
            let t = if dark { Theme::dark() } else { Theme::light() };
            let mut cv = Canvas::new(&mut px, w, hh);
            e.draw(&mut cv, &mut fonts, &t, &h);
        }
        e.menu = false;
        e.run(Act::Replace, &mut h);
        let mut cv = Canvas::new(&mut px, w, hh);
        e.draw(&mut cv, &mut fonts, &Theme::dark(), &h);
        let distinct: std::collections::HashSet<[u8; 4]> = px.chunks_exact(4).map(|p| [p[0], p[1], p[2], p[3]]).collect();
        assert!(distinct.len() > 8);
    }
}
