//! Terminal: janela com a grade de `sora-term` ligada a um programa (o `sh --stdio`) por pipes.
//!
//! A disciplina de linha fica aqui, como num tty em modo canônico: as teclas editam a linha local
//! (eco na grade, Backspace, Ctrl+U, histórico com ↑/↓), e só o Enter manda a linha inteira ao
//! programa. Ctrl+C descarta a linha; Ctrl+D numa linha vazia fecha a entrada do programa.
//! Shift+PageUp/PageDown e a roda do mouse (PageUp/PageDown sem shift não) rolam o histórico.
//!
//! Limitações: um programa de tela cheia que use `sora:app/term` direto (o `edit`) não aparece
//! aqui; sem seleção/cópia com o mouse; a fonte é a Inter (proporcional) centrada em células fixas.

use sora_term::{Attr, Cell, DEFAULT_COLOR, Term, palette};
use sora_ui::kit::{Canvas, Color, Fonts, Rect, Theme, Weight};

use crate::host::Host;
use crate::input::{Input, hid};
use crate::{Flow, Window};

pub const COLS: usize = 80;
pub const ROWS: usize = 24;
const CELL_W: i32 = 9;
const CELL_H: i32 = 18;
const PAD: i32 = 8;
const FONT: f32 = 14.0;
const HISTORY_LINES: usize = 2000;
const HISTORY_CMDS: usize = 100;
/// Intervalo de consulta da saída do programa.
const POLL_MS: u32 = 25;
/// Prazo do modo de teste para o programa responder (ms).
const SELFTEST_TIMEOUT_MS: u64 = 30_000;

pub const W: i32 = COLS as i32 * CELL_W + 2 * PAD;
pub const H: i32 = ROWS as i32 * CELL_H + 2 * PAD;

pub struct Terminal {
    term: Term,
    /// Tamanho do conteúdo em pixels (muda quando o usuário redimensiona a janela).
    width: i32,
    height: i32,
    /// Linha em edição (ainda não enviada).
    line: String,
    history: Vec<String>,
    /// Posição no histórico durante ↑/↓ (`None` = linha nova).
    browse: Option<usize>,
    /// Linha nova guardada ao navegar pelo histórico.
    draft: String,
    exited: bool,
    started: bool,
    /// `--selftest`: a janela só fecha depois que o programa responder (gates).
    selftest: bool,
    closing_since: Option<u64>,
    /// `--selftest`: o primeiro prompt já apareceu (antes disso as teclas esperam).
    prompt_seen: bool,
    held: Vec<Input>,
}

impl Default for Terminal {
    fn default() -> Self {
        Self::new()
    }
}

impl Terminal {
    pub fn new() -> Self {
        Self {
            term: Term::new(COLS, ROWS, HISTORY_LINES),
            width: W,
            height: H,
            line: String::new(),
            history: Vec::new(),
            browse: None,
            draft: String::new(),
            exited: false,
            started: false,
            selftest: false,
            closing_since: None,
            prompt_seen: false,
            held: Vec::new(),
        }
    }

    /// A grade (para testes).
    pub fn term(&self) -> &Term {
        &self.term
    }

    /// Linhas de uma página de rolagem (a tela menos uma, para dar contexto).
    fn page(&self) -> isize {
        (self.term.rows() as isize - 1).max(1)
    }

    /// Cabem `cols`×`rows` células numa janela de `width`×`height` pixels.
    fn grid_for(width: i32, height: i32) -> (usize, usize) {
        let cols = ((width - 2 * PAD) / CELL_W).max(10) as usize;
        let rows = ((height - 2 * PAD) / CELL_H).max(3) as usize;
        (cols, rows)
    }

    fn echo(&mut self, s: &str) {
        self.term.feed(s.as_bytes());
    }

