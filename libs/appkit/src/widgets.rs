//! Peças de interface comuns: botão, campo de texto de uma linha e barra de rolagem.

use sora_ui::{Align, Canvas, Color, Fonts, Rect, Theme, Weight};

use crate::input::{Input, hid};

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum ButtonStyle {
    /// Botão comum.
    Normal,
    /// Destaque (cor de acento): ação principal.
    Accent,
    /// Sem fundo até o mouse passar.
    Ghost,
}

/// Botão com texto centralizado. `hot` = mouse em cima; `down` = apertado.
#[allow(clippy::too_many_arguments)]
pub fn button(
    cv: &mut Canvas,
    fonts: &mut Fonts,
    t: &Theme,
    r: Rect,
    label: &str,
    style: ButtonStyle,
    hot: bool,
    down: bool,
) {
    let (bg, fg) = match style {
        ButtonStyle::Normal => (if down { t.surface3 } else if hot { t.surface3.mix(t.surface2, 0.5) } else { t.surface2 }, t.text),
        ButtonStyle::Accent => {
            let a = if down { t.accent.mix(Color::rgb(0, 0, 0), 0.2) } else if hot { t.accent.mix(Color::rgb(255, 255, 255), 0.12) } else { t.accent };
            (a, t.on_accent)
        }
        ButtonStyle::Ghost => (if down { t.surface3 } else if hot { t.surface2 } else { Color::rgba(0, 0, 0, 0) }, t.text),
    };
    cv.fill_rrect(r, 9, bg);
    fonts.draw_in(cv, r, Align::Center, Weight::SemiBold, 15.0, label, fg);
}

/// Campo de texto de uma linha: texto, cursor e edição básica.
#[derive(Clone, Debug, Default)]
pub struct TextField {
    pub text: String,
    /// Posição do cursor em **caracteres**.
    pub cursor: usize,
}

impl TextField {
    pub fn new(text: &str) -> Self {
        Self { text: text.into(), cursor: text.chars().count() }
    }

    fn byte(&self, chars: usize) -> usize {
        self.text.char_indices().nth(chars).map_or(self.text.len(), |(i, _)| i)
    }

    pub fn insert(&mut self, c: char) {
        let at = self.byte(self.cursor);
        self.text.insert(at, c);
        self.cursor += 1;
    }

    pub fn backspace(&mut self) {
        if self.cursor > 0 {
            let at = self.byte(self.cursor - 1);
            self.text.remove(at);
            self.cursor -= 1;
        }
    }

    pub fn delete(&mut self) {
        if self.cursor < self.text.chars().count() {
            let at = self.byte(self.cursor);
            self.text.remove(at);
        }
    }

    pub fn clear(&mut self) {
        self.text.clear();
        self.cursor = 0;
    }

    /// Trata uma tecla. `true` se o campo mudou (texto ou cursor).
    pub fn key(&mut self, ev: &Input) -> bool {
        let Input::Key { code, ch, ctrl, alt, .. } = *ev else { return false };
        let len = self.text.chars().count();
        match code {
            hid::BACKSPACE => self.backspace(),
            hid::DELETE => self.delete(),
            hid::LEFT => self.cursor = self.cursor.saturating_sub(1),
            hid::RIGHT => self.cursor = (self.cursor + 1).min(len),
            hid::HOME => self.cursor = 0,
            hid::END => self.cursor = len,
            _ => match ch {
                Some(c) if !ctrl && !alt && !c.is_control() => self.insert(c),
                _ => return false,
            },
        }
        true
    }

