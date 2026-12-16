//! Calculadora: expressão com parênteses, `^`, `%`, `√`; teclado e mouse.
//!
//! A expressão é guardada em ASCII (`*` e `/`) e mostrada com `×` e `÷`. O resultado de `=` vira o
//! início da próxima expressão se a próxima tecla for um operador; um dígito começa do zero.

use sora_ui::kit::{Align, Canvas, Color, Fonts, Rect, Theme, Weight};

use crate::host::Host;
use crate::input::{Input, hid};
use crate::widgets::{ButtonStyle, button};
use crate::{Flow, Window};

// --- Avaliação ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CalcError {
    Syntax,
    DivByZero,
    Domain,
    Overflow,
}

impl CalcError {
    pub fn message(self) -> &'static str {
        match self {
            CalcError::Syntax => "Expressão inválida",
            CalcError::DivByZero => "Divisão por zero",
            CalcError::Domain => "Fora do domínio",
            CalcError::Overflow => "Número grande demais",
        }
    }
}

struct Parser<'a> {
    s: &'a [char],
    i: usize,
    depth: u32,
}

impl Parser<'_> {
    fn peek(&self) -> Option<char> {
        self.s.get(self.i).copied()
    }

    fn eat(&mut self, c: char) -> bool {
        if self.peek() == Some(c) {
            self.i += 1;
            true
        } else {
            false
        }
    }

    fn expr(&mut self) -> Result<f64, CalcError> {
        let mut v = self.term()?;
        loop {
            if self.eat('+') {
                v += self.term()?;
            } else if self.eat('-') {
                v -= self.term()?;
            } else {
                return Ok(v);
            }
        }
    }

    fn term(&mut self) -> Result<f64, CalcError> {
        let mut v = self.power()?;
        loop {
            if self.eat('*') {
                v *= self.power()?;
            } else if self.eat('/') {
                let d = self.power()?;
                if d == 0.0 {
                    return Err(CalcError::DivByZero);
                }
                v /= d;
            } else {
                return Ok(v);
            }
        }
    }

    fn power(&mut self) -> Result<f64, CalcError> {
        let base = self.unary()?;
        if self.eat('^') {
            let e = self.power()?; // associa à direita
            if base == 0.0 && e < 0.0 {
                return Err(CalcError::DivByZero);
            }
            let v = base.powf(e);
            if v.is_nan() {
                return Err(CalcError::Domain);
            }
            return Ok(v);
        }
        Ok(base)
    }

    fn unary(&mut self) -> Result<f64, CalcError> {
        if self.eat('-') {
            return Ok(-self.unary()?);
        }
        if self.eat('+') {
            return self.unary();
        }
        let mut v = self.primary()?;
        while self.eat('%') {
            v /= 100.0;
        }
        Ok(v)
    }

    fn primary(&mut self) -> Result<f64, CalcError> {
        if self.eat('(') {
            self.depth += 1;
            if self.depth > 64 {
                return Err(CalcError::Syntax);
            }
            let v = self.expr()?;
            self.depth -= 1;
            return if self.eat(')') { Ok(v) } else { Err(CalcError::Syntax) };
        }
        if self.eat('√') {
            let v = self.unary()?;
            return if v < 0.0 { Err(CalcError::Domain) } else { Ok(v.sqrt()) };
        }
        let start = self.i;
        while matches!(self.peek(), Some(c) if c.is_ascii_digit() || c == '.') {
            self.i += 1;
        }
        if self.i == start {
            return Err(CalcError::Syntax);
        }
        let text: String = self.s[start..self.i].iter().collect();
        text.parse::<f64>().map_err(|_| CalcError::Syntax)
    }
}

/// Avalia uma expressão (ASCII com `√`).
pub fn eval(expr: &str) -> Result<f64, CalcError> {
    let chars: Vec<char> = expr.chars().filter(|c| !c.is_whitespace()).collect();
    if chars.is_empty() {
        return Err(CalcError::Syntax);
    }
    let mut p = Parser { s: &chars, i: 0, depth: 0 };
    let v = p.expr()?;
    if p.i != chars.len() {
        return Err(CalcError::Syntax);
    }
    if !v.is_finite() {
        return Err(CalcError::Overflow);
    }
    Ok(v)
}