    /// Apaga a linha em edição da tela (eco de `\b \b` por caractere).
    fn erase_line_on_screen(&mut self) {
        for _ in 0..self.line.chars().count() {
            self.echo("\u{8} \u{8}");
        }
    }

    fn set_line(&mut self, text: &str) {
        self.erase_line_on_screen();
        self.line = text.to_string();
        let t = self.line.clone();
        self.echo(&t);
    }

    fn submit(&mut self, host: &mut dyn Host) {
        let mut data = std::mem::take(&mut self.line);
        self.echo("\n");
        if !data.trim().is_empty() && self.history.last() != Some(&data) {
            self.history.push(data.clone());
            if self.history.len() > HISTORY_CMDS {
                self.history.remove(0);
            }
        }
        self.browse = None;
        data.push('\n');
        if host.pty_write(data.as_bytes()).is_err() {
            self.echo("[não foi possível enviar ao programa]\n");
        }
    }

    fn history_prev(&mut self) {
        if self.history.is_empty() {
            return;
        }
        let i = match self.browse {
            None => {
                self.draft = self.line.clone();
                self.history.len() - 1
            }
            Some(0) => 0,
            Some(i) => i - 1,
        };
        self.browse = Some(i);
        let t = self.history[i].clone();
        self.set_line(&t);
    }

    fn history_next(&mut self) {
        let Some(i) = self.browse else { return };
        if i + 1 < self.history.len() {
            self.browse = Some(i + 1);
            let t = self.history[i + 1].clone();
            self.set_line(&t);
        } else {
            self.browse = None;
            let d = std::mem::take(&mut self.draft);
            self.set_line(&d);
        }
    }

    fn key(&mut self, code: u32, ch: Option<char>, shift: bool, ctrl: bool, alt: bool, host: &mut dyn Host) -> Flow {
        if self.exited {
            return if code == hid::ENTER || code == hid::KEYPAD_ENTER { Flow::Quit } else { Flow::Idle };
        }
        // PageUp/PageDown rolam uma página do histórico (com ou sem Shift); Shift+Home/End vão ao
        // começo e ao fim.
        if code == hid::PAGE_UP {
            self.term.scroll_view(self.page());
            return Flow::Redraw;
        }
        if code == hid::PAGE_DOWN {
            self.term.scroll_view(-self.page());
            return Flow::Redraw;
        }
        if shift && code == hid::HOME {
            self.term.scroll_view(isize::MAX / 2);
            return Flow::Redraw;
        }
        if shift && code == hid::END {
            self.term.scroll_to_bottom();
            return Flow::Redraw;
        }
        if ctrl {
            match code {
                hid::C => {
                    self.echo("^C\n");
                    self.line.clear();
                    self.browse = None;
                    // O sh descarta a linha vazia e mostra outro prompt.
                    let _ = host.pty_write(b"\n");
                }
                hid::D if self.line.is_empty() => host.pty_close_input(),
                hid::U => self.set_line(""),
                hid::L => {
                    let l = self.line.clone();
                    self.echo("\x1b[2J\x1b[H");
                    self.echo(&l);
                }
                _ => return Flow::Idle,
            }
            self.term.scroll_to_bottom();
            return Flow::Redraw;
        }
        if alt {
            return Flow::Idle;
        }
        match code {
            hid::ENTER | hid::KEYPAD_ENTER => self.submit(host),
            hid::BACKSPACE => {
                if self.line.pop().is_some() {
                    self.echo("\u{8} \u{8}");
                }
            }
            hid::UP => self.history_prev(),
            hid::DOWN => self.history_next(),
            hid::TAB => {
                self.line.push('\t');
                self.echo("    ");
            }
            _ => match ch {
                Some(c) if !c.is_control() => {
                    self.line.push(c);
                    let mut b = [0u8; 4];
                    self.term.feed(c.encode_utf8(&mut b).as_bytes());
                }
                _ => return Flow::Idle,
            },
        }
        self.term.scroll_to_bottom();
        Flow::Redraw
    }