    /// Desenha o campo em `r`; com `focused`, borda de destaque e cursor.
    pub fn draw(&self, cv: &mut Canvas, fonts: &mut Fonts, t: &Theme, r: Rect, focused: bool, placeholder: &str) {
        cv.fill_rrect(r, 8, if focused { t.accent } else { t.border });
        cv.fill_rrect(r.inset(1), 7, if t.dark { Color::hex(0x141a1a) } else { Color::hex(0xffffff) });
        let inner = Rect::new(r.x + 10, r.y, r.w - 20, r.h);
        if self.text.is_empty() {
            fonts.draw_in(cv, inner, Align::Left, Weight::Regular, 14.0, placeholder, t.dim);
        } else {
            let before: String = self.text.chars().take(self.cursor).collect();
            let cx = fonts.measure(Weight::Regular, 14.0, &before);
            // Rola para manter o cursor visível.
            let shift = (cx - (inner.w - 4)).max(0);
            let old = cv.set_clip(inner);
            let base = r.y + r.h / 2 + (14.0f32 * 0.365).round() as i32;
            fonts.draw(cv, Weight::Regular, 14.0, inner.x - shift, base, &self.text, t.text);
            cv.restore_clip(old);
        }
        if focused {
            let before: String = self.text.chars().take(self.cursor).collect();
            let cx = fonts.measure(Weight::Regular, 14.0, &before);
            let shift = (cx - (inner.w - 4)).max(0);
            cv.fill_rect(Rect::new(inner.x + cx - shift, r.y + 8, 2, r.h - 16), t.accent);
        }
    }
}

/// Barra de rolagem vertical à direita de `view`. `content` e `offset` em pixels.
pub fn scrollbar(cv: &mut Canvas, t: &Theme, view: Rect, content: i32, offset: i32) {
    if content <= view.h || view.h <= 0 {
        return;
    }
    let track = Rect::new(view.right() - 8, view.y + 2, 6, view.h - 4);
    let thumb_h = (track.h * view.h / content).max(24);
    let max_off = content - view.h;
    let y = track.y + (track.h - thumb_h) * offset.clamp(0, max_off) / max_off.max(1);
    cv.fill_rrect(Rect::new(track.x, y, track.w, thumb_h), 3, t.border.mix(t.dim, 0.5));
}

/// Mantém `offset` dentro de `[0, content - view]`.
pub fn clamp_scroll(offset: i32, content: i32, view: i32) -> i32 {
    offset.clamp(0, (content - view).max(0))
}

/// Garante que a linha `row` (altura `row_h`) apareça: devolve o novo `offset`.
pub fn scroll_to_row(offset: i32, row: i32, row_h: i32, view: i32) -> i32 {
    let top = row * row_h;
    if top < offset {
        top
    } else if top + row_h > offset + view {
        top + row_h - view
    } else {
        offset
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(code: u32, ch: Option<char>) -> Input {
        Input::Key { code, ch, shift: false, ctrl: false, alt: false }
    }

    #[test]
    fn text_field_edits() {
        let mut f = TextField::default();
        for c in "olá".chars() {
            assert!(f.key(&key(0x04, Some(c))));
        }
        assert_eq!((f.text.as_str(), f.cursor), ("olá", 3));
        f.key(&key(hid::LEFT, None));
        f.key(&key(hid::BACKSPACE, None));
        assert_eq!((f.text.as_str(), f.cursor), ("oá", 1));
        f.key(&key(hid::HOME, None));
        f.key(&key(0x05, Some('X')));
        assert_eq!(f.text, "Xoá");
        f.key(&key(hid::END, None));
        f.key(&key(hid::DELETE, None));
        assert_eq!(f.text, "Xoá");
        assert!(!f.key(&Input::Key { code: 0x04, ch: Some('a'), shift: false, ctrl: true, alt: false }));
    }

    #[test]
    fn scroll_helpers() {
        assert_eq!(clamp_scroll(500, 300, 100), 200);
        assert_eq!(clamp_scroll(-5, 300, 100), 0);
        assert_eq!(clamp_scroll(10, 50, 100), 0);
        assert_eq!(scroll_to_row(0, 10, 20, 100), 120);
        assert_eq!(scroll_to_row(150, 3, 20, 100), 60);
        assert_eq!(scroll_to_row(40, 3, 20, 100), 40);
    }
}

// --- Editor de várias linhas -------------------------------------------------------------

/// Uma linha visual: caracteres `[start, end)`; `nl` se termina num `\n` (que não faz parte dela).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct VLine {
    pub start: usize,
    pub end: usize,
    pub nl: bool,
}

pub const AREA_FONT: f32 = 14.0;
pub const AREA_LINE: i32 = 20;

/// Texto de várias linhas com quebra automática, cursor e rolagem vertical.
#[derive(Clone, Debug, Default)]
pub struct TextArea {
    chars: Vec<char>,
    /// Cursor, em caracteres.
    pub cursor: usize,
    /// Rolagem vertical, em pixels.
    pub scroll: i32,
    /// Coluna desejada (px) ao subir/descer.
    want_x: Option<i32>,
}