/// Número para mostrar: até 12 algarismos significativos, sem zeros sobrando; notação científica
/// para valores muito grandes ou pequenos.
pub fn format_number(v: f64) -> String {
    if v == 0.0 {
        return "0".into();
    }
    let sci = format!("{:.11e}", v.abs());
    let (mant, exp) = sci.split_once('e').expect("formato científico");
    let exp: i32 = exp.parse().expect("expoente");
    let digits: String = mant.chars().filter(|c| *c != '.').collect();
    let digits = digits.trim_end_matches('0');
    let digits = if digits.is_empty() { "0" } else { digits };
    let sign = if v < 0.0 { "-" } else { "" };
    if !(-6..=15).contains(&exp) {
        let (first, rest) = digits.split_at(1);
        let m = if rest.is_empty() { first.to_string() } else { format!("{first}.{rest}") };
        return format!("{sign}{m}e{exp}");
    }
    let body = if exp >= 0 {
        let int_len = exp as usize + 1;
        if digits.len() <= int_len {
            format!("{digits}{}", "0".repeat(int_len - digits.len()))
        } else {
            format!("{}.{}", &digits[..int_len], &digits[int_len..])
        }
    } else {
        format!("0.{}{digits}", "0".repeat((-exp - 1) as usize))
    };
    format!("{sign}{body}")
}

// --- Estado e interface ----------------------------------------------------------------------

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Key {
    Clear,
    Back,
    Char(char),
    Equals,
    Negate,
}

const PAD: &[[(&str, Key); 4]] = &[
    [("C", Key::Clear), ("⌫", Key::Back), ("(", Key::Char('(')), (")", Key::Char(')'))],
    [("√", Key::Char('√')), ("^", Key::Char('^')), ("%", Key::Char('%')), ("÷", Key::Char('/'))],
    [("7", Key::Char('7')), ("8", Key::Char('8')), ("9", Key::Char('9')), ("×", Key::Char('*'))],
    [("4", Key::Char('4')), ("5", Key::Char('5')), ("6", Key::Char('6')), ("−", Key::Char('-'))],
    [("1", Key::Char('1')), ("2", Key::Char('2')), ("3", Key::Char('3')), ("+", Key::Char('+'))],
    [("±", Key::Negate), ("0", Key::Char('0')), (".", Key::Char('.')), ("=", Key::Equals)],
];

const W: i32 = 320;
const H: i32 = 480;
const DISPLAY_H: i32 = 120;

pub struct Calc {
    expr: String,
    /// Último resultado (ou mensagem de erro) mostrado depois de `=`.
    result: Option<Result<f64, CalcError>>,
    /// Expressão que gerou `result` (linha pequena em cima).
    last_expr: String,
    hot: Option<(usize, usize)>,
    down: Option<(usize, usize)>,
}

impl Default for Calc {
    fn default() -> Self {
        Self::new()
    }
}

impl Calc {
    pub fn new() -> Self {
        Self { expr: String::new(), result: None, last_expr: String::new(), hot: None, down: None }
    }

    /// Texto grande do visor.
    pub fn display(&self) -> String {
        match &self.result {
            Some(Ok(v)) => format_number(*v),
            Some(Err(e)) => e.message().into(),
            None if self.expr.is_empty() => "0".into(),
            None => pretty(&self.expr),
        }
    }

