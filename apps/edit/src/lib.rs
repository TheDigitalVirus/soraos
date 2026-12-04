//! `edit arquivo` — editor de texto de tela cheia. Igual nas duas edições.
//!
//! Setas, Home/End, PgUp/PgDn, Enter, Backspace, Delete, Tab (4 espaços).
//! Ctrl+S salva, Ctrl+Q sai (pede confirmação se houver alterações).
//! Usa `term.read-key` e o subconjunto ANSI de `sora:app/term`.

use sora_sdk::term::{self, Key, KeyCode, ansi};
use sora_sdk::{App, env, fs, println, process};

struct Edit;

struct Editor {
    path: String,
    lines: Vec<Vec<char>>,
    cx: usize,
    cy: usize,
    top: usize,
    left: usize,
    cols: usize,
    rows: usize,
    modified: bool,
    confirm_quit: bool,
    status: String,
}

impl Editor {
    fn open(path: &str) -> Result<Self, String> {
        let lines = match fs::read(path) {
            Ok(data) => {
                let text = String::from_utf8_lossy(&data).into_owned();
                let mut lines: Vec<Vec<char>> = text.split('\n').map(|l| l.chars().collect()).collect();
                if lines.len() > 1 && lines.last().is_some_and(Vec::is_empty) {
                    lines.pop();
                }
                lines
            }
            Err(e) if e.starts_with("não existe") => vec![Vec::new()],
            Err(e) => return Err(e),
        };
        let (cols, rows) = term::size();
        Ok(Self {
            path: path.into(),
            lines,
            cx: 0,
            cy: 0,
            top: 0,
            left: 0,
            cols: cols.max(20) as usize,
            rows: rows.max(3) as usize,
            modified: false,
            confirm_quit: false,
            status: "Ctrl+S salvar  Ctrl+Q sair".into(),
        })
    }

    fn text_rows(&self) -> usize {
        self.rows - 1
    }

    fn line_len(&self) -> usize {
        self.lines[self.cy].len()
    }

    fn save(&mut self) {
        let mut text: String = self
            .lines
            .iter()
            .map(|l| l.iter().collect::<String>())
            .collect::<Vec<_>>()
            .join("\n");
        text.push('\n');
        match fs::write(&self.path, text.as_bytes()) {
            Ok(()) => {
                self.modified = false;
                self.status = format!("salvo: {} bytes", text.len());
            }
            Err(e) => self.status = format!("erro ao salvar: {e}"),
        }
    }

    /// Trata uma tecla; `false` = sair.
    fn key(&mut self, k: Key) -> bool {
        if !(k.ctrl && k.ch == 'q') {
            self.confirm_quit = false;
        }
        match k.code {
            KeyCode::Character if k.ctrl => match k.ch {
                's' => self.save(),
                'q' => {
                    if self.modified && !self.confirm_quit {
                        self.confirm_quit = true;
                        self.status = "alterações não salvas — Ctrl+Q de novo para sair".into();
                    } else {
                        return false;
                    }
                }
                _ => {}
            },
            KeyCode::Character => self.insert(k.ch),
            KeyCode::Tab => (0..4).for_each(|_| self.insert(' ')),
            KeyCode::Enter => {
                let rest = self.lines[self.cy].split_off(self.cx);
                self.lines.insert(self.cy + 1, rest);
                self.cy += 1;
                self.cx = 0;
                self.modified = true;
            }
            KeyCode::Backspace => {
                if self.cx > 0 {
                    self.cx -= 1;
                    self.lines[self.cy].remove(self.cx);
                    self.modified = true;
                } else if self.cy > 0 {
                    let line = self.lines.remove(self.cy);
                    self.cy -= 1;
                    self.cx = self.line_len();
                    self.lines[self.cy].extend(line);
                    self.modified = true;
                }
            }
            KeyCode::Delete => {
                if self.cx < self.line_len() {
                    self.lines[self.cy].remove(self.cx);
                    self.modified = true;
                } else if self.cy + 1 < self.lines.len() {
                    let next = self.lines.remove(self.cy + 1);
                    self.lines[self.cy].extend(next);
                    self.modified = true;
                }
            }
            KeyCode::Left => {
                if self.cx > 0 {
                    self.cx -= 1;
                } else if self.cy > 0 {
                    self.cy -= 1;
                    self.cx = self.line_len();
                }
            }
            KeyCode::Right => {
                if self.cx < self.line_len() {
                    self.cx += 1;
                } else if self.cy + 1 < self.lines.len() {
                    self.cy += 1;
                    self.cx = 0;
                }
            }
            KeyCode::Up => self.cy = self.cy.saturating_sub(1),
            KeyCode::Down => self.cy = (self.cy + 1).min(self.lines.len() - 1),
            KeyCode::PageUp => self.cy = self.cy.saturating_sub(self.text_rows()),
            KeyCode::PageDown => self.cy = (self.cy + self.text_rows()).min(self.lines.len() - 1),
            KeyCode::Home => self.cx = 0,
            KeyCode::End => self.cx = self.line_len(),
            KeyCode::Escape => {}
        }
        self.cx = self.cx.min(self.line_len());
        true
    }

    fn insert(&mut self, c: char) {
        self.lines[self.cy].insert(self.cx, c);
        self.cx += 1;
        self.modified = true;
    }

    fn scroll(&mut self) {
        let h = self.text_rows();
        if self.cy < self.top {
            self.top = self.cy;
        } else if self.cy >= self.top + h {
            self.top = self.cy + 1 - h;
        }
        if self.cx < self.left {
            self.left = self.cx;
        } else if self.cx >= self.left + self.cols {
            self.left = self.cx + 1 - self.cols;
        }
    }

    fn render(&mut self) {
        self.scroll();
        let mut out = String::from(ansi::HIDE_CURSOR);
        for r in 0..self.text_rows() {
            out.push_str(&ansi::goto(r as u32 + 1, 1));
            match self.lines.get(self.top + r) {
                Some(line) => out.extend(line.iter().skip(self.left).take(self.cols)),
                None => out.push('~'),
            }
            out.push_str(ansi::CLEAR_LINE);
        }
        let name = format!(
            " {}{}  L {}, C {}  — {}",
            self.path,
            if self.modified { " [modificado]" } else { "" },
            self.cy + 1,
            self.cx + 1,
            self.status
        );
        let bar: String = name.chars().chain(std::iter::repeat(' ')).take(self.cols - 1).collect();
        out.push_str(&ansi::goto(self.rows as u32, 1));
        out.push_str(ansi::INVERSE);
        out.push_str(&bar);
        out.push_str(ansi::RESET);
        out.push_str(&ansi::goto(
            (self.cy - self.top) as u32 + 1,
            (self.cx - self.left) as u32 + 1,
        ));
        out.push_str(ansi::SHOW_CURSOR);
        term::write(&out);
    }
}

impl App for Edit {
    fn run() -> Result<(), String> {
        let args = env::args();
        let Some(path) = args.get(1) else {
            println!("uso: edit arquivo");
            process::exit(2);
        };
        let mut ed = match Editor::open(path) {
            Ok(e) => e,
            Err(e) => {
                println!("edit: {e}");
                process::exit(1);
            }
        };
        term::write(&format!("{}{}", ansi::CLEAR, ansi::HOME));
        loop {
            ed.render();
            match term::read_key() {
                Some(k) if ed.key(k) => {}
                _ => break,
            }
        }
        term::write(&format!("{}{}{}", ansi::CLEAR, ansi::HOME, ansi::SHOW_CURSOR));
        Ok(())
    }
}

sora_sdk::export_app!(Edit);