impl TextArea {
    pub fn new(text: &str) -> Self {
        let chars: Vec<char> = text.chars().collect();
        Self { cursor: chars.len(), chars, scroll: 0, want_x: None }
    }

    pub fn text(&self) -> String {
        self.chars.iter().collect()
    }

    pub fn len(&self) -> usize {
        self.chars.len()
    }

    pub fn is_empty(&self) -> bool {
        self.chars.is_empty()
    }

    /// Quebra o texto em linhas visuais de largura até `width` px.
    pub fn layout(&self, fonts: &mut Fonts, width: i32) -> Vec<VLine> {
        let mut out = Vec::new();
        let mut start = 0;
        let n = self.chars.len();
        loop {
            // Fim da linha lógica.
            let mut lend = start;
            while lend < n && self.chars[lend] != '\n' {
                lend += 1;
            }
            let mut s = start;
            loop {
                // Maior trecho de `s` que cabe; quebra no último espaço se houver.
                let mut e = s;
                let mut buf = String::new();
                while e < lend {
                    buf.push(self.chars[e]);
                    if e > s && fonts.measure(Weight::Regular, AREA_FONT, &buf) > width {
                        break;
                    }
                    e += 1;
                }
                if e < lend
                    && let Some(sp) = (s..e).rev().find(|i| self.chars[*i] == ' ')
                    && sp > s
                {
                    e = sp + 1;
                }
                if e >= lend {
                    out.push(VLine { start: s, end: lend, nl: lend < n });
                    break;
                }
                out.push(VLine { start: s, end: e, nl: false });
                s = e;
            }
            if lend >= n {
                break;
            }
            start = lend + 1;
        }
        out
    }

    fn line_of(lines: &[VLine], cursor: usize) -> usize {
        // Primeira linha cuja seguinte começa depois do cursor (ou a última).
        (0..lines.len())
            .find(|i| lines.get(i + 1).is_none_or(|next| cursor < next.start))
            .unwrap_or(0)
    }

    fn x_of(&self, fonts: &mut Fonts, l: &VLine, cursor: usize) -> i32 {
        let s: String = self.chars[l.start..cursor.clamp(l.start, l.end)].iter().collect();
        fonts.measure(Weight::Regular, AREA_FONT, &s)
    }

    /// Posição do cursor mais próxima de `x` px na linha visual `l`.
    fn col_at(&self, fonts: &mut Fonts, l: &VLine, x: i32) -> usize {
        let mut best = l.start;
        for c in l.start..=l.end {
            if self.x_of(fonts, l, c) <= x + 2 {
                best = c;
            } else {
                break;
            }
        }
        best
    }

    pub fn insert(&mut self, c: char) {
        self.chars.insert(self.cursor, c);
        self.cursor += 1;
        self.want_x = None;
    }

    pub fn backspace(&mut self) {
        if self.cursor > 0 {
            self.cursor -= 1;
            self.chars.remove(self.cursor);
        }
        self.want_x = None;
    }

    pub fn delete(&mut self) {
        if self.cursor < self.chars.len() {
            self.chars.remove(self.cursor);
        }
        self.want_x = None;
    }