    fn press(&mut self, k: Key, host: &dyn Host) {
        match k {
            Key::Clear => {
                self.expr.clear();
                self.result = None;
                self.last_expr.clear();
            }
            Key::Back => {
                if self.result.is_some() {
                    self.result = None;
                } else {
                    self.expr.pop();
                }
            }
            Key::Negate => {
                self.fold_result();
                // Troca o sinal do número digitado por último (ou do resultado).
                let at = self.expr.rfind(|c: char| !(c.is_ascii_digit() || c == '.')).map_or(0, |i| i + 1);
                if self.expr[..at].ends_with("(-") {
                    self.expr.replace_range(at - 2..at, "");
                } else if self.expr.is_empty() || at == self.expr.len() && at == 0 {
                    self.expr.insert(0, '-');
                } else {
                    self.expr.insert_str(at, "(-");
                    // O parêntese fecha quando o número acaba (agora).
                    self.expr.push(')');
                }
            }
            Key::Equals => {
                if self.expr.is_empty() {
                    return;
                }
                let r = eval(&balanced(&self.expr));
                host.log(&match &r {
                    Ok(v) => format!("calc: {} = {}", pretty(&self.expr), format_number(*v)),
                    Err(e) => format!("calc: {} = erro: {}", pretty(&self.expr), e.message()),
                });
                self.last_expr = pretty(&self.expr);
                self.result = Some(r);
            }
            Key::Char(c) => {
                if self.result.is_some() {
                    if c.is_ascii_digit() || c == '.' || c == '(' || c == '√' {
                        self.expr.clear();
                        self.result = None;
                    } else {
                        self.fold_result();
                    }
                }
                if self.expr.chars().count() < 120 {
                    self.expr.push(c);
                }
            }
        }
    }

    /// O resultado vira o começo da expressão.
    fn fold_result(&mut self) {
        match self.result.take() {
            Some(Ok(v)) => self.expr = format_number(v).replace('e', "*10^"),
            Some(Err(_)) => self.expr.clear(),
            None => {}
        }
    }

    fn key_for(ch: char, code: u32) -> Option<Key> {
        Some(match (code, ch) {
            (hid::ENTER | hid::KEYPAD_ENTER, _) => Key::Equals,
            (hid::BACKSPACE, _) => Key::Back,
            (hid::ESC, _) | (_, 'c') | (_, 'C') => Key::Clear,
            (_, '=') => Key::Equals,
            (_, 'x') | (_, 'X') => Key::Char('*'),
            (_, ',') => Key::Char('.'),
            (_, '0'..='9' | '.' | '+' | '-' | '*' | '/' | '(' | ')' | '%' | '^') => Key::Char(ch),
            _ => return None,
        })
    }

    fn cell(x: i32, y: i32) -> Option<(usize, usize)> {
        let r = pad_rect();
        if !r.contains(x, y) {
            return None;
        }
        let (cw, ch) = (r.w / 4, r.h / PAD.len() as i32);
        Some((((y - r.y) / ch) as usize, ((x - r.x) / cw) as usize))
    }
}

fn pad_rect() -> Rect {
    Rect::new(12, DISPLAY_H + 12, W - 24, H - DISPLAY_H - 24)
}

fn cell_rect(row: usize, col: usize) -> Rect {
    let r = pad_rect();
    let (cw, ch) = (r.w / 4, r.h / PAD.len() as i32);
    Rect::new(r.x + col as i32 * cw + 3, r.y + row as i32 * ch + 3, cw - 6, ch - 6)
}

/// Expressão ASCII → texto com `×`, `÷`, `−`.
fn pretty(e: &str) -> String {
    e.chars()
        .map(|c| match c {
            '*' => '×',
            '/' => '÷',
            '-' => '−',
            c => c,
        })
        .collect()
}

/// Fecha parênteses que ficaram abertos.
fn balanced(e: &str) -> String {
    let open = e.matches('(').count().saturating_sub(e.matches(')').count());
    format!("{e}{}", ")".repeat(open))
}

impl Window for Calc {
    fn title(&self) -> String {
        "Calculadora".into()
    }

    fn size(&self) -> (u32, u32) {
        (W as u32, H as u32)
    }

    fn event(&mut self, ev: Input, host: &mut dyn Host) -> Flow {
        match ev {
            Input::Close => Flow::Quit,
            Input::Key { code, ch, ctrl, alt, .. } => {
                if ctrl || alt {
                    return Flow::Idle;
                }
                match Self::key_for(ch.unwrap_or('\0'), code) {
                    Some(k) => {
                        self.press(k, host);
                        Flow::Redraw
                    }
                    None => Flow::Idle,
                }
            }
            Input::PointerMove { x, y } => {
                let hot = Self::cell(x, y);
                if hot != self.hot {
                    self.hot = hot;
                    Flow::Redraw
                } else {
                    Flow::Idle
                }
            }
            Input::PointerDown { x, y, button: 1 } => {
                self.down = Self::cell(x, y);
                self.hot = self.down;
                Flow::Redraw
            }
            Input::PointerUp { x, y, button: 1 } => {
                let down = self.down.take();
                if let (Some(d), Some(u)) = (down, Self::cell(x, y))
                    && d == u
                {
                    self.press(PAD[u.0][u.1].1, host);
                }
                Flow::Redraw
            }
            _ => Flow::Idle,
        }
    }

