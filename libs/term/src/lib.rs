//! `sora-term` — grade de terminal com histórico e interpretador ANSI.
//!
//! Recebe bytes (UTF-8) da saída de um programa e mantém a tela: células com caractere e atributos,
//! cursor, rolagem com histórico (`scrollback`) e visão rolada pelo usuário. Entende o conjunto que
//! os programas do SORAOS usam: `\n` (vale como CR+LF, como numa saída `onlcr`), `\r`, `\b`, `\t`,
//! `ESC[` com `A B C D E F G H f J K d m s u h l` (inclui cores 16/256 e `?25`), e ignora o resto
//! (OSC, charset, sequências desconhecidas) sem imprimir lixo.
#![no_std]

extern crate alloc;

use alloc::collections::VecDeque;
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;

/// Cor "padrão" do terminal (fundo ou texto), em [`Attr::fg`]/[`Attr::bg`].
pub const DEFAULT_COLOR: u8 = 255;

/// Atributos de uma célula. Cores são índices da paleta xterm de 256 (0–15 as básicas).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Attr {
    pub fg: u8,
    pub bg: u8,
    pub bold: bool,
    pub underline: bool,
    pub inverse: bool,
}

impl Attr {
    pub const DEFAULT: Attr = Attr { fg: DEFAULT_COLOR, bg: DEFAULT_COLOR, bold: false, underline: false, inverse: false };
}