    /// Trata uma tecla. `true` se algo mudou; `edited` diz se foi o texto (e não só o cursor).
    pub fn key(&mut self, ev: &Input, fonts: &mut Fonts, width: i32, edited: &mut bool) -> bool {
        let Input::Key { code, ch, ctrl, alt, .. } = *ev else { return false };
        let n = self.chars.len();
        match code {
            hid::BACKSPACE => {
                *edited |= self.cursor > 0;
                self.backspace();
            }
            hid::DELETE => {
                *edited |= self.cursor < n;
                self.delete();
            }
            hid::ENTER | hid::KEYPAD_ENTER => {
                self.insert('\n');
                *edited = true;
            }
            hid::LEFT => {
                self.cursor = self.cursor.saturating_sub(1);
                self.want_x = None;
            }
            hid::RIGHT => {
                self.cursor = (self.cursor + 1).min(n);
                self.want_x = None;
            }
            hid::HOME | hid::END | hid::UP | hid::DOWN | hid::PAGE_UP | hid::PAGE_DOWN => {
                let lines = self.layout(fonts, width);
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
                        let step: isize = match code {
                            hid::UP => -1,
                            hid::DOWN => 1,
                            hid::PAGE_UP => -8,
                            _ => 8,
                        };
                        let x = match self.want_x {
                            Some(x) => x,
                            None => {
                                let x = self.x_of(fonts, &l, self.cursor);
                                self.want_x = Some(x);
                                x
                            }
                        };
                        let j = (i as isize + step).clamp(0, lines.len() as isize - 1) as usize;
                        self.cursor = self.col_at(fonts, &lines[j], x);
                    }
                }
            }
            _ => match ch {
                Some(c) if !ctrl && !alt && !c.is_control() => {
                    self.insert(c);
                    *edited = true;
                }
                _ => return false,
            },
        }
        true
    }

    /// Move o cursor para o ponto `(x, y)` (relativo ao início da área de texto, já com a rolagem).
    pub fn click(&mut self, fonts: &mut Fonts, width: i32, x: i32, y: i32) {
        let lines = self.layout(fonts, width);
        let i = ((y + self.scroll) / AREA_LINE).clamp(0, lines.len() as i32 - 1) as usize;
        self.cursor = self.col_at(fonts, &lines[i], x);
        self.want_x = None;
    }

    pub fn wheel(&mut self, lines_delta: i32, fonts: &mut Fonts, width: i32, view_h: i32) {
        let total = self.layout(fonts, width).len() as i32 * AREA_LINE;
        self.scroll = clamp_scroll(self.scroll + lines_delta * AREA_LINE * 3, total, view_h);
    }

    /// Desenha em `r` (fundo, texto, cursor). Rola para manter o cursor à vista.
    pub fn draw(&mut self, cv: &mut Canvas, fonts: &mut Fonts, t: &Theme, r: Rect, focused: bool) {
        let width = r.w - 24;
        let lines = self.layout(fonts, width);
        let ci = Self::line_of(&lines, self.cursor) as i32;
        let view = r.h - 16;
        self.scroll = scroll_to_row(self.scroll, ci, AREA_LINE, view);
        self.scroll = clamp_scroll(self.scroll, lines.len() as i32 * AREA_LINE, view);
        let old = cv.set_clip(r);
        let ox = r.x + 12;
        let oy = r.y + 8 - self.scroll;
        for (i, l) in lines.iter().enumerate() {
            let y = oy + i as i32 * AREA_LINE;
            if y + AREA_LINE < r.y || y > r.bottom() {
                continue;
            }
            let s: String = self.chars[l.start..l.end].iter().collect();
            fonts.draw(cv, Weight::Regular, AREA_FONT, ox, y + 15, &s, t.text);
        }
        if focused {
            let l = lines[ci as usize];
            let x = ox + self.x_of(fonts, &l, self.cursor);
            cv.fill_rect(Rect::new(x, oy + ci * AREA_LINE + 2, 2, AREA_LINE - 3), t.accent);
        }
        cv.restore_clip(old);
        scrollbar(cv, t, r, lines.len() as i32 * AREA_LINE + 16, self.scroll);
    }
}

#[cfg(test)]
mod area_tests {
    use super::*;

    fn press(a: &mut TextArea, f: &mut Fonts, code: u32, ch: Option<char>) {
        let mut e = false;
        a.key(&Input::Key { code, ch, shift: false, ctrl: false, alt: false }, f, 200, &mut e);
    }

    #[test]
    fn wraps_and_navigates() {
        let mut f = Fonts::new();
        let mut a = TextArea::new("um dois\ntrês quatro cinco seis sete oito nove dez");
        let lines = a.layout(&mut f, 120);
        assert!(lines.len() >= 3, "{lines:?}");
        // Quebra de verdade: nenhuma linha visual passa da largura (exceto palavra gigante).
        for l in &lines {
            let s: String = a.chars[l.start..l.end].iter().collect();
            assert!(f.measure(Weight::Regular, AREA_FONT, s.trim_end()) <= 120, "{s:?}");
        }
        // Cobertura: as linhas cobrem todo o texto sem sobrepor.
        assert_eq!(lines[0], VLine { start: 0, end: 7, nl: true });
        assert_eq!(lines[1].start, 8);
        for w in lines.windows(2).skip(1) {
            assert_eq!(w[0].end, w[1].start);
        }
        assert_eq!(lines.last().unwrap().end, a.len());
        // Home/End/Up.
        a.cursor = 4;
        press(&mut a, &mut f, hid::END, None);
        assert_eq!(a.cursor, 7);
        press(&mut a, &mut f, hid::DOWN, None);
        assert!(a.cursor >= 8);
        press(&mut a, &mut f, hid::UP, None);
        assert!(a.cursor <= 7);
    }