    fn draw(&mut self, cv: &mut Canvas, fonts: &mut Fonts, t: &Theme, _host: &dyn Host) {
        cv.fill_rect(cv.bounds(), t.surface);
        // Visor.
        let d = Rect::new(12, 12, W - 24, DISPLAY_H - 12);
        cv.fill_rrect(d, 12, t.surface2);
        let small = if self.result.is_some() { format!("{} =", self.last_expr) } else { String::new() };
        let small = fonts.fit(Weight::Regular, 14.0, &small, d.w - 24);
        fonts.draw_in(cv, Rect::new(d.x + 12, d.y + 8, d.w - 24, 24), Align::Right, Weight::Regular, 14.0, &small, t.dim);
        let text = self.display();
        let is_err = matches!(self.result, Some(Err(_)));
        let mut size = 40.0;
        while size > 18.0 && fonts.measure(Weight::SemiBold, size, &text) > d.w - 24 {
            size -= 2.0;
        }
        // Expressão longa: mostra o final (onde se digita).
        let shown = if fonts.measure(Weight::SemiBold, size, &text) > d.w - 24 {
            let mut s: String = text.chars().rev().take(24).collect::<Vec<_>>().into_iter().rev().collect();
            while fonts.measure(Weight::SemiBold, size, &s) > d.w - 24 && s.chars().count() > 1 {
                s.remove(0);
            }
            s
        } else {
            text
        };
        let col = if is_err { t.danger } else { t.text };
        fonts.draw_in(cv, Rect::new(d.x + 12, d.y + 34, d.w - 24, d.h - 44), Align::Right, Weight::SemiBold, size, &shown, col);
        // Teclas.
        for (r, row) in PAD.iter().enumerate() {
            for (c, (label, key)) in row.iter().enumerate() {
                let style = match key {
                    Key::Equals => ButtonStyle::Accent,
                    Key::Char(ch) if !ch.is_ascii_digit() && *ch != '.' => ButtonStyle::Ghost,
                    Key::Clear | Key::Back => ButtonStyle::Ghost,
                    _ => ButtonStyle::Normal,
                };
                let rect = cell_rect(r, c);
                if style == ButtonStyle::Ghost {
                    cv.fill_rrect(rect, 9, t.surface2.mix(t.surface, 0.55));
                }
                let hot = self.hot == Some((r, c));
                let down = hot && self.down == Some((r, c));
                button(cv, fonts, t, rect, label, style, hot, down);
            }
        }
        let _ = Color::rgb(0, 0, 0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct NoHost;
    impl Host for NoHost {
        fn wall_secs(&self) -> u64 {
            0
        }
        fn monotonic_ms(&self) -> u64 {
            0
        }
    }

    fn type_keys(c: &mut Calc, s: &str) {
        for ch in s.chars() {
            let code = if ch == '\n' { hid::ENTER } else { 0 };
            let ev = Input::Key { code, ch: Some(ch), shift: false, ctrl: false, alt: false };
            c.event(ev, &mut NoHost);
        }
    }

    #[test]
    fn evaluates_with_precedence_and_functions() {
        assert_eq!(eval("2+3*4"), Ok(14.0));
        assert_eq!(eval("(1+2)*3"), Ok(9.0));
        assert_eq!(eval("2^3^2"), Ok(512.0));
        assert_eq!(eval("-3+5"), Ok(2.0));
        assert_eq!(eval("-(-3)"), Ok(3.0));
        assert_eq!(eval("50%"), Ok(0.5));
        assert_eq!(eval("200*10%"), Ok(20.0));
        assert_eq!(eval("√16"), Ok(4.0));
        assert_eq!(eval("√(9+16)"), Ok(5.0));
        assert_eq!(eval("1/0"), Err(CalcError::DivByZero));
        assert_eq!(eval("√(0-4)"), Err(CalcError::Domain));
        assert_eq!(eval("2+"), Err(CalcError::Syntax));
        assert_eq!(eval("(2+3"), Err(CalcError::Syntax));
        assert_eq!(eval(""), Err(CalcError::Syntax));
        assert_eq!(eval("9^999"), Err(CalcError::Overflow));
    }

    #[test]
    fn formats_numbers() {
        assert_eq!(format_number(0.1 + 0.2), "0.3");
        assert_eq!(format_number(1.0 / 3.0), "0.333333333333");
        assert_eq!(format_number(2.5), "2.5");
        assert_eq!(format_number(-42.0), "-42");
        assert_eq!(format_number(1e15), "1000000000000000");
        assert_eq!(format_number(1.5e20), "1.5e20");
        assert_eq!(format_number(0.00000012), "1.2e-7");
        assert_eq!(format_number(0.0001), "0.0001");
        assert_eq!(format_number(123456.789), "123456.789");
    }

    #[test]
    fn keyboard_session() {
        let mut c = Calc::new();
        type_keys(&mut c, "7*6\n");
        assert_eq!(c.display(), "42");
        // Operador continua do resultado; dígito começa de novo.
        type_keys(&mut c, "+8\n");
        assert_eq!(c.display(), "50");
        type_keys(&mut c, "3");
        assert_eq!(c.display(), "3");
        type_keys(&mut c, "/0\n");
        assert_eq!(c.display(), "Divisão por zero");
        type_keys(&mut c, "c");
        assert_eq!(c.display(), "0");
        // Parêntese aberto é fechado no `=`.
        type_keys(&mut c, "2*(3+4\n");
        assert_eq!(c.display(), "14");
    }

    #[test]
    fn negate_and_backspace() {
        let mut c = Calc::new();
        type_keys(&mut c, "5");
        c.press(Key::Negate, &NoHost);
        assert_eq!(c.expr, "(-5)");
        c.press(Key::Equals, &NoHost);
        assert_eq!(c.display(), "-5");
        c.press(Key::Clear, &NoHost);
        type_keys(&mut c, "12");
        c.press(Key::Back, &NoHost);
        assert_eq!(c.display(), "1");
    }

    #[test]
    fn mouse_click_presses_key() {
        let mut c = Calc::new();
        let click = |c: &mut Calc, row: usize, col: usize| {
            let r = cell_rect(row, col);
            let (x, y) = (r.x + r.w / 2, r.y + r.h / 2);
            c.event(Input::PointerDown { x, y, button: 1 }, &mut NoHost);
            c.event(Input::PointerUp { x, y, button: 1 }, &mut NoHost);
        };
        click(&mut c, 2, 0); // 7
        click(&mut c, 2, 3); // ×
        click(&mut c, 3, 1); // 5
        click(&mut c, 5, 3); // =
        assert_eq!(c.display(), "35");
        // Soltar em outra tecla não aciona nada.
        let a = cell_rect(4, 0);
        let b = cell_rect(4, 1);
        c.event(Input::PointerDown { x: a.x + 3, y: a.y + 3, button: 1 }, &mut NoHost);
        c.event(Input::PointerUp { x: b.x + 3, y: b.y + 3, button: 1 }, &mut NoHost);
        assert_eq!(c.display(), "35");
    }

    #[test]
    fn draws_something() {
        let mut c = Calc::new();
        type_keys(&mut c, "1+2");
        let (w, h) = c.size();
        let mut px = vec![0u8; (w * h * 4) as usize];
        let mut cv = Canvas::new(&mut px, w, h);
        let mut fonts = Fonts::new();
        c.draw(&mut cv, &mut fonts, &Theme::dark(), &NoHost);
        let distinct: std::collections::HashSet<[u8; 4]> =
            px.chunks_exact(4).map(|p| [p[0], p[1], p[2], p[3]]).collect();
        assert!(distinct.len() > 10, "janela quase uniforme: {} cores", distinct.len());
    }
}