    /// Passa a saída do programa à grade; avisa quando ele termina.
    fn pump(&mut self, host: &mut dyn Host) -> bool {
        let out = host.pty_read();
        let mut changed = !out.is_empty();
        if changed {
            self.term.feed(&out);
        }
        if !self.exited && !changed && !host.pty_alive() {
            // O programa acabou e a saída está seca.
            let rest = host.pty_read();
            if !rest.is_empty() {
                self.term.feed(&rest);
            }
            self.exited = true;
            self.echo("\n[o programa terminou — tecle Enter para fechar]\n");
            changed = true;
        }
        changed
    }

    fn selftest_done(&self) -> bool {
        (0..self.term.rows()).any(|r| self.term.row_text(r) == "fim")
    }

    fn selftest_dump(&self, host: &dyn Host) {
        for r in 0..self.term.rows() {
            let t = self.term.row_text(r);
            if !t.is_empty() {
                host.log(&format!("term: {t}"));
            }
        }
    }
}

fn color(c: u8, default: Color) -> Color {
    if c == DEFAULT_COLOR {
        default
    } else {
        let (r, g, b) = palette(c);
        Color::rgb(r, g, b)
    }
}

impl Window for Terminal {
    fn title(&self) -> String {
        "Terminal".into()
    }

    fn size(&self) -> (u32, u32) {
        (self.width as u32, self.height as u32)
    }

    fn resize(&mut self, width: u32, height: u32) {
        self.width = width as i32;
        self.height = height as i32;
        let (cols, rows) = Self::grid_for(self.width, self.height);
        self.term.resize(cols, rows);
    }

    fn tick_ms(&self) -> Option<u32> {
        Some(POLL_MS)
    }

    fn start(&mut self, host: &mut dyn Host) {
        self.selftest = host.args().iter().any(|a| a == "--selftest");
        if let Err(e) = host.pty_open("sh", &["--stdio".to_string()]) {
            self.echo(&format!("não foi possível iniciar o sh: {e}\n"));
            self.exited = true;
        }
        self.started = true;
    }

    fn event(&mut self, ev: Input, host: &mut dyn Host) -> Flow {
        match ev {
            Input::Key { .. } if self.selftest && !self.prompt_seen => {
                self.held.push(ev);
                Flow::Idle
            }
            Input::Key { code, ch, shift, ctrl, alt } => self.key(code, ch, shift, ctrl, alt, host),
            Input::Close => {
                if self.selftest && !self.exited {
                    self.closing_since = Some(host.monotonic_ms());
                    Flow::Idle
                } else {
                    host.pty_close_input();
                    Flow::Quit
                }
            }
            // Roda do mouse: ~3 linhas por clique (48 px); para cima mostra o histórico.
            Input::Scroll { dy, .. } if dy != 0 => {
                let lines = (-(dy as isize) / 16).clamp(-200, 200);
                let lines = if lines == 0 { -(dy.signum() as isize) } else { lines };
                self.term.scroll_view(lines);
                Flow::Redraw
            }
            // O ponteiro ainda não faz nada (sem seleção).
            _ => Flow::Idle,
        }
    }

    fn tick(&mut self, host: &mut dyn Host) -> Flow {
        let mut changed = self.pump(host);
        if self.selftest && !self.prompt_seen && (0..self.term.rows()).rev().map(|r| self.term.row_text(r)).find(|t| !t.is_empty()).is_some_and(|t| t.ends_with('$')) {
            self.prompt_seen = true;
            for ev in std::mem::take(&mut self.held) {
                if let Input::Key { code, ch, shift, ctrl, alt } = ev {
                    self.key(code, ch, shift, ctrl, alt, host);
                }
            }
            changed = true;
        }
        if let Some(t0) = self.closing_since {
            let waited = host.monotonic_ms().saturating_sub(t0);
            if self.selftest_done() || self.exited || waited > SELFTEST_TIMEOUT_MS {
                if waited > SELFTEST_TIMEOUT_MS {
                    host.log("term: tempo esgotado");
                }
                self.selftest_dump(host);
                host.pty_close_input();
                return Flow::Quit;
            }
        }
        if changed { Flow::Redraw } else { Flow::Idle }
    }