    #[test]
    fn edits_text() {
        let mut f = Fonts::new();
        let mut a = TextArea::default();
        for c in "ab".chars() {
            press(&mut a, &mut f, 0x04, Some(c));
        }
        press(&mut a, &mut f, hid::ENTER, None);
        press(&mut a, &mut f, 0x06, Some('c'));
        assert_eq!(a.text(), "ab\nc");
        press(&mut a, &mut f, hid::BACKSPACE, None);
        press(&mut a, &mut f, hid::BACKSPACE, None);
        assert_eq!(a.text(), "ab");
        press(&mut a, &mut f, hid::HOME, None);
        press(&mut a, &mut f, hid::DELETE, None);
        assert_eq!(a.text(), "b");
        // Linha vazia no fim (texto termina com \n) tem uma linha visual própria para o cursor.
        let a = TextArea::new("x\n");
        assert_eq!(a.layout(&mut f, 100).len(), 2);
    }

    #[test]
    fn click_places_cursor() {
        let mut f = Fonts::new();
        let mut a = TextArea::new("abc\ndef");
        a.click(&mut f, 200, 0, AREA_LINE + 2);
        assert_eq!(a.cursor, 4);
        a.click(&mut f, 200, 500, 2);
        assert_eq!(a.cursor, 3);
    }
}

// --- Glifos desenhados à mão (a fonte de ícones não tem setas, mais, recarregar...) -------------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Glyph {
    Left,
    Right,
    Up,
    Down,
    Plus,
    Minus,
    Refresh,
    Dots,
    Check,
    Lock,
    Undo,
    Redo,
    Menu,
    NewFile,
    OpenFolder,
    Save,
}