impl Default for Attr {
    fn default() -> Self {
        Self::DEFAULT
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Cell {
    pub ch: char,
    pub attr: Attr,
}

impl Cell {
    pub const BLANK: Cell = Cell { ch: ' ', attr: Attr::DEFAULT };
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum State {
    Ground,
    Esc,
    Csi,
    /// OSC/DCS: ignora até BEL ou ESC `\`.
    Str,
    StrEsc,
    /// `ESC (` etc.: ignora um byte.
    Skip1,
}

/// Maior número de parâmetros de uma sequência CSI.
const MAX_PARAMS: usize = 16;

pub struct Term {
    cols: usize,
    rows: usize,
    cells: Vec<Cell>,
    scrollback: VecDeque<Vec<Cell>>,
    max_scrollback: usize,
    cx: usize,
    cy: usize,
    /// O cursor está além da última coluna e a próxima letra quebra a linha.
    wrap_pending: bool,
    attr: Attr,
    saved: (usize, usize),
    cursor_visible: bool,
    /// Linhas rolada para cima pelo usuário (0 = acompanhando o fim).
    view_up: usize,
    state: State,
    params: Vec<u32>,
    cur: Option<u32>,
    private: bool,
    utf8: [u8; 4],
    utf8_have: usize,
    utf8_need: usize,
}

impl Term {
    pub fn new(cols: usize, rows: usize, max_scrollback: usize) -> Self {
        let (cols, rows) = (cols.max(1), rows.max(1));
        Self {
            cols,
            rows,
            cells: vec![Cell::BLANK; cols * rows],
            scrollback: VecDeque::new(),
            max_scrollback,
            cx: 0,
            cy: 0,
            wrap_pending: false,
            attr: Attr::DEFAULT,
            saved: (0, 0),
            cursor_visible: true,
            view_up: 0,
            state: State::Ground,
            params: Vec::new(),
            cur: None,
            private: false,
            utf8: [0; 4],
            utf8_have: 0,
            utf8_need: 0,
        }
    }

    pub fn cols(&self) -> usize {
        self.cols
    }

    pub fn rows(&self) -> usize {
        self.rows
    }

    /// Posição do cursor (coluna, linha) na tela viva.
    pub fn cursor(&self) -> (usize, usize) {
        (self.cx, self.cy)
    }

    pub fn cursor_visible(&self) -> bool {
        self.cursor_visible
    }

    /// Linhas guardadas no histórico.
    pub fn history_len(&self) -> usize {
        self.scrollback.len()
    }

    /// Quantas linhas acima do fim a visão está.
    pub fn view_offset(&self) -> usize {
        self.view_up
    }

    /// Rola a visão: `lines > 0` para cima (histórico), `< 0` para baixo.
    pub fn scroll_view(&mut self, lines: isize) {
        let max = self.scrollback.len() as isize;
        self.view_up = (self.view_up as isize + lines).clamp(0, max) as usize;
    }

    pub fn scroll_to_bottom(&mut self) {
        self.view_up = 0;
    }

    /// Linha `row` (0 = topo) do que o usuário vê, já com a rolagem aplicada.
    pub fn view_row(&self, row: usize) -> &[Cell] {
        let total = self.scrollback.len() + self.rows;
        let k = total - self.rows - self.view_up + row.min(self.rows - 1);
        if k < self.scrollback.len() {
            &self.scrollback[k]
        } else {
            let r = k - self.scrollback.len();
            &self.cells[r * self.cols..(r + 1) * self.cols]
        }
    }

    /// Texto da linha visível `row`, sem os espaços do fim.
    pub fn row_text(&self, row: usize) -> String {
        let s: String = self.view_row(row).iter().map(|c| c.ch).collect();
        String::from(s.trim_end())
    }

    /// Todas as linhas da tela viva como texto (sem espaços no fim).
    pub fn screen_text(&self) -> Vec<String> {
        (0..self.rows)
            .map(|r| {
                let s: String = self.cells[r * self.cols..(r + 1) * self.cols].iter().map(|c| c.ch).collect();
                String::from(s.trim_end())
            })
            .collect()
    }

    /// Muda o tamanho da grade, mantendo o canto superior esquerdo (sem reflow). Se a grade perde
    /// linhas e o cursor ficaria fora dela, as linhas do topo vão para o histórico e o cursor
    /// continua na tela.
    pub fn resize(&mut self, cols: usize, rows: usize) {
        let (cols, rows) = (cols.max(1), rows.max(1));
        let top = (self.cy + 1).saturating_sub(rows).min(self.rows);
        if self.max_scrollback > 0 {
            for r in 0..top {
                if self.scrollback.len() == self.max_scrollback {
                    self.scrollback.pop_front();
                }
                self.scrollback.push_back(self.cells[r * self.cols..(r + 1) * self.cols].to_vec());
            }
        }
        let mut cells = vec![Cell::BLANK; cols * rows];
        for r in top..self.rows {
            if r - top >= rows {
                break;
            }
            for c in 0..cols.min(self.cols) {
                cells[(r - top) * cols + c] = self.cells[r * self.cols + c];
            }
        }
        self.cells = cells;
        self.cols = cols;
        self.rows = rows;
        self.cx = self.cx.min(cols - 1);
        self.cy = (self.cy - top).min(rows - 1);
        self.wrap_pending = false;
        self.view_up = self.view_up.min(self.scrollback.len());
    }

    /// Apaga tudo, inclusive o histórico, e volta aos atributos padrão.
    pub fn reset(&mut self) {
        self.cells.fill(Cell::BLANK);
        self.scrollback.clear();
        self.cx = 0;
        self.cy = 0;
        self.wrap_pending = false;
        self.attr = Attr::DEFAULT;
        self.cursor_visible = true;
        self.view_up = 0;
        self.state = State::Ground;
    }

    /// Entrega bytes da saída do programa.
    pub fn feed(&mut self, bytes: &[u8]) {
        for &b in bytes {
            self.byte(b);
        }
    }

    fn byte(&mut self, b: u8) {
        match self.state {
            State::Ground => self.ground(b),
            State::Esc => self.esc(b),
            State::Csi => self.csi(b),
            State::Skip1 => self.state = State::Ground,
            State::Str => match b {
                0x07 => self.state = State::Ground,
                0x1B => self.state = State::StrEsc,
                _ => {}
            },
            State::StrEsc => self.state = if b == b'\\' { State::Ground } else { State::Str },
        }
    }

    fn ground(&mut self, b: u8) {
        if self.utf8_need > 0 {
            if b & 0xC0 == 0x80 {
                self.utf8[self.utf8_have] = b;
                self.utf8_have += 1;
                if self.utf8_have == self.utf8_need {
                    let n = self.utf8_need;
                    self.utf8_need = 0;
                    self.utf8_have = 0;
                    match core::str::from_utf8(&self.utf8[..n]).ok().and_then(|s| s.chars().next()) {
                        Some(ch) => self.put(ch),
                        None => self.put('\u{FFFD}'),
                    }
                }
                return;
            }
            // sequência interrompida
            self.utf8_need = 0;
            self.utf8_have = 0;
            self.put('\u{FFFD}');
        }
        match b {
            0x1B => self.state = State::Esc,
            b'\n' | 0x0B | 0x0C => {
                self.cx = 0;
                self.wrap_pending = false;
                self.linefeed();
            }
            b'\r' => {
                self.cx = 0;
                self.wrap_pending = false;
            }
            0x08 => {
                self.wrap_pending = false;
                self.cx = self.cx.saturating_sub(1);
            }
            b'\t' => {
                let next = ((self.cx / 8) + 1) * 8;
                self.cx = next.min(self.cols - 1);
                self.wrap_pending = false;
            }
            0x07 | 0x00..=0x1F | 0x7F => {}
            0x20..=0x7E => self.put(b as char),
            0xC2..=0xDF => self.start_utf8(b, 2),
            0xE0..=0xEF => self.start_utf8(b, 3),
            0xF0..=0xF4 => self.start_utf8(b, 4),
            _ => self.put('\u{FFFD}'),
        }
    }

    fn start_utf8(&mut self, b: u8, need: usize) {
        self.utf8[0] = b;
        self.utf8_have = 1;
        self.utf8_need = need;
    }

    fn esc(&mut self, b: u8) {
        self.state = State::Ground;
        match b {
            b'[' => {
                self.params.clear();
                self.cur = None;
                self.private = false;
                self.state = State::Csi;
            }
            b']' | b'P' | b'_' | b'^' => self.state = State::Str,
            b'(' | b')' | b'*' | b'+' | b'#' => self.state = State::Skip1,
            b'7' => self.saved = (self.cx, self.cy),
            b'8' => {
                self.cx = self.saved.0.min(self.cols - 1);
                self.cy = self.saved.1.min(self.rows - 1);
                self.wrap_pending = false;
            }
            b'c' => self.reset(),
            b'D' => self.linefeed(),
            b'M' => self.reverse_index(),
            b'E' => {
                self.cx = 0;
                self.linefeed();
            }
            _ => {}
        }
    }

    fn csi(&mut self, b: u8) {
        match b {
            b'0'..=b'9' => {
                let d = u32::from(b - b'0');
                self.cur = Some(self.cur.unwrap_or(0).saturating_mul(10).saturating_add(d).min(65_535));
            }
            b';' | b':' => self.push_param(),
            b'?' | b'<' | b'=' | b'>' => self.private = true,
            0x20..=0x2F => {} // intermediários: ignorados
            0x40..=0x7E => {
                self.push_param();
                self.state = State::Ground;
                self.dispatch(b);
            }
            _ => self.state = State::Ground, // lixo: aborta
        }
    }

    fn push_param(&mut self) {
        if self.params.len() < MAX_PARAMS {
            self.params.push(self.cur.unwrap_or(0));
        }
        self.cur = None;
    }

    /// Parâmetro `i`, ou `default` se ausente ou zero.
    fn p(&self, i: usize, default: usize) -> usize {
        match self.params.get(i) {
            Some(&v) if v > 0 => v as usize,
            _ => default,
        }
    }

    fn dispatch(&mut self, f: u8) {
        if self.private {
            if matches!(f, b'h' | b'l') {
                for &p in &self.params {
                    if p == 25 {
                        self.cursor_visible = f == b'h';
                    }
                }
            }
            return;
        }
        self.wrap_pending = false;
        match f {
            b'A' => self.cy = self.cy.saturating_sub(self.p(0, 1)),
            b'B' | b'e' => self.cy = (self.cy + self.p(0, 1)).min(self.rows - 1),
            b'C' | b'a' => self.cx = (self.cx + self.p(0, 1)).min(self.cols - 1),
            b'D' => self.cx = self.cx.saturating_sub(self.p(0, 1)),
            b'E' => {
                self.cy = (self.cy + self.p(0, 1)).min(self.rows - 1);
                self.cx = 0;
            }
            b'F' => {
                self.cy = self.cy.saturating_sub(self.p(0, 1));
                self.cx = 0;
            }
            b'G' | b'`' => self.cx = (self.p(0, 1) - 1).min(self.cols - 1),
            b'd' => self.cy = (self.p(0, 1) - 1).min(self.rows - 1),
            b'H' | b'f' => {
                self.cy = (self.p(0, 1) - 1).min(self.rows - 1);
                self.cx = (self.p(1, 1) - 1).min(self.cols - 1);
            }
            b'J' => self.erase_display(self.params.first().copied().unwrap_or(0)),
            b'K' => self.erase_line(self.params.first().copied().unwrap_or(0)),
            b'L' => self.insert_lines(self.p(0, 1)),
            b'M' => self.delete_lines(self.p(0, 1)),
            b'P' => self.delete_chars(self.p(0, 1)),
            b'X' => {
                let n = self.p(0, 1).min(self.cols - self.cx);
                for c in 0..n {
                    self.cells[self.cy * self.cols + self.cx + c] = self.blank();
                }
            }
            b'm' => self.sgr(),
            b's' => self.saved = (self.cx, self.cy),
            b'u' => {
                self.cx = self.saved.0.min(self.cols - 1);
                self.cy = self.saved.1.min(self.rows - 1);
            }
            _ => {}
        }
    }

    /// Célula vazia com o fundo atual (apagar pinta com a cor de fundo ativa).
    fn blank(&self) -> Cell {
        Cell { ch: ' ', attr: Attr { bg: self.attr.bg, ..Attr::DEFAULT } }
    }

    fn erase_display(&mut self, mode: u32) {
        let b = self.blank();
        let here = self.cy * self.cols + self.cx;
        match mode {
            0 => self.cells[here..].fill(b),
            1 => {
                let end = here.min(self.cells.len() - 1);
                self.cells[..=end].fill(b);
            }
            2 => self.cells.fill(b),
            3 => {
                self.cells.fill(b);
                self.scrollback.clear();
                self.view_up = 0;
            }
            _ => {}
        }
    }

    fn erase_line(&mut self, mode: u32) {
        let b = self.blank();
        let row = self.cy * self.cols;
        match mode {
            0 => self.cells[row + self.cx..row + self.cols].fill(b),
            1 => self.cells[row..=row + self.cx].fill(b),
            2 => self.cells[row..row + self.cols].fill(b),
            _ => {}
        }
    }

    fn insert_lines(&mut self, n: usize) {
        let n = n.min(self.rows - self.cy);
        let (cols, cy) = (self.cols, self.cy);
        self.cells.copy_within(cy * cols..(self.rows - n) * cols, (cy + n) * cols);
        let b = self.blank();
        self.cells[cy * cols..(cy + n) * cols].fill(b);
    }

    fn delete_lines(&mut self, n: usize) {
        let n = n.min(self.rows - self.cy);
        let (cols, cy, rows) = (self.cols, self.cy, self.rows);
        self.cells.copy_within((cy + n) * cols..rows * cols, cy * cols);
        let b = self.blank();
        self.cells[(rows - n) * cols..rows * cols].fill(b);
    }

    fn delete_chars(&mut self, n: usize) {
        let n = n.min(self.cols - self.cx);
        let row = self.cy * self.cols;
        self.cells.copy_within(row + self.cx + n..row + self.cols, row + self.cx);
        let b = self.blank();
        self.cells[row + self.cols - n..row + self.cols].fill(b);
    }

    fn sgr(&mut self) {
        if self.params.is_empty() {
            self.attr = Attr::DEFAULT;
            return;
        }
        let mut i = 0;
        while i < self.params.len() {
            let p = self.params[i];
            match p {
                0 => self.attr = Attr::DEFAULT,
                1 => self.attr.bold = true,
                4 => self.attr.underline = true,
                7 => self.attr.inverse = true,
                22 => self.attr.bold = false,
                24 => self.attr.underline = false,
                27 => self.attr.inverse = false,
                30..=37 => self.attr.fg = (p - 30) as u8,
                39 => self.attr.fg = DEFAULT_COLOR,
                40..=47 => self.attr.bg = (p - 40) as u8,
                49 => self.attr.bg = DEFAULT_COLOR,
                90..=97 => self.attr.fg = (p - 90 + 8) as u8,
                100..=107 => self.attr.bg = (p - 100 + 8) as u8,
                38 | 48 => {
                    let color = match self.params.get(i + 1) {
                        Some(5) => {
                            let v = self.params.get(i + 2).copied().unwrap_or(0).min(255) as u8;
                            i += 2;
                            Some(v)
                        }
                        Some(2) => {
                            let g = |k: usize| self.params.get(i + k).copied().unwrap_or(0).min(255) as u8;
                            let v = rgb_to_256(g(2), g(3), g(4));
                            i += 4;
                            Some(v)
                        }
                        _ => None,
                    };
                    if let Some(c) = color {
                        if p == 38 {
                            self.attr.fg = c;
                        } else {
                            self.attr.bg = c;
                        }
                    }
                }
                _ => {}
            }
            i += 1;
        }
    }

    fn put(&mut self, ch: char) {
        if self.wrap_pending {
            self.cx = 0;
            self.wrap_pending = false;
            self.linefeed();
        }
        self.cells[self.cy * self.cols + self.cx] = Cell { ch, attr: self.attr };
        if self.cx + 1 == self.cols {
            self.wrap_pending = true;
        } else {
            self.cx += 1;
        }
        self.view_up = 0;
    }

    fn linefeed(&mut self) {
        self.view_up = 0;
        if self.cy + 1 == self.rows {
            self.scroll_up();
        } else {
            self.cy += 1;
        }
    }

    fn reverse_index(&mut self) {
        if self.cy == 0 {
            self.insert_lines(1);
        } else {
            self.cy -= 1;
        }
    }

    fn scroll_up(&mut self) {
        if self.max_scrollback > 0 {
            if self.scrollback.len() == self.max_scrollback {
                self.scrollback.pop_front();
            }
            self.scrollback.push_back(self.cells[..self.cols].to_vec());
        }
        self.cells.copy_within(self.cols.., 0);
        let b = self.blank();
        let n = self.cells.len();
        self.cells[n - self.cols..].fill(b);
    }
}

/// RGB para o índice mais próximo do cubo 6×6×6 da paleta xterm.
fn rgb_to_256(r: u8, g: u8, b: u8) -> u8 {
    let q = |v: u8| ((u16::from(v) * 5 + 127) / 255) as u8;
    16 + 36 * q(r) + 6 * q(g) + q(b)
}

/// Cor RGB de um índice da paleta xterm (0–15 básicas no estilo VS Code, 16–231 cubo, 232–255 cinzas).
pub fn palette(i: u8) -> (u8, u8, u8) {
    const BASE: [(u8, u8, u8); 16] = [
        (0x1e, 0x1e, 0x1e),
        (0xcd, 0x31, 0x31),
        (0x0d, 0xbc, 0x79),
        (0xe5, 0xe5, 0x10),
        (0x24, 0x72, 0xc8),
        (0xbc, 0x3f, 0xbc),
        (0x11, 0xa8, 0xcd),
        (0xe5, 0xe5, 0xe5),
        (0x66, 0x66, 0x66),
        (0xf1, 0x4c, 0x4c),
        (0x23, 0xd1, 0x8b),
        (0xf5, 0xf5, 0x43),
        (0x3b, 0x8e, 0xea),
        (0xd6, 0x70, 0xd6),
        (0x29, 0xb8, 0xdb),
        (0xff, 0xff, 0xff),
    ];
    match i {
        0..=15 => BASE[i as usize],
        16..=231 => {
            let n = i - 16;
            let lv = |v: u8| if v == 0 { 0 } else { 55 + 40 * v };
            (lv(n / 36), lv(n / 6 % 6), lv(n % 6))
        }
        232..=254 => {
            let v = 8 + 10 * (i - 232);
            (v, v, v)
        }
        255 => (0xd4, 0xd4, 0xd4),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn t(cols: usize, rows: usize) -> Term {
        Term::new(cols, rows, 100)
    }

    #[test]
    fn plain_text_and_newline() {
        let mut t = t(10, 3);
        t.feed(b"ola\nmundo");
        assert_eq!(t.screen_text(), ["ola", "mundo", ""]);
        assert_eq!(t.cursor(), (5, 1));
    }

    #[test]
    fn wraps_at_the_last_column_lazily() {
        let mut t = t(4, 3);
        t.feed(b"abcd");
        assert_eq!(t.cursor(), (3, 0), "o cursor espera na última coluna");
        t.feed(b"e");
        assert_eq!(t.screen_text(), ["abcd", "e", ""]);
        // \n logo depois de uma linha cheia não deixa linha em branco
        let mut t2 = Term::new(4, 3, 0);
        t2.feed(b"abcd\nx");
        assert_eq!(t2.screen_text(), ["abcd", "x", ""]);
    }

    #[test]
    fn scroll_keeps_history_and_view_scrolls() {
        let mut t = t(5, 2);
        t.feed(b"1\n2\n3\n4");
        assert_eq!(t.screen_text(), ["3", "4"]);
        assert_eq!(t.history_len(), 2);
        t.scroll_view(1);
        assert_eq!((t.row_text(0), t.row_text(1)), (String::from("2"), String::from("3")));
        t.scroll_view(10);
        assert_eq!(t.row_text(0), "1");
        // texto novo volta ao fim
        t.feed(b"5");
        assert_eq!(t.view_offset(), 0);
        t.scroll_view(-5);
        assert_eq!(t.view_offset(), 0);
    }

    #[test]
    fn history_is_bounded() {
        let mut t = Term::new(3, 1, 2);
        t.feed(b"a\nb\nc\nd\ne");
        assert_eq!(t.history_len(), 2);
        t.scroll_view(2);
        assert_eq!(t.row_text(0), "c");
    }

    #[test]
    fn carriage_return_and_backspace_overwrite() {
        let mut t = t(10, 2);
        t.feed(b"abc\rX");
        assert_eq!(t.row_text(0), "Xbc");
        t.feed(b"\x08\x08Y");
        assert_eq!(t.row_text(0), "Ybc");
        // eco de apagar: "\b \b"
        let mut t = t_(10);
        t.feed(b"ab\x08 \x08");
        assert_eq!(t.row_text(0), "a");
    }

    fn t_(c: usize) -> Term {
        Term::new(c, 2, 0)
    }

    #[test]
    fn cursor_moves_and_erase() {
        let mut t = t(10, 4);
        t.feed(b"aaaaaaaaaa\nbbbbbbbbbb\ncccccccccc");
        t.feed(b"\x1b[2;4H"); // linha 2, coluna 4
        t.feed(b"\x1b[K");
        assert_eq!(t.row_text(1), "bbb");
        t.feed(b"\x1b[1;1H\x1b[1K");
        assert_eq!(t.row_text(0), " aaaaaaaaa", "apaga até o cursor, inclusive");
        t.feed(b"\x1b[3;1H\x1b[2K");
        assert_eq!(t.row_text(2), "");
        t.feed(b"\x1b[H\x1b[2J");
        assert!(t.screen_text().iter().all(String::is_empty));
        assert_eq!(t.cursor(), (0, 0));
    }

    #[test]
    fn relative_moves_clamp() {
        let mut t = t(5, 3);
        t.feed(b"\x1b[99C\x1b[99B");
        assert_eq!(t.cursor(), (4, 2));
        t.feed(b"\x1b[99D\x1b[99A");
        assert_eq!(t.cursor(), (0, 0));
        t.feed(b"\x1b[3G\x1b[2d");
        assert_eq!(t.cursor(), (2, 1));
    }

    #[test]
    fn sgr_colors_and_reset() {
        let mut t = t(10, 1);
        t.feed(b"\x1b[1;31ma\x1b[0mb\x1b[7mc\x1b[0m\x1b[38;5;200;48;5;17md\x1b[92me\x1b[39;49mf");
        let r = t.view_row(0);
        assert_eq!((r[0].attr.fg, r[0].attr.bold), (1, true));
        assert_eq!(r[1].attr, Attr::DEFAULT);
        assert!(r[2].attr.inverse);
        assert_eq!((r[3].attr.fg, r[3].attr.bg), (200, 17));
        assert_eq!(r[4].attr.fg, 10);
        assert_eq!(r[5].attr, Attr::DEFAULT);
    }

    #[test]
    fn truecolor_maps_to_palette() {
        let mut t = t(4, 1);
        t.feed(b"\x1b[38;2;255;0;0mx");
        assert_eq!(t.view_row(0)[0].attr.fg, 16 + 36 * 5);
    }

    #[test]
    fn utf8_across_chunks_and_invalid() {
        let mut t = t(10, 1);
        let s = "ação".as_bytes();
        t.feed(&s[..2]); // 'a' + metade do 'ç'
        t.feed(&s[2..]);
        assert_eq!(t.row_text(0), "ação");
        t.feed(&[0xFF, b'z']);
        assert_eq!(t.row_text(0), "ação\u{FFFD}z");
    }

    #[test]
    fn unknown_and_string_sequences_are_swallowed() {
        let mut t = t(20, 1);
        t.feed(b"a\x1b]0;titulo\x07b\x1b(Bc\x1b[?1049hd\x1b[5ne\x1bP...\x1b\\f");
        assert_eq!(t.row_text(0), "abcdef");
    }

    #[test]
    fn cursor_visibility() {
        let mut t = t(4, 1);
        t.feed(b"\x1b[?25l");
        assert!(!t.cursor_visible());
        t.feed(b"\x1b[?25h");
        assert!(t.cursor_visible());
    }

    #[test]
    fn save_restore_and_tab() {
        let mut t = t(20, 2);
        t.feed(b"ab\x1b[s\ncd\x1b[uX");
        assert_eq!(t.row_text(0), "abX");
        t.feed(b"\r\n\tT");
        assert_eq!(t.row_text(1), "cd      T");
    }

    #[test]
    fn insert_delete_lines_and_chars() {
        let mut t = t(5, 3);
        t.feed(b"1\n2\n3\x1b[1;1H\x1b[L");
        assert_eq!(t.screen_text(), ["", "1", "2"]);
        t.feed(b"\x1b[M");
        assert_eq!(t.screen_text(), ["1", "2", ""]);
        t.feed(b"\x1b[1;1Habcde\x1b[1;2H\x1b[2P");
        assert_eq!(t.row_text(0), "ade");
    }

    #[test]
    fn resize_keeps_top_left() {
        let mut t = t(6, 3);
        t.feed(b"abcdef\nxyz");
        t.resize(3, 2);
        assert_eq!(t.screen_text(), ["abc", "xyz"]);
        assert!(t.cursor().0 < 3 && t.cursor().1 < 2);
    }

    #[test]
    fn resize_shorter_pushes_top_lines_to_history() {
        let mut t = t(4, 4);
        t.feed(b"a
b
c
d");
        assert_eq!(t.cursor(), (1, 3));
        t.resize(4, 2);
        assert_eq!(t.screen_text(), ["c", "d"]);
        assert_eq!(t.cursor(), (1, 1));
        assert_eq!(t.history_len(), 2);
        t.resize(4, 5);
        assert_eq!(t.screen_text(), ["c", "d", "", "", ""]);
    }

    #[test]
    fn palette_has_defaults() {
        assert_eq!(palette(255), (0xd4, 0xd4, 0xd4));
        assert_eq!(palette(16), (0, 0, 0));
        assert_eq!(palette(231), (255, 255, 255));
        assert_eq!(palette(232), (8, 8, 8));
    }
}