    fn draw(&mut self, cv: &mut Canvas, fonts: &mut Fonts, _theme: &Theme, _host: &dyn Host) {
        let bg_default = Color::rgb(0x1e, 0x1e, 0x1e);
        let fg_default = Color::rgb(0xd4, 0xd4, 0xd4);
        let (width, height) = (self.width, self.height);
        cv.fill_rect(Rect::new(0, 0, width, height), bg_default);
        let (cx, cy) = self.term.cursor();
        let show_cursor = self.term.cursor_visible() && self.term.view_offset() == 0 && !self.exited;
        let mut buf = [0u8; 4];
        let cols = self.term.cols();
        for row in 0..self.term.rows() {
            let cells: &[Cell] = self.term.view_row(row);
            let y = PAD + row as i32 * CELL_H;
            for (col, cell) in cells.iter().enumerate().take(cols) {
                let x = PAD + col as i32 * CELL_W;
                let cursor_here = show_cursor && row == cy && col == cx;
                let Attr { fg, bg, bold, underline, inverse } = cell.attr;
                let (mut f, mut b) = (color(fg, fg_default), color(bg, bg_default));
                if inverse != cursor_here {
                    std::mem::swap(&mut f, &mut b);
                }
                if bold && fg < 8 {
                    f = color(fg + 8, fg_default);
                }
                if b != bg_default {
                    cv.fill_rect(Rect::new(x, y, CELL_W, CELL_H), b);
                }
                if cell.ch != ' ' {
                    let s: &str = cell.ch.encode_utf8(&mut buf);
                    let w = fonts.measure(Weight::Regular, FONT, s);
                    let weight = if bold { Weight::SemiBold } else { Weight::Regular };
                    fonts.draw(cv, weight, FONT, x + (CELL_W - w) / 2, y + CELL_H - 5, s, f);
                }
                if underline {
                    cv.fill_rect(Rect::new(x, y + CELL_H - 2, CELL_W, 1), f);
                }
            }
        }
        // Barra de rolagem fina na borda direita quando há histórico.
        let hist = self.term.history_len();
        if hist > 0 {
            let track = height - 2 * PAD;
            let total = (hist + self.term.rows()) as i32;
            let thumb = (track * self.term.rows() as i32 / total).clamp(16, track);
            let above = (hist - self.term.view_offset()) as i32;
            let y = PAD + (track - thumb) * above / hist as i32;
            cv.fill_rrect(Rect::new(width - 6, y, 4, thumb), 2, Color::rgba(0x80, 0x80, 0x80, 160));
        }
        if self.term.view_offset() > 0 {
            let r = Rect::new(width - 160, PAD, 142, 20);
            cv.fill_rrect(r, 6, Color::rgba(0x42, 0x42, 0x42, 230));
            let msg = format!("↑ {} linhas acima", self.term.view_offset());
            fonts.draw_in(cv, r, sora_ui::kit::Align::Center, Weight::Regular, 12.0, &msg, fg_default);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::input::hid;

    /// Programa de mentira: devolve o que recebe, linha a linha, com prompt.
    #[derive(Default)]
    struct Fake {
        out: Vec<u8>,
        got: Vec<String>,
        alive: bool,
        closed: bool,
        now: u64,
        logs: std::cell::RefCell<Vec<String>>,
        args: Vec<String>,
    }

    impl Host for Fake {
        fn wall_secs(&self) -> u64 {
            0
        }
        fn monotonic_ms(&self) -> u64 {
            self.now
        }
        fn args(&self) -> Vec<String> {
            self.args.clone()
        }
        fn log(&self, m: &str) {
            self.logs.borrow_mut().push(m.to_string());
        }
        fn pty_open(&mut self, app: &str, args: &[String]) -> Result<(), String> {
            assert_eq!((app, args), ("sh", &["--stdio".to_string()][..]));
            self.alive = true;
            self.out.extend_from_slice(b"$ ");
            Ok(())
        }
        fn pty_write(&mut self, data: &[u8]) -> Result<(), String> {
            let line = String::from_utf8_lossy(data).trim_end().to_string();
            self.got.push(line.clone());
            if line == "fim" {
                self.out.extend_from_slice(b"fim\n");
            } else if line.is_empty() {
            } else {
                self.out.extend_from_slice(format!("eco:{line}\n").as_bytes());
            }
            self.out.extend_from_slice(b"$ ");
            Ok(())
        }
        fn pty_read(&mut self) -> Vec<u8> {
            std::mem::take(&mut self.out)
        }
        fn pty_alive(&mut self) -> bool {
            self.alive
        }
        fn pty_close_input(&mut self) {
            self.closed = true;
            self.alive = false;
        }
    }

    fn key(t: &mut Terminal, h: &mut Fake, code: u32, ch: Option<char>) {
        t.event(Input::Key { code, ch, shift: false, ctrl: false, alt: false }, h);
    }

    fn ctrl(t: &mut Terminal, h: &mut Fake, code: u32) {
        t.event(Input::Key { code, ch: None, shift: false, ctrl: true, alt: false }, h);
    }

    fn type_text(t: &mut Terminal, h: &mut Fake, s: &str) {
        for c in s.chars() {
            key(t, h, 0, Some(c));
        }
    }

    fn started() -> (Terminal, Fake) {
        let mut t = Terminal::new();
        let mut h = Fake::default();
        t.start(&mut h);
        t.tick(&mut h);
        (t, h)
    }

    #[test]
    fn prompt_echo_and_submit() {
        let (mut t, mut h) = started();
        assert_eq!(t.term().row_text(0), "$");
        type_text(&mut t, &mut h, "ola");
        assert_eq!(t.term().row_text(0), "$ ola");
        key(&mut t, &mut h, hid::ENTER, None);
        assert_eq!(h.got, ["ola"]);
        t.tick(&mut h);
        assert_eq!(t.term().row_text(0), "$ ola");
        assert_eq!(t.term().row_text(1), "eco:ola");
        assert_eq!(t.term().row_text(2), "$");
    }

    #[test]
    fn backspace_edits_only_the_current_line() {
        let (mut t, mut h) = started();
        type_text(&mut t, &mut h, "abc");
        key(&mut t, &mut h, hid::BACKSPACE, None);
        assert_eq!(t.term().row_text(0), "$ ab");
        for _ in 0..5 {
            key(&mut t, &mut h, hid::BACKSPACE, None);
        }
        assert_eq!(t.term().row_text(0), "$", "não apaga o prompt");
        key(&mut t, &mut h, hid::ENTER, None);
        assert_eq!(h.got, [""]);
    }

    #[test]
    fn history_up_and_down() {
        let (mut t, mut h) = started();
        for c in ["um", "dois"] {
            type_text(&mut t, &mut h, c);
            key(&mut t, &mut h, hid::ENTER, None);
            t.tick(&mut h);
        }
        type_text(&mut t, &mut h, "rascunho");
        key(&mut t, &mut h, hid::UP, None);
        assert!(t.term().screen_text().iter().any(|l| l == "$ dois"));
        key(&mut t, &mut h, hid::UP, None);
        let last = t.term().screen_text().into_iter().filter(|l| l.starts_with('$')).next_back().unwrap();
        assert_eq!(last, "$ um");
        key(&mut t, &mut h, hid::DOWN, None);
        key(&mut t, &mut h, hid::DOWN, None);
        let last = t.term().screen_text().into_iter().filter(|l| l.starts_with('$')).next_back().unwrap();
        assert_eq!(last, "$ rascunho");
        key(&mut t, &mut h, hid::ENTER, None);
        assert_eq!(h.got.last().unwrap(), "rascunho");
    }

    #[test]
    fn ctrl_c_discards_line_and_ctrl_d_closes_input() {
        let (mut t, mut h) = started();
        type_text(&mut t, &mut h, "xyz");
        ctrl(&mut t, &mut h, hid::C);
        assert_eq!(t.term().row_text(0), "$ xyz^C");
        assert_eq!(h.got, [""]);
        // Ctrl+D com texto na linha não fecha
        type_text(&mut t, &mut h, "q");
        ctrl(&mut t, &mut h, hid::D);
        assert!(!h.closed);
        ctrl(&mut t, &mut h, hid::U);
        ctrl(&mut t, &mut h, hid::D);
        assert!(h.closed);
        // sem saída e sem vida: avisa e espera Enter
        t.tick(&mut h);
        t.tick(&mut h);
        let all = t.term().screen_text().join("\n");
        assert!(all.contains("o programa terminou"));
        assert_eq!(t.event(Input::Key { code: hid::ENTER, ch: None, shift: false, ctrl: false, alt: false }, &mut h), Flow::Quit);
    }

    #[test]
    fn shift_page_up_scrolls_history() {
        let (mut t, mut h) = started();
        for i in 0..40 {
            type_text(&mut t, &mut h, &format!("c{i}"));
            key(&mut t, &mut h, hid::ENTER, None);
            t.tick(&mut h);
        }
        assert!(t.term().history_len() > 0);
        t.event(Input::Key { code: hid::PAGE_UP, ch: None, shift: true, ctrl: false, alt: false }, &mut h);
        assert!(t.term().view_offset() > 0);
        key(&mut t, &mut h, 0, Some('x'));
        assert_eq!(t.term().view_offset(), 0, "digitar volta ao fim");
    }

    fn fill_history(t: &mut Terminal, h: &mut Fake) {
        for i in 0..80 {
            type_text(t, h, &format!("c{i}"));
            key(t, h, hid::ENTER, None);
            t.tick(h);
        }
    }

    #[test]
    fn page_keys_scroll_one_page_without_shift() {
        let (mut t, mut h) = started();
        fill_history(&mut t, &mut h);
        let page = t.term().rows() - 1;
        let up = Input::Key { code: hid::PAGE_UP, ch: None, shift: false, ctrl: false, alt: false };
        let down = Input::Key { code: hid::PAGE_DOWN, ch: None, shift: false, ctrl: false, alt: false };
        assert_eq!(t.event(up, &mut h), Flow::Redraw);
        assert_eq!(t.term().view_offset(), page);
        t.event(up, &mut h);
        assert_eq!(t.term().view_offset(), 2 * page);
        t.event(down, &mut h);
        assert_eq!(t.term().view_offset(), page);
        t.event(Input::Key { code: hid::END, ch: None, shift: true, ctrl: false, alt: false }, &mut h);
        assert_eq!(t.term().view_offset(), 0);
        t.event(Input::Key { code: hid::HOME, ch: None, shift: true, ctrl: false, alt: false }, &mut h);
        assert_eq!(t.term().view_offset(), t.term().history_len(), "Shift+Home vai ao começo");
    }

    #[test]
    fn mouse_wheel_scrolls_content_up_and_down() {
        let (mut t, mut h) = started();
        fill_history(&mut t, &mut h);
        // Roda para cima (dy negativo): mostra linhas mais antigas, 3 por clique.
        assert_eq!(t.event(Input::Scroll { dx: 0, dy: -48 }, &mut h), Flow::Redraw);
        assert_eq!(t.term().view_offset(), 3);
        t.event(Input::Scroll { dx: 0, dy: -48 }, &mut h);
        assert_eq!(t.term().view_offset(), 6);
        t.event(Input::Scroll { dx: 0, dy: 48 }, &mut h);
        assert_eq!(t.term().view_offset(), 3);
        t.event(Input::Scroll { dx: 0, dy: 480 }, &mut h);
        assert_eq!(t.term().view_offset(), 0, "não passa do fim");
        assert_eq!(t.event(Input::Scroll { dx: 0, dy: 0 }, &mut h), Flow::Idle);
    }

    #[test]
    fn resize_changes_the_grid_and_keeps_the_prompt_visible() {
        let (mut t, mut h) = started();
        fill_history(&mut t, &mut h);
        assert_eq!((t.term().cols(), t.term().rows()), (COLS, ROWS));
        t.resize(1260, 700);
        assert_eq!(t.size(), (1260, 700));
        assert_eq!((t.term().cols(), t.term().rows()), (((1260 - 2 * PAD) / CELL_W) as usize, ((700 - 2 * PAD) / CELL_H) as usize));
        t.resize(400, 200);
        let last = t.term().screen_text().into_iter().rev().find(|l| !l.is_empty()).unwrap();
        assert!(last.ends_with('$'), "o prompt continua na tela: {last:?}");
        let mut px = vec![0u8; 400 * 200 * 4];
        let mut cv = Canvas::new(&mut px, 400, 200);
        let mut fonts = Fonts::new();
        t.draw(&mut cv, &mut fonts, &Theme::dark(), &h);
        assert!(px.chunks_exact(4).any(|p| p[0] > 0x60), "desenhou texto no tamanho novo");
    }

    #[test]
    fn selftest_waits_for_the_program_before_closing() {
        let mut t = Terminal::new();
        let mut h = Fake { args: vec!["--selftest".into()], ..Fake::default() };
        t.start(&mut h);
        t.tick(&mut h);
        type_text(&mut t, &mut h, "fim");
        key(&mut t, &mut h, hid::ENTER, None);
        assert_eq!(t.event(Input::Close, &mut h), Flow::Idle, "adia o fechamento");
        // `fim` já está na saída do Fake: o próximo tick fecha e registra a tela
        assert_eq!(t.tick(&mut h), Flow::Quit);
        let logs = h.logs.borrow().clone();
        assert_eq!(logs, ["term: $ fim", "term: fim", "term: $"]);
    }

    #[test]
    fn selftest_holds_keys_until_the_first_prompt() {
        let mut t = Terminal::new();
        let mut h = Fake { args: vec!["--selftest".into()], ..Fake::default() };
        t.start(&mut h);
        type_text(&mut t, &mut h, "fim");
        key(&mut t, &mut h, hid::ENTER, None);
        assert!(h.got.is_empty(), "nada vai ao programa antes do prompt");
        assert_eq!(t.term().row_text(0), "");
        t.tick(&mut h);
        assert_eq!(h.got, ["fim"]);
        assert_eq!(t.term().row_text(0), "$ fim");
    }

    #[test]
    fn close_without_selftest_quits_at_once() {
        let (mut t, mut h) = started();
        assert_eq!(t.event(Input::Close, &mut h), Flow::Quit);
        assert!(h.closed);
    }

    #[test]
    fn draws_something() {
        let (mut t, mut h) = started();
        type_text(&mut t, &mut h, "hello");
        let mut px = vec![0u8; (W * H * 4) as usize];
        let mut cv = Canvas::new(&mut px, W as u32, H as u32);
        let mut fonts = Fonts::new();
        t.draw(&mut cv, &mut fonts, &Theme::dark(), &h);
        let mut colors = std::collections::HashSet::new();
        for p in px.chunks_exact(4) {
            colors.insert([p[0], p[1], p[2]]);
        }
        assert!(colors.len() >= 3, "fundo, texto e cursor");
    }
}