/// Desenha `g` centralizado em `r` (traço de 1,8 px).
pub fn glyph(cv: &mut Canvas, g: Glyph, r: Rect, c: Color) {
    let (cx, cy) = (r.x as f32 + r.w as f32 / 2.0, r.y as f32 + r.h as f32 / 2.0);
    let s = (r.w.min(r.h) as f32 * 0.28).max(4.0);
    let w = 1.8;
    let ln = |cv: &mut Canvas, x0: f32, y0: f32, x1: f32, y1: f32| cv.line(cx + x0, cy + y0, cx + x1, cy + y1, w, c);
    match g {
        Glyph::Left => {
            ln(cv, s, 0.0, -s, 0.0);
            ln(cv, -s, 0.0, -s * 0.2, -s * 0.8);
            ln(cv, -s, 0.0, -s * 0.2, s * 0.8);
        }
        Glyph::Right => {
            ln(cv, -s, 0.0, s, 0.0);
            ln(cv, s, 0.0, s * 0.2, -s * 0.8);
            ln(cv, s, 0.0, s * 0.2, s * 0.8);
        }
        Glyph::Up => {
            ln(cv, 0.0, s, 0.0, -s);
            ln(cv, 0.0, -s, -s * 0.8, -s * 0.2);
            ln(cv, 0.0, -s, s * 0.8, -s * 0.2);
        }
        Glyph::Down => {
            ln(cv, 0.0, -s, 0.0, s);
            ln(cv, 0.0, s, -s * 0.8, s * 0.2);
            ln(cv, 0.0, s, s * 0.8, s * 0.2);
        }
        Glyph::Plus => {
            ln(cv, -s, 0.0, s, 0.0);
            ln(cv, 0.0, -s, 0.0, s);
        }
        Glyph::Minus => ln(cv, -s, 0.0, s, 0.0),
        Glyph::Refresh => {
            // Arco de ~300° com ponta de seta.
            let rad = s * 1.05;
            let mut prev: Option<(f32, f32)> = None;
            for i in 0..=14 {
                let a = (-60.0 + i as f32 * 21.0).to_radians();
                let p = (rad * a.cos(), rad * a.sin());
                if let Some(q) = prev {
                    ln(cv, q.0, q.1, p.0, p.1);
                }
                prev = Some(p);
            }
            let end = prev.unwrap_or((0.0, 0.0));
            ln(cv, end.0, end.1, end.0 + s * 0.2, end.1 - s * 0.7);
            ln(cv, end.0, end.1, end.0 + s * 0.8, end.1 + s * 0.2);
        }
        Glyph::Dots => {
            for dx in [-s, 0.0, s] {
                cv.fill_circle(cx + dx, cy, 1.7, c);
            }
        }
        Glyph::Check => {
            ln(cv, -s, 0.0, -s * 0.3, s * 0.7);
            ln(cv, -s * 0.3, s * 0.7, s, -s * 0.7);
        }
        Glyph::Lock => {
            cv.stroke_rrect(Rect::new(cx as i32 - 5, cy as i32 - 1, 10, 7), 2, 1, c);
            ln(cv, -3.0, -1.0, -3.0, -4.0);
            ln(cv, 3.0, -1.0, 3.0, -4.0);
            ln(cv, -3.0, -4.0, 3.0, -4.0);
        }
        Glyph::Undo | Glyph::Redo => {
            let k = if g == Glyph::Undo { 1.0 } else { -1.0 };
            ln(cv, -s * k, -s * 0.2, s * k * 0.6, -s * 0.2);
            ln(cv, s * k * 0.6, -s * 0.2, s * k, s * 0.5);
            ln(cv, -s * k, -s * 0.2, -s * k * 0.4, -s * 0.9);
            ln(cv, -s * k, -s * 0.2, -s * k * 0.4, s * 0.5);
        }
        Glyph::Menu => {
            for dy in [-s * 0.7, 0.0, s * 0.7] {
                ln(cv, -s, dy, s, dy);
            }
        }
        Glyph::NewFile => {
            cv.stroke_rrect(Rect::new(cx as i32 - 6, cy as i32 - 8, 12, 16), 2, 1, c);
        }
        Glyph::OpenFolder => {
            cv.stroke_rrect(Rect::new(cx as i32 - 8, cy as i32 - 5, 16, 11), 2, 1, c);
            ln(cv, -8.0, -5.0, -3.0, -5.0);
        }
        Glyph::Save => {
            ln(cv, 0.0, -s, 0.0, s * 0.5);
            ln(cv, 0.0, s * 0.5, -s * 0.6, -s * 0.1);
            ln(cv, 0.0, s * 0.5, s * 0.6, -s * 0.1);
            ln(cv, -s, s * 0.9, s, s * 0.9);
        }
    }
}

/// Botão quadrado só com ícone (barras de ferramentas). `enabled = false` escurece e ignora hover.
pub fn icon_button(cv: &mut Canvas, t: &Theme, r: Rect, g: Glyph, hot: bool, enabled: bool) {
    if hot && enabled {
        cv.fill_rrect(r, 8, t.surface3);
    }
    glyph(cv, g, r, if enabled { t.text } else { t.dim.mix(t.surface, 0.55) });
}

/// Item de menu suspenso: rótulo à esquerda, atalho à direita, marca opcional.
#[allow(clippy::too_many_arguments)]
pub fn menu_item(
    cv: &mut Canvas,
    fonts: &mut Fonts,
    t: &Theme,
    r: Rect,
    label: &str,
    shortcut: &str,
    checked: Option<bool>,
    hot: bool,
    enabled: bool,
) {
    if hot && enabled {
        cv.fill_rrect(r, 8, t.accent_bg);
    }
    let fg = if enabled { t.text } else { t.dim.mix(t.surface, 0.5) };
    if checked == Some(true) {
        glyph(cv, Glyph::Check, Rect::new(r.x + 6, r.y, 22, r.h), fg);
    }
    fonts.draw_in(cv, Rect::new(r.x + 34, r.y, r.w - 40, r.h), Align::Left, Weight::Regular, 14.0, label, fg);
    if !shortcut.is_empty() {
        fonts.draw_in(cv, Rect::new(r.x, r.y, r.w - 12, r.h), Align::Right, Weight::Regular, 12.0, shortcut, t.dim);
    }
}
