//! Léxico e parser do `sh` (subconjunto POSIX): listas, `&&`/`||`, pipes, redirecionamentos,
//! `if`/`while`/`until`/`for`/`case`, grupos, subshells, funções, `$var`, `${..}`, `$(..)`, crases.
//!
//! Também: heredocs (`<<`, `<<-`, delimitador com aspas = sem expansão) e aritmética `$((..))`.
//!
//! Não suporta: here-strings (`<<<`) e `&` em segundo plano (roda no primeiro plano).

use crate::ast::*;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ParseError {
    /// O texto acabou no meio de uma construção (`if` sem `fi`, aspas abertas...): o terminal
    /// pode pedir mais linhas.
    Incomplete,
    Syntax(String),
}

fn syntax<T>(m: impl Into<String>) -> Result<T, ParseError> {
    Err(ParseError::Syntax(m.into()))
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Op {
    Pipe,
    AndIf,
    OrIf,
    Amp,
    Semi,
    DSemi,
    LParen,
    RParen,
    Less,
    Great,
    DGreat,
    GreatAnd,
    LessAnd,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Tok {
    Word(Word),
    Op(Op),
    /// Número colado em `<`/`>` (`2>`).
    IoNum(u32),
    /// Corpo de um heredoc (preenchido quando o lexer chega ao fim da linha do `<<`).
    Here(Word),
    Newline,
}

struct Lexer {
    c: Vec<char>,
    i: usize,
}

impl Lexer {
    fn peek(&self) -> Option<char> {
        self.c.get(self.i).copied()
    }
    fn peek_at(&self, n: usize) -> Option<char> {
        self.c.get(self.i + n).copied()
    }

    fn tokens(&mut self) -> Result<Vec<Tok>, ParseError> {
        let mut out = Vec::new();
        // heredocs da linha atual: (posição do token, delimitador, `<<-`, delimitador entre aspas)
        let mut pending: Vec<(usize, String, bool, bool)> = Vec::new();
        loop {
            // espaços e continuação de linha
            while let Some(ch) = self.peek() {
                if ch == ' ' || ch == '\t' || ch == '\r' {
                    self.i += 1;
                } else if ch == '\\' && self.peek_at(1) == Some('\n') {
                    self.i += 2;
                } else {
                    break;
                }
            }
            let Some(ch) = self.peek() else {
                if pending.is_empty() {
                    break;
                }
                return Err(ParseError::Incomplete);
            };
            if ch == '#' {
                while self.peek().is_some_and(|c| c != '\n') {
                    self.i += 1;
                }
                continue;
            }
            if ch == '\n' {
                self.i += 1;
                out.push(Tok::Newline);
                for (at, delim, strip, quoted) in core::mem::take(&mut pending) {
                    out[at] = Tok::Here(self.heredoc_body(&delim, strip, quoted)?);
                }
                continue;
            }
            if ch == '<' && self.peek_at(1) == Some('<') {
                if self.peek_at(2) == Some('<') {
                    return syntax("here-string (<<<) não é suportada");
                }
                self.i += 2;
                let strip = self.peek() == Some('-');
                if strip {
                    self.i += 1;
                }
                while self.peek().is_some_and(|c| c == ' ' || c == '\t') {
                    self.i += 1;
                }
                let w = self.word()?;
                let mut delim = String::new();
                let mut quoted = false;
                for p in &w.parts {
                    match p {
                        Part::Lit(s) => delim.push_str(s),
                        Part::Quoted(s) => {
                            quoted = true;
                            delim.push_str(s);
                        }
                        _ => return syntax("o delimitador do heredoc deve ser texto"),
                    }
                }
                if delim.is_empty() {
                    return syntax("heredoc sem delimitador");
                }
                pending.push((out.len(), delim, strip, quoted));
                out.push(Tok::Here(Word::default()));
                continue;
            }
            if let Some(op) = self.operator() {
                out.push(Tok::Op(op));
                continue;
            }
            // número colado em redirecionamento
            if ch.is_ascii_digit() {
                let mut j = self.i;
                while self.c.get(j).is_some_and(|c| c.is_ascii_digit()) {
                    j += 1;
                }
                if matches!(self.c.get(j), Some('<' | '>')) {
                    let n: u32 = self.c[self.i..j].iter().collect::<String>().parse().unwrap_or(0);
                    self.i = j;
                    out.push(Tok::IoNum(n));
                    continue;
                }
            }
            out.push(Tok::Word(self.word()?));
        }
        Ok(out)
    }

    fn operator(&mut self) -> Option<Op> {
        let (a, b) = (self.peek()?, self.peek_at(1));
        let (op, n) = match (a, b) {
            ('&', Some('&')) => (Op::AndIf, 2),
            ('|', Some('|')) => (Op::OrIf, 2),
            (';', Some(';')) => (Op::DSemi, 2),
            ('>', Some('>')) => (Op::DGreat, 2),
            ('>', Some('&')) => (Op::GreatAnd, 2),
            ('<', Some('&')) => (Op::LessAnd, 2),
            ('|', _) => (Op::Pipe, 1),
            ('&', _) => (Op::Amp, 1),
            (';', _) => (Op::Semi, 1),
            ('(', _) => (Op::LParen, 1),
            (')', _) => (Op::RParen, 1),
            ('<', _) => (Op::Less, 1),
            ('>', _) => (Op::Great, 1),
            _ => return None,
        };
        self.i += n;
        Some(op)
    }

    fn is_break(c: char) -> bool {
        matches!(c, ' ' | '\t' | '\n' | '\r' | '|' | '&' | ';' | '(' | ')' | '<' | '>')
    }

    fn word(&mut self) -> Result<Word, ParseError> {
        let mut parts: Vec<Part> = Vec::new();
        let mut lit = String::new();
        macro_rules! flush {
            () => {
                if !lit.is_empty() {
                    parts.push(Part::Lit(core::mem::take(&mut lit)));
                }
            };
        }
        while let Some(ch) = self.peek() {
            if Self::is_break(ch) {
                break;
            }
            match ch {
                '\'' => {
                    flush!();
                    self.i += 1;
                    let mut s = String::new();
                    loop {
                        match self.peek() {
                            None => return Err(ParseError::Incomplete),
                            Some('\'') => {
                                self.i += 1;
                                break;
                            }
                            Some(c) => {
                                s.push(c);
                                self.i += 1;
                            }
                        }
                    }
                    parts.push(Part::Quoted(s));
                }
                '"' => {
                    flush!();
                    self.i += 1;
                    self.double_quoted(&mut parts, true)?;
                }
                '\\' => {
                    self.i += 1;
                    match self.peek() {
                        None => return Err(ParseError::Incomplete),
                        Some('\n') => self.i += 1,
                        Some(c) => {
                            flush!();
                            parts.push(Part::Quoted(c.to_string()));
                            self.i += 1;
                        }
                    }
                }
                '$' => {
                    if let Some(p) = self.dollar(false)? {
                        flush!();
                        parts.push(p);
                    } else {
                        lit.push('$');
                        self.i += 1;
                    }
                }
                '`' => {
                    flush!();
                    let src = self.backtick()?;
                    parts.push(Part::Cmd { src, quoted: false });
                }
                c => {
                    lit.push(c);
                    self.i += 1;
                }
            }
        }
        flush!();
        Ok(Word { parts })
    }

    /// Lê as linhas do corpo de um heredoc até a linha do delimitador (já consumida).
    fn heredoc_body(&mut self, delim: &str, strip: bool, quoted: bool) -> Result<Word, ParseError> {
        let mut body = String::new();
        loop {
            if self.i >= self.c.len() {
                return Err(ParseError::Incomplete);
            }
            let start = self.i;
            while self.peek().is_some_and(|c| c != '\n') {
                self.i += 1;
            }
            let had_nl = self.peek().is_some();
            let mut line: String = self.c[start..self.i].iter().collect();
            if had_nl {
                self.i += 1;
            }
            if line.ends_with('\r') {
                line.pop();
            }
            if strip {
                line = line.trim_start_matches('\t').to_string();
            }
            if line == delim {
                break;
            }
            if !had_nl {
                return Err(ParseError::Incomplete);
            }
            body.push_str(&line);
            body.push('\n');
        }
        if quoted {
            return Ok(Word { parts: vec![Part::Quoted(body)] });
        }
        let mut sub = Lexer { c: body.chars().collect(), i: 0 };
        let mut parts = Vec::new();
        sub.double_quoted(&mut parts, false)?;
        Ok(Word { parts })
    }

    /// Texto entre aspas duplas. Com `until_quote` falso (heredoc, `$((..))`) vai até o fim do
    /// texto e `"` é literal.
    fn double_quoted(&mut self, parts: &mut Vec<Part>, until_quote: bool) -> Result<(), ParseError> {
        let mut s = String::new();
        loop {
            let Some(c) = self.peek() else {
                if until_quote {
                    return Err(ParseError::Incomplete);
                }
                break;
            };
            match c {
                '"' if until_quote => {
                    self.i += 1;
                    break;
                }
                '\\' => match self.peek_at(1) {
                    Some(n @ ('$' | '`' | '"' | '\\')) => {
                        s.push(n);
                        self.i += 2;
                    }
                    Some('\n') => self.i += 2,
                    _ => {
                        s.push('\\');
                        self.i += 1;
                    }
                },
                '$' => match self.dollar(true)? {
                    Some(p) => {
                        if !s.is_empty() {
                            parts.push(Part::Quoted(core::mem::take(&mut s)));
                        }
                        parts.push(p);
                    }
                    None => {
                        s.push('$');
                        self.i += 1;
                    }
                },
                '`' => {
                    if !s.is_empty() {
                        parts.push(Part::Quoted(core::mem::take(&mut s)));
                    }
                    let src = self.backtick()?;
                    parts.push(Part::Cmd { src, quoted: true });
                }
                c => {
                    s.push(c);
                    self.i += 1;
                }
            }
        }
        // `""` vira um campo vazio (Quoted vazio)
        parts.push(Part::Quoted(s));
        Ok(())
    }

    fn backtick(&mut self) -> Result<String, ParseError> {
        self.i += 1;
        let mut s = String::new();
        loop {
            match self.peek() {
                None => return Err(ParseError::Incomplete),
                Some('`') => {
                    self.i += 1;
                    return Ok(s);
                }
                Some('\\') if matches!(self.peek_at(1), Some('`' | '\\' | '$')) => {
                    s.push(self.peek_at(1).unwrap());
                    self.i += 2;
                }
                Some(c) => {
                    s.push(c);
                    self.i += 1;
                }
            }
        }
    }

    /// Em `$((`: lê até o `))` que fecha e vira `Part::Arith`.
    fn arith(&mut self, quoted: bool) -> Result<Option<Part>, ParseError> {
        self.i += 3;
        let start = self.i;
        let mut depth = 0usize;
        loop {
            let Some(c) = self.peek() else { return Err(ParseError::Incomplete) };
            match c {
                '(' => depth += 1,
                ')' if depth > 0 => depth -= 1,
                ')' => {
                    if self.peek_at(1) == Some(')') {
                        break;
                    }
                    return syntax("esperado '))' ao fim de $((..))");
                }
                _ => {}
            }
            self.i += 1;
        }
        let text: String = self.c[start..self.i].iter().collect();
        self.i += 2;
        let mut sub = Lexer { c: text.chars().collect(), i: 0 };
        let mut parts = Vec::new();
        sub.double_quoted(&mut parts, false)?;
        Ok(Some(Part::Arith { expr: Word { parts }, quoted }))
    }

    /// Em `$`; `None` = `$` literal (nada de nome depois).
    fn dollar(&mut self, quoted: bool) -> Result<Option<Part>, ParseError> {
        match self.peek_at(1) {
            Some('(') => {
                if self.peek_at(2) == Some('(') {
                    return self.arith(quoted);
                }
                self.i += 2;
                let start = self.i;
                let mut depth = 1;
                while depth > 0 {
                    let Some(c) = self.peek() else { return Err(ParseError::Incomplete) };
                    match c {
                        '(' => depth += 1,
                        ')' => depth -= 1,
                        '\'' => {
                            self.i += 1;
                            while self.peek().is_some_and(|c| c != '\'') {
                                self.i += 1;
                            }
                            if self.peek().is_none() {
                                return Err(ParseError::Incomplete);
                            }
                        }
                        '"' => {
                            self.i += 1;
                            while self.peek().is_some_and(|c| c != '"') {
                                if self.peek() == Some('\\') {
                                    self.i += 1;
                                }
                                self.i += 1;
                            }
                            if self.peek().is_none() {
                                return Err(ParseError::Incomplete);
                            }
                        }
                        '\\' => self.i += 1,
                        _ => {}
                    }
                    self.i += 1;
                }
                let src: String = self.c[start..self.i - 1].iter().collect();
                Ok(Some(Part::Cmd { src, quoted }))
            }
            Some('{') => {
                self.i += 2;
                let start = self.i;
                let mut depth = 1;
                while depth > 0 {
                    match self.peek() {
                        None => return Err(ParseError::Incomplete),
                        Some('{') => depth += 1,
                        Some('}') => depth -= 1,
                        _ => {}
                    }
                    self.i += 1;
                }
                let body: String = self.c[start..self.i - 1].iter().collect();
                Ok(Some(parse_braced(&body, quoted)?))
            }
            Some(c) if c.is_ascii_alphabetic() || c == '_' => {
                self.i += 1;
                let start = self.i;
                while self.peek().is_some_and(|c| c.is_ascii_alphanumeric() || c == '_') {
                    self.i += 1;
                }
                Ok(Some(Part::Var { name: self.c[start..self.i].iter().collect(), op: None, quoted }))
            }
            Some(c) if c.is_ascii_digit() || matches!(c, '?' | '#' | '@' | '*' | '$' | '!') => {
                self.i += 2;
                Ok(Some(Part::Var { name: c.to_string(), op: None, quoted }))
            }
            _ => Ok(None),
        }
    }
}

/// Corpo de `${...}`.
fn parse_braced(body: &str, quoted: bool) -> Result<Part, ParseError> {
    if let Some(name) = body.strip_prefix('#') {
        if !name.is_empty() {
            return Ok(Part::Var { name: name.to_string(), op: Some(VarOp::Length), quoted });
        }
    }
    let end = body
        .char_indices()
        .find(|&(i, c)| !(c.is_ascii_alphanumeric() || c == '_') || (i == 0 && !(c.is_ascii_alphabetic() || c == '_' || c.is_ascii_digit() || matches!(c, '?' | '#' | '@' | '*'))))
        .map_or(body.len(), |(i, _)| i);
    // nome especial de um caractere (`$?`, `$#`...)
    let end = if end == 0 && !body.is_empty() { body.chars().next().unwrap().len_utf8() } else { end };
    let (name, rest) = body.split_at(end);
    if name.is_empty() {
        return syntax("substituição inválida: ${}");
    }
    if rest.is_empty() {
        return Ok(Part::Var { name: name.to_string(), op: None, quoted });
    }
    let (colon, rest) = match rest.strip_prefix(':') {
        Some(r) => (true, r),
        None => (false, rest),
    };
    let mut ch = rest.chars();
    let kind = ch.next();
    let word_src = ch.as_str();
    let word = || -> Result<Word, ParseError> {
        // a palavra do operador segue as regras de aspas duplas, mas aceita espaços
        let mut lx = Lexer { c: word_src.chars().collect(), i: 0 };
        let mut parts = Vec::new();
        let mut lit = String::new();
        while let Some(c) = lx.peek() {
            match c {
                '$' => match lx.dollar(true)? {
                    Some(p) => {
                        if !lit.is_empty() {
                            parts.push(Part::Lit(core::mem::take(&mut lit)));
                        }
                        parts.push(p);
                    }
                    None => {
                        lit.push('$');
                        lx.i += 1;
                    }
                },
                _ => {
                    lit.push(c);
                    lx.i += 1;
                }
            }
        }
        if !lit.is_empty() {
            parts.push(Part::Quoted(lit));
        }
        Ok(Word { parts })
    };
    let op = match kind {
        Some('-') => VarOp::Default { colon, word: word()? },
        Some('=') => VarOp::Assign { colon, word: word()? },
        Some('+') => VarOp::Alt { colon, word: word()? },
        _ => return syntax(format!("operador não suportado em ${{{body}}}")),
    };
    Ok(Part::Var { name: name.to_string(), op: Some(op), quoted })
}

// --- Parser ------------------------------------------------------------------------------------

struct Parser {
    t: Vec<Tok>,
    i: usize,
}

const RESERVED: &[&str] = &[
    "if", "then", "elif", "else", "fi", "for", "in", "do", "done", "while", "until", "case", "esac",
    "{", "}", "!",
];

impl Parser {
    fn peek(&self) -> Option<&Tok> {
        self.t.get(self.i)
    }

    fn at_word(&self, w: &str) -> bool {
        matches!(self.peek(), Some(Tok::Word(x)) if x.plain() == Some(w))
    }

    fn at_op(&self, o: Op) -> bool {
        matches!(self.peek(), Some(Tok::Op(x)) if *x == o)
    }

    fn skip_newlines(&mut self) {
        while matches!(self.peek(), Some(Tok::Newline)) {
            self.i += 1;
        }
    }

    fn skip_separators(&mut self) {
        while matches!(self.peek(), Some(Tok::Newline) | Some(Tok::Op(Op::Semi))) {
            self.i += 1;
        }
    }

    fn expect_word(&mut self, w: &str) -> Result<(), ParseError> {
        if self.at_word(w) {
            self.i += 1;
            Ok(())
        } else if self.peek().is_none() {
            Err(ParseError::Incomplete)
        } else {
            syntax(format!("esperava '{w}'"))
        }
    }

    fn is_terminator(&self, stops: &[&str]) -> bool {
        match self.peek() {
            None => true,
            Some(Tok::Op(Op::RParen)) | Some(Tok::Op(Op::DSemi)) => true,
            Some(Tok::Word(w)) => w.plain().is_some_and(|p| stops.contains(&p)),
            _ => false,
        }
    }

    fn list(&mut self, stops: &[&str]) -> Result<List, ParseError> {
        let mut out = Vec::new();
        loop {
            self.skip_separators();
            if self.is_terminator(stops) {
                break;
            }
            out.push(self.and_or()?);
            match self.peek() {
                Some(Tok::Op(Op::Semi)) | Some(Tok::Newline) | Some(Tok::Op(Op::Amp)) => self.i += 1,
                _ => {}
            }
        }
        Ok(out)
    }

    fn and_or(&mut self) -> Result<AndOr, ParseError> {
        let first = self.pipeline()?;
        let mut rest = Vec::new();
        loop {
            let and = if self.at_op(Op::AndIf) {
                true
            } else if self.at_op(Op::OrIf) {
                false
            } else {
                break;
            };
            self.i += 1;
            self.skip_newlines();
            rest.push((and, self.pipeline()?));
        }
        Ok(AndOr { first, rest })
    }

    fn pipeline(&mut self) -> Result<Pipeline, ParseError> {
        let mut negate = false;
        if self.at_word("!") {
            self.i += 1;
            negate = true;
        }
        let mut cmds = vec![self.command()?];
        while self.at_op(Op::Pipe) {
            self.i += 1;
            self.skip_newlines();
            cmds.push(self.command()?);
        }
        Ok(Pipeline { negate, cmds })
    }

    fn command(&mut self) -> Result<Command, ParseError> {
        let Some(tok) = self.peek().cloned() else { return Err(ParseError::Incomplete) };
        let cmd = match &tok {
            Tok::Word(w) => match w.plain() {
                Some("if") => self.if_cmd()?,
                Some("while") | Some("until") => self.while_cmd()?,
                Some("for") => self.for_cmd()?,
                Some("case") => self.case_cmd()?,
                Some("{") => {
                    self.i += 1;
                    let l = self.list(&["}"])?;
                    self.expect_word("}")?;
                    Cmd::Group(l)
                }
                Some(p) if RESERVED.contains(&p) && p != "!" => {
                    return syntax(format!("'{p}' inesperado"));
                }
                _ => {
                    if let Some(f) = self.function()? {
                        f
                    } else {
                        return self.simple();
                    }
                }
            },
            Tok::Op(Op::LParen) => {
                self.i += 1;
                let l = self.list(&[])?;
                if !self.at_op(Op::RParen) {
                    return Err(ParseError::Incomplete);
                }
                self.i += 1;
                Cmd::Subshell(l)
            }
            Tok::Op(_) | Tok::IoNum(_) | Tok::Here(_) => return self.simple(),
            Tok::Newline => return syntax("comando esperado"),
        };
        let redirs = self.redirs()?;
        Ok(Command { cmd, redirs })
    }

    /// `nome() corpo`
    fn function(&mut self) -> Result<Option<Cmd>, ParseError> {
        let (Some(Tok::Word(w)), Some(Tok::Op(Op::LParen)), Some(Tok::Op(Op::RParen))) =
            (self.t.get(self.i), self.t.get(self.i + 1), self.t.get(self.i + 2))
        else {
            return Ok(None);
        };
        let Some(name) = w.plain() else { return Ok(None) };
        let name = name.to_string();
        self.i += 3;
        self.skip_newlines();
        let body = self.command()?;
        Ok(Some(Cmd::Func { name, body: Box::new(body) }))
    }

    fn if_cmd(&mut self) -> Result<Cmd, ParseError> {
        self.i += 1;
        let mut arms = Vec::new();
        let mut els = None;
        loop {
            let cond = self.list(&["then"])?;
            if cond.is_empty() && !self.at_word("then") {
                return Err(ParseError::Incomplete);
            }
            if cond.is_empty() {
                return syntax("condição vazia em 'if'");
            }
            self.expect_word("then")?;
            let body = self.list(&["elif", "else", "fi"])?;
            arms.push((cond, body));
            if self.at_word("elif") {
                self.i += 1;
            } else if self.at_word("else") {
                self.i += 1;
                els = Some(self.list(&["fi"])?);
                self.expect_word("fi")?;
                break;
            } else {
                self.expect_word("fi")?;
                break;
            }
        }
        Ok(Cmd::If { arms, els })
    }

    fn while_cmd(&mut self) -> Result<Cmd, ParseError> {
        let until = self.at_word("until");
        self.i += 1;
        let cond = self.list(&["do"])?;
        if cond.is_empty() && self.at_word("do") {
            return syntax("condição vazia em 'while'");
        }
        self.expect_word("do")?;
        let body = self.list(&["done"])?;
        self.expect_word("done")?;
        Ok(Cmd::While { cond, body, until })
    }

    fn for_cmd(&mut self) -> Result<Cmd, ParseError> {
        self.i += 1;
        let var = match self.peek() {
            Some(Tok::Word(w)) => w.plain().map(str::to_string),
            None => return Err(ParseError::Incomplete),
            _ => None,
        };
        let Some(var) = var.filter(|v| !v.is_empty() && !v.chars().next().unwrap().is_ascii_digit()) else {
            return syntax("nome de variável esperado depois de 'for'");
        };
        self.i += 1;
        self.skip_newlines();
        let mut items = None;
        if self.at_word("in") {
            self.i += 1;
            let mut v = Vec::new();
            while let Some(Tok::Word(w)) = self.peek() {
                v.push(w.clone());
                self.i += 1;
            }
            items = Some(v);
        }
        self.skip_separators();
        self.expect_word("do")?;
        let body = self.list(&["done"])?;
        self.expect_word("done")?;
        Ok(Cmd::For { var, items, body })
    }

    fn case_cmd(&mut self) -> Result<Cmd, ParseError> {
        self.i += 1;
        let Some(Tok::Word(word)) = self.peek().cloned() else {
            return if self.peek().is_none() { Err(ParseError::Incomplete) } else { syntax("palavra esperada depois de 'case'") };
        };
        self.i += 1;
        self.skip_newlines();
        self.expect_word("in")?;
        let mut arms = Vec::new();
        loop {
            self.skip_separators();
            if self.at_word("esac") {
                self.i += 1;
                break;
            }
            if self.peek().is_none() {
                return Err(ParseError::Incomplete);
            }
            if self.at_op(Op::LParen) {
                self.i += 1;
            }
            let mut pats = Vec::new();
            loop {
                match self.peek().cloned() {
                    Some(Tok::Word(w)) => {
                        pats.push(w);
                        self.i += 1;
                    }
                    None => return Err(ParseError::Incomplete),
                    _ => return syntax("padrão esperado em 'case'"),
                }
                if self.at_op(Op::Pipe) {
                    self.i += 1;
                } else {
                    break;
                }
            }
            if !self.at_op(Op::RParen) {
                return if self.peek().is_none() { Err(ParseError::Incomplete) } else { syntax("esperava ')' depois do padrão") };
            }
            self.i += 1;
            let body = self.list(&["esac"])?;
            arms.push((pats, body));
            if self.at_op(Op::DSemi) {
                self.i += 1;
            }
        }
        Ok(Cmd::Case { word, arms })
    }

    fn redirs(&mut self) -> Result<Vec<Redir>, ParseError> {
        let mut out = Vec::new();
        loop {
            let fd_tok = if let Some(Tok::IoNum(n)) = self.peek() { Some(*n) } else { None };
            let save = self.i;
            if fd_tok.is_some() {
                self.i += 1;
            }
            if let Some(Tok::Here(body)) = self.peek().cloned() {
                self.i += 1;
                out.push(Redir { fd: fd_tok.unwrap_or(0), kind: RedirKind::Here, target: body });
                continue;
            }
            let (kind, default_fd) = match self.peek() {
                Some(Tok::Op(Op::Less)) => (RedirKind::In, 0),
                Some(Tok::Op(Op::Great)) => (RedirKind::Out, 1),
                Some(Tok::Op(Op::DGreat)) => (RedirKind::Append, 1),
                Some(Tok::Op(Op::GreatAnd)) => (RedirKind::Dup(0), 1),
                Some(Tok::Op(Op::LessAnd)) => (RedirKind::Dup(0), 0),
                _ => {
                    self.i = save;
                    return Ok(out);
                }
            };
            self.i += 1;
            let Some(Tok::Word(target)) = self.peek().cloned() else {
                return if self.peek().is_none() { Err(ParseError::Incomplete) } else { syntax("redirecionamento sem destino") };
            };
            self.i += 1;
            let fd = fd_tok.unwrap_or(default_fd);
            if let RedirKind::Dup(_) = kind {
                let Some(m) = target.plain().and_then(|t| t.parse::<u32>().ok()) else {
                    return syntax("o destino de '>&' deve ser um número de descritor");
                };
                out.push(Redir { fd, kind: RedirKind::Dup(m), target: Word::default() });
            } else {
                out.push(Redir { fd, kind, target });
            }
        }
    }

    fn simple(&mut self) -> Result<Command, ParseError> {
        let mut assigns = Vec::new();
        let mut words: Vec<Word> = Vec::new();
        let mut redirs = Vec::new();
        loop {
            let more = self.redirs()?;
            let had = !more.is_empty();
            redirs.extend(more);
            match self.peek().cloned() {
                Some(Tok::Word(w)) => {
                    // palavras reservadas só no começo do comando; aqui são palavras comuns
                    if words.is_empty() {
                        if let Some((name, value)) = split_assignment(&w) {
                            assigns.push((name, value));
                            self.i += 1;
                            continue;
                        }
                    }
                    words.push(w);
                    self.i += 1;
                }
                _ if had => continue,
                _ => break,
            }
        }
        if assigns.is_empty() && words.is_empty() && redirs.is_empty() {
            return syntax("comando esperado");
        }
        Ok(Command { cmd: Cmd::Simple { assigns, words }, redirs })
    }
}

/// `NOME=valor` no começo da palavra.
fn split_assignment(w: &Word) -> Option<(String, Word)> {
    let Part::Lit(first) = w.parts.first()? else { return None };
    let eq = first.find('=')?;
    let name = &first[..eq];
    let mut cs = name.chars();
    let c0 = cs.next()?;
    if !(c0.is_ascii_alphabetic() || c0 == '_') || !cs.all(|c| c.is_ascii_alphanumeric() || c == '_') {
        return None;
    }
    let mut parts = Vec::new();
    let rest = &first[eq + 1..];
    if !rest.is_empty() {
        parts.push(Part::Lit(rest.to_string()));
    }
    parts.extend(w.parts[1..].iter().cloned());
    Some((name.to_string(), Word { parts }))
}

/// Analisa um programa inteiro.
pub fn parse(src: &str) -> Result<List, ParseError> {
    let mut lx = Lexer { c: src.chars().collect(), i: 0 };
    let t = lx.tokens()?;
    let mut p = Parser { t, i: 0 };
    let l = p.list(&[])?;
    if p.i < p.t.len() {
        return match p.peek() {
            Some(Tok::Op(Op::RParen)) => syntax("')' inesperado"),
            Some(Tok::Op(Op::DSemi)) => syntax("';;' inesperado"),
            _ => syntax("fim de comando esperado"),
        };
    }
    Ok(l)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn simple_words(src: &str) -> Vec<String> {
        let l = parse(src).unwrap();
        match &l[0].first.cmds[0].cmd {
            Cmd::Simple { words, .. } => words.iter().map(|w| format!("{:?}", w.parts)).collect(),
            c => panic!("{c:?}"),
        }
    }

    #[test]
    fn palavras_e_aspas() {
        let w = simple_words("echo 'a b' \"c $X\" d\\ e");
        assert_eq!(w.len(), 4);
        assert!(w[1].contains("Quoted(\"a b\")"));
        assert!(w[2].contains("Var { name: \"X\"") && w[2].contains("quoted: true"));
        assert!(w[3].contains("Quoted(\" \")"));
    }

    #[test]
    fn operadores_e_listas() {
        let l = parse("a && b || c; d | e | f\ng").unwrap();
        assert_eq!(l.len(), 3);
        assert_eq!(l[0].rest.len(), 2);
        assert!(l[0].rest[0].0 && !l[0].rest[1].0);
        assert_eq!(l[1].first.cmds.len(), 3);
        assert!(parse("! a | b").unwrap()[0].first.negate);
    }

    #[test]
    fn redirecionamentos() {
        let l = parse("cmd < in > out 2>&1 >> log 2> err").unwrap();
        let r = &l[0].first.cmds[0].redirs;
        assert_eq!(r.len(), 5);
        assert_eq!((r[0].fd, &r[0].kind), (0, &RedirKind::In));
        assert_eq!((r[2].fd, &r[2].kind), (2, &RedirKind::Dup(1)));
        assert_eq!((r[3].fd, &r[3].kind), (1, &RedirKind::Append));
        assert_eq!((r[4].fd, &r[4].kind), (2, &RedirKind::Out));
        // número separado por espaço é argumento
        let l = parse("echo 2 > f").unwrap();
        match &l[0].first.cmds[0].cmd {
            Cmd::Simple { words, .. } => assert_eq!(words.len(), 2),
            _ => panic!(),
        }
    }

    #[test]
    fn atribuicoes() {
        let l = parse("A=1 B=\"x y\" cmd arg").unwrap();
        match &l[0].first.cmds[0].cmd {
            Cmd::Simple { assigns, words } => {
                assert_eq!(assigns.len(), 2);
                assert_eq!(assigns[0].0, "A");
                assert_eq!(words.len(), 2);
            }
            _ => panic!(),
        }
        // atribuição depois do nome do comando é argumento
        match &parse("echo A=1").unwrap()[0].first.cmds[0].cmd {
            Cmd::Simple { assigns, words } => assert!(assigns.is_empty() && words.len() == 2),
            _ => panic!(),
        }
    }

    #[test]
    fn controle() {
        assert!(matches!(parse("if a; then b; elif c; then d; else e; fi").unwrap()[0].first.cmds[0].cmd, Cmd::If { ref arms, els: Some(_) } if arms.len() == 2));
        assert!(matches!(parse("while a; do b; done").unwrap()[0].first.cmds[0].cmd, Cmd::While { until: false, .. }));
        assert!(matches!(parse("until a; do b; done").unwrap()[0].first.cmds[0].cmd, Cmd::While { until: true, .. }));
        assert!(matches!(&parse("for i in 1 2 3; do echo $i; done").unwrap()[0].first.cmds[0].cmd, Cmd::For { items: Some(v), .. } if v.len() == 3));
        assert!(matches!(&parse("for i do x; done").unwrap()[0].first.cmds[0].cmd, Cmd::For { items: None, .. }));
        let c = parse("case $x in\n a|b) one ;;\n *) two ;;\nesac").unwrap();
        assert!(matches!(&c[0].first.cmds[0].cmd, Cmd::Case { arms, .. } if arms.len() == 2 && arms[0].0.len() == 2));
        assert!(matches!(parse("{ a; b; }").unwrap()[0].first.cmds[0].cmd, Cmd::Group(_)));
        assert!(matches!(parse("(a; b)").unwrap()[0].first.cmds[0].cmd, Cmd::Subshell(_)));
        assert!(matches!(&parse("f() { echo oi; }").unwrap()[0].first.cmds[0].cmd, Cmd::Func { name, .. } if name == "f"));
        // redirecionamento depois de composto
        let l = parse("while read x; do echo $x; done < in").unwrap();
        assert_eq!(l[0].first.cmds[0].redirs.len(), 1);
    }

    #[test]
    fn expansoes() {
        let w = simple_words("echo ${A:-pad} ${#B} $(echo x) `y` $? $1 ${C}");
        assert!(w[1].contains("Default"));
        assert!(w[2].contains("Length"));
        assert!(w[3].contains("Cmd { src: \"echo x\""));
        assert!(w[4].contains("Cmd { src: \"y\""));
        assert!(w[5].contains("name: \"?\""));
        assert!(w[6].contains("name: \"1\""));
        assert!(w[7].contains("name: \"C\""));
        // $ solto é literal
        assert!(simple_words("echo $")[1].contains("Lit(\"$\")"));
        // aninhamento em $( )
        assert!(simple_words("echo $(echo $(echo a) \")\")")[1].contains("echo $(echo a) \\\")\\\""));
    }

    #[test]
    fn comentarios_e_continuacao() {
        let l = parse("# nada\necho a \\\n b # fim\n").unwrap();
        assert_eq!(l.len(), 1);
        match &l[0].first.cmds[0].cmd {
            Cmd::Simple { words, .. } => assert_eq!(words.len(), 3),
            _ => panic!(),
        }
    }

    #[test]
    fn incompleto_e_erros() {
        for s in ["if a; then b", "while a; do", "echo 'abc", "echo \"abc", "echo $(a", "a |", "a &&", "case x in a) b", "f() {", "(a", "for i in 1 2", "cmd >", "echo $((1+", "cat <<EOF\nsem fim", "cat <<EOF"] {
            assert_eq!(parse(s), Err(ParseError::Incomplete), "{s}");
        }
        for s in ["fi", "done", "a )", "echo $((1+1)", "cat <<<x", "cat <<", "if; then", ";; a", "for 1 in a; do b; done", "cmd >& x"] {
            assert!(matches!(parse(s), Err(ParseError::Syntax(_))), "{s}: {:?}", parse(s));
        }
    }

    #[test]
    fn aritmetica_e_heredoc() {
        let l = parse("echo $((a + (b*2))) \"$((1))\"").unwrap();
        let Cmd::Simple { words, .. } = &l[0].first.cmds[0].cmd else { panic!() };
        assert!(matches!(&words[1].parts[0], Part::Arith { quoted: false, .. }));
        assert!(matches!(&words[2].parts[0], Part::Arith { quoted: true, .. }));
        let l = parse("cat <<EOF\nx $y\nEOF\necho depois").unwrap();
        assert_eq!(l.len(), 2);
        let c = &l[0].first.cmds[0];
        assert_eq!(c.redirs.len(), 1);
        assert_eq!((c.redirs[0].fd, &c.redirs[0].kind), (0, &RedirKind::Here));
        assert_eq!(c.redirs[0].target.parts[0], Part::Quoted("x ".into()));
        assert!(matches!(&c.redirs[0].target.parts[1], Part::Var { .. }));
        let l = parse("cat <<'E'\n$y\nE\n").unwrap();
        assert_eq!(l[0].first.cmds[0].redirs[0].target.parts, vec![Part::Quoted("$y\n".into())]);
    }
}
