//! `sed [-nEr] [-i] (-e SCRIPT | -f ARQUIVO | SCRIPT) [arquivo...]` — editor de fluxo.
//!
//! Endereços: `N`, `$`, `/re/`, `N,M`, `N,$`, `/re/,/re/`, com `!` para negar. Comandos: `s` (flags
//! `g p i N`, `&` e `\1`..`\9`), `y`, `p`, `d`, `q [código]`, `=`, `a`/`i`/`c` (texto), `n`, `h H g G x`
//! e blocos `{ }`. Expressões em BRE por padrão (`\(` `\)` `\{` `\}` `\|` `\+` `\?`) ou ERE com
//! `-E`/`-r`, sobre o motor de `sora-text`. Sem ramificações (`b`, `t`) nem `N`/`D`/`P`.
//! `-i` reescreve cada arquivo no lugar; sem `-i`, os arquivos são lidos em sequência como um fluxo.

use sora_text::Regex;

use crate::{Io, lines, opts};

enum Addr {
    Line(usize),
    Last,
    Re(Regex),
}

enum Rep {
    Lit(String),
    Group(usize),
}

enum Kind {
    Subst { re: Regex, rep: Vec<Rep>, global: bool, print: bool, nth: usize },
    Print,
    Delete,
    Quit(u8),
    Trans(Vec<(char, char)>),
    LineNo,
    Append(String),
    Insert(String),
    Change(String),
    Next,
    Hold,
    HoldAppend,
    Get,
    GetAppend,
    Exchange,
    /// Início de bloco; guarda o índice do `}` correspondente.
    Block(usize),
    BlockEnd,
}

struct Cmd {
    a1: Option<Addr>,
    a2: Option<Addr>,
    neg: bool,
    kind: Kind,
    active: bool,
}

/// BRE → ERE: `\(`→`(`, `\|`→`|` etc. e os literais `( ) | + ? { }` ganham barra.
fn bre_to_ere(s: &str) -> String {
    let mut out = String::new();
    let cs: Vec<char> = s.chars().collect();
    let mut i = 0;
    while i < cs.len() {
        let c = cs[i];
        match c {
            '\\' if i + 1 < cs.len() => {
                let n = cs[i + 1];
                if matches!(n, '(' | ')' | '{' | '}' | '|' | '+' | '?') {
                    out.push(n);
                } else {
                    out.push('\\');
                    out.push(n);
                }
                i += 2;
                continue;
            }
            '(' | ')' | '{' | '}' | '|' | '+' | '?' => {
                out.push('\\');
                out.push(c);
            }
            '[' => {
                // expressão de colchetes: copia até o `]` (um `]` logo no começo é literal)
                out.push('[');
                i += 1;
                if i < cs.len() && cs[i] == '^' {
                    out.push('^');
                    i += 1;
                }
                if i < cs.len() && cs[i] == ']' {
                    out.push(']');
                    i += 1;
                }
                while i < cs.len() && cs[i] != ']' {
                    out.push(cs[i]);
                    i += 1;
                }
                if i < cs.len() {
                    out.push(']');
                }
            }
            _ => out.push(c),
        }
        i += 1;
    }
    out
}

struct Parser {
    s: Vec<char>,
    i: usize,
    ere: bool,
}

impl Parser {
    fn peek(&self) -> Option<char> {
        self.s.get(self.i).copied()
    }

    fn skip_ws(&mut self) {
        while matches!(self.peek(), Some(' ' | '\t')) {
            self.i += 1;
        }
    }

    fn regex(&self, pat: &str, icase: bool) -> Result<Regex, String> {
        let p = if self.ere { pat.to_string() } else { bre_to_ere(pat) };
        let r = if icase { Regex::new_icase(&p) } else { Regex::new(&p) };
        r.map_err(|e| format!("expressão regular inválida '{pat}': {e}"))
    }

    /// Lê até o próximo `delim` sem barra. `\delim` vira `delim`; `\n` fica (o motor entende).
    fn delimited(&mut self, delim: char) -> Result<String, String> {
        let mut out = String::new();
        while let Some(c) = self.peek() {
            self.i += 1;
            if c == delim {
                return Ok(out);
            }
            if c == '\\' {
                match self.peek() {
                    Some(n) if n == delim => {
                        out.push(n);
                        self.i += 1;
                    }
                    Some(n) => {
                        out.push('\\');
                        out.push(n);
                        self.i += 1;
                    }
                    None => out.push('\\'),
                }
            } else {
                out.push(c);
            }
        }
        Err("falta o delimitador final".to_string())
    }

    fn addr(&mut self) -> Result<Option<Addr>, String> {
        match self.peek() {
            Some(c) if c.is_ascii_digit() => {
                let mut n = 0usize;
                while let Some(d) = self.peek().and_then(|c| c.to_digit(10)) {
                    n = n * 10 + d as usize;
                    self.i += 1;
                }
                Ok(Some(Addr::Line(n)))
            }
            Some('$') => {
                self.i += 1;
                Ok(Some(Addr::Last))
            }
            Some('/') => {
                self.i += 1;
                let pat = self.delimited('/')?;
                let icase = if self.peek() == Some('I') {
                    self.i += 1;
                    true
                } else {
                    false
                };
                Ok(Some(Addr::Re(self.regex(&pat, icase)?)))
            }
            _ => Ok(None),
        }
    }

    /// Texto de `a`/`i`/`c`: `a texto`, `a\` + nova linha + texto (continua com `\` no fim da linha).
    fn text(&mut self) -> String {
        self.skip_ws();
        if self.peek() == Some('\\') {
            self.i += 1;
            self.skip_ws();
            if self.peek() == Some('\n') {
                self.i += 1;
            }
        }
        let mut out = String::new();
        while let Some(c) = self.peek() {
            self.i += 1;
            match c {
                '\n' => break,
                '\\' => match self.peek() {
                    Some('\n') => {
                        out.push('\n');
                        self.i += 1;
                    }
                    Some(n) => {
                        out.push(n);
                        self.i += 1;
                    }
                    None => {}
                },
                _ => out.push(c),
            }
        }
        out.push('\n');
        out
    }

    fn end_of_cmd(&mut self) -> Result<(), String> {
        self.skip_ws();
        match self.peek() {
            None | Some(';') | Some('\n') | Some('}') => Ok(()),
            Some(c) => Err(format!("caractere inesperado '{c}' depois do comando")),
        }
    }

    fn replacement(raw: &str) -> Vec<Rep> {
        let mut out = Vec::new();
        let mut lit = String::new();
        let cs: Vec<char> = raw.chars().collect();
        let mut i = 0;
        while i < cs.len() {
            match cs[i] {
                '&' => {
                    if !lit.is_empty() {
                        out.push(Rep::Lit(core::mem::take(&mut lit)));
                    }
                    out.push(Rep::Group(0));
                }
                '\\' if i + 1 < cs.len() => {
                    i += 1;
                    match cs[i] {
                        d @ '0'..='9' => {
                            if !lit.is_empty() {
                                out.push(Rep::Lit(core::mem::take(&mut lit)));
                            }
                            out.push(Rep::Group(d as usize - '0' as usize));
                        }
                        'n' => lit.push('\n'),
                        't' => lit.push('\t'),
                        other => lit.push(other),
                    }
                }
                c => lit.push(c),
            }
            i += 1;
        }
        if !lit.is_empty() {
            out.push(Rep::Lit(lit));
        }
        out
    }

    fn script(&mut self) -> Result<Vec<Cmd>, String> {
        let mut cmds: Vec<Cmd> = Vec::new();
        let mut open: Vec<usize> = Vec::new();
        loop {
            while matches!(self.peek(), Some(' ' | '\t' | '\n' | ';')) {
                self.i += 1;
            }
            let Some(_) = self.peek() else { break };
            let a1 = self.addr()?;
            let mut a2 = None;
            if a1.is_some() && self.peek() == Some(',') {
                self.i += 1;
                a2 = self.addr()?;
                if a2.is_none() {
                    return Err("falta o segundo endereço depois da vírgula".to_string());
                }
            }
            self.skip_ws();
            let mut neg = false;
            while self.peek() == Some('!') {
                neg = true;
                self.i += 1;
                self.skip_ws();
            }
            let Some(c) = self.peek() else { return Err("falta o comando".to_string()) };
            self.i += 1;
            let kind = match c {
                's' => {
                    let Some(d) = self.peek() else { return Err("s: falta o delimitador".to_string()) };
                    self.i += 1;
                    let pat = self.delimited(d)?;
                    let rep = self.delimited(d)?;
                    let (mut global, mut print, mut icase, mut nth) = (false, false, false, 0usize);
                    while let Some(f) = self.peek() {
                        match f {
                            'g' => global = true,
                            'p' => print = true,
                            'i' | 'I' => icase = true,
                            d if d.is_ascii_digit() => {
                                nth = nth * 10 + d as usize - '0' as usize;
                                if nth == 0 {
                                    return Err("s: o número do flag não pode ser 0".to_string());
                                }
                            }
                            _ => break,
                        }
                        self.i += 1;
                    }
                    let re = self.regex(&pat, icase)?;
                    let rep = Self::replacement(&rep);
                    for r in &rep {
                        if let Rep::Group(n) = r {
                            if *n > re.group_count() {
                                return Err(format!("s: a referência \\{n} não existe na expressão"));
                            }
                        }
                    }
                    self.end_of_cmd()?;
                    Kind::Subst { re, rep, global, print, nth: nth.max(1) }
                }
                'y' => {
                    let Some(d) = self.peek() else { return Err("y: falta o delimitador".to_string()) };
                    self.i += 1;
                    let src: Vec<char> = Self::unescape_y(&self.delimited(d)?);
                    let dst: Vec<char> = Self::unescape_y(&self.delimited(d)?);
                    if src.len() != dst.len() {
                        return Err("y: as duas listas precisam ter o mesmo tamanho".to_string());
                    }
                    self.end_of_cmd()?;
                    Kind::Trans(src.into_iter().zip(dst).collect())
                }
                'p' => self.simple(Kind::Print)?,
                'd' => self.simple(Kind::Delete)?,
                '=' => self.simple(Kind::LineNo)?,
                'n' => self.simple(Kind::Next)?,
                'h' => self.simple(Kind::Hold)?,
                'H' => self.simple(Kind::HoldAppend)?,
                'g' => self.simple(Kind::Get)?,
                'G' => self.simple(Kind::GetAppend)?,
                'x' => self.simple(Kind::Exchange)?,
                'q' => {
                    self.skip_ws();
                    let mut n = 0u32;
                    while let Some(d) = self.peek().and_then(|c| c.to_digit(10)) {
                        n = n * 10 + d;
                        self.i += 1;
                    }
                    self.end_of_cmd()?;
                    Kind::Quit(n.min(255) as u8)
                }
                'a' => Kind::Append(self.text()),
                'i' => Kind::Insert(self.text()),
                'c' => Kind::Change(self.text()),
                '{' => {
                    open.push(cmds.len());
                    Kind::Block(0)
                }
                '}' => {
                    let Some(start) = open.pop() else { return Err("'}' sem '{' correspondente".to_string()) };
                    if a1.is_some() {
                        return Err("'}' não aceita endereço".to_string());
                    }
                    let at = cmds.len();
                    cmds[start].kind = Kind::Block(at);
                    self.end_of_cmd()?;
                    Kind::BlockEnd
                }
                other => return Err(format!("comando desconhecido: '{other}'")),
            };
            cmds.push(Cmd { a1, a2, neg, kind, active: false });
        }
        if !open.is_empty() {
            return Err("'{' sem '}' correspondente".to_string());
        }
        Ok(cmds)
    }

    fn simple(&mut self, k: Kind) -> Result<Kind, String> {
        self.end_of_cmd()?;
        Ok(k)
    }

    fn unescape_y(s: &str) -> Vec<char> {
        let mut out = Vec::new();
        let mut it = s.chars();
        while let Some(c) = it.next() {
            if c == '\\' {
                match it.next() {
                    Some('n') => out.push('\n'),
                    Some('t') => out.push('\t'),
                    Some(o) => out.push(o),
                    None => out.push('\\'),
                }
            } else {
                out.push(c);
            }
        }
        out
    }
}

/// Estado da execução sobre um fluxo de linhas.
struct Run<'a> {
    cmds: &'a mut Vec<Cmd>,
    quiet: bool,
    hold: String,
}

fn addr_matches(a: &Addr, n: usize, last: bool, ps: &str) -> bool {
    match a {
        Addr::Line(k) => n == *k,
        Addr::Last => last,
        Addr::Re(r) => r.is_match(ps),
    }
}

/// O comando `cmd` vale para a linha `n`? Atualiza o estado de intervalo.
fn selected(cmd: &mut Cmd, n: usize, last: bool, ps: &str) -> bool {
    let hit = match (&cmd.a1, &cmd.a2) {
        (None, _) => true,
        (Some(a1), None) => addr_matches(a1, n, last, ps),
        (Some(a1), Some(a2)) => {
            if cmd.active {
                let end = match a2 {
                    Addr::Line(k) => n >= *k,
                    other => addr_matches(other, n, last, ps),
                };
                if end {
                    cmd.active = false;
                }
                true
            } else if addr_matches(a1, n, last, ps) {
                // um fim numérico já ultrapassado vale só esta linha
                cmd.active = !matches!(a2, Addr::Line(k) if *k <= n) && !(matches!(a2, Addr::Last) && last);
                true
            } else {
                false
            }
        }
    };
    hit != cmd.neg
}

fn substitute(re: &Regex, rep: &[Rep], global: bool, nth: usize, text: &str) -> Option<String> {
    let mut out = String::new();
    let mut pos = 0usize; // onde procurar
    let mut copied = 0usize; // até onde já copiamos
    let mut count = 0usize;
    let mut changed = false;
    let mut prev_end: Option<usize> = None;
    while pos <= text.len() {
        let Some(c) = re.captures_at(text, pos) else { break };
        let (s, e) = c.get(0).unwrap();
        // um casamento vazio colado no fim do anterior não conta (`s/b*/X/g` em "abc" → "XaXcX")
        if e == s && prev_end == Some(s) {
            match text[e..].chars().next() {
                Some(ch) => {
                    pos = e + ch.len_utf8();
                    continue;
                }
                None => break,
            }
        }
        prev_end = Some(e);
        count += 1;
        if count >= nth {
            out.push_str(&text[copied..s]);
            for r in rep {
                match r {
                    Rep::Lit(l) => out.push_str(l),
                    Rep::Group(g) => {
                        if let Some((a, b)) = c.get(*g) {
                            out.push_str(&text[a..b]);
                        }
                    }
                }
            }
            copied = e;
            changed = true;
            if !global {
                break;
            }
        }
        if e == s {
            // casamento vazio: anda um caractere
            match text[e..].chars().next() {
                Some(ch) => pos = e + ch.len_utf8(),
                None => break,
            }
        } else {
            pos = e;
        }
    }
    if !changed {
        return None;
    }
    out.push_str(&text[copied..]);
    Some(out)
}

/// Roda o script sobre `data`; devolve a saída e, se um `q` mandou parar, o código de saída.
fn run_stream(run: &mut Run, data: &str, io: &mut Io) -> (String, Option<u8>) {
    let all: Vec<&str> = {
        let b = lines(data.as_bytes());
        // `lines` devolve bytes; o texto já é UTF-8 válido e a divisão é por `\n`, então reconverte.
        b.into_iter().map(|l| core::str::from_utf8(l).unwrap_or("")).collect()
    };
    let missing_nl = !data.is_empty() && !data.ends_with('\n');
    let total = all.len();
    let mut out = String::new();
    let mut idx = 0usize;
    let mut quit = None;
    let emit = |out: &mut String, s: &str, line_no: usize| {
        out.push_str(s);
        if !(missing_nl && line_no == total) {
            out.push('\n');
        }
    };
    'cycle: while idx < total {
        let mut ps = all[idx].strip_suffix('\n').unwrap_or(all[idx]).to_string();
        idx += 1;
        let mut appended: Vec<String> = Vec::new();
        let mut deleted = false;
        let mut pc = 0usize;
        while pc < run.cmds.len() {
            let last = idx == total;
            let sel = selected(&mut run.cmds[pc], idx, last, &ps);
            if !sel {
                if let Kind::Block(end) = run.cmds[pc].kind {
                    pc = end + 1;
                    continue;
                }
                pc += 1;
                continue;
            }
            // Evita emprestar `run.cmds` durante a execução: pega o comando por índice.
            match &run.cmds[pc].kind {
                Kind::Block(_) | Kind::BlockEnd => {}
                Kind::Print => emit(&mut out, &ps, idx),
                Kind::Delete => {
                    deleted = true;
                    break;
                }
                Kind::Quit(c) => {
                    let c = *c;
                    if !run.quiet {
                        emit(&mut out, &ps, idx);
                    }
                    flush_appended(&mut out, &mut appended);
                    quit = Some(c);
                    break 'cycle;
                }
                Kind::LineNo => {
                    out.push_str(&alloc_fmt(idx));
                }
                Kind::Append(t) => appended.push(t.clone()),
                Kind::Insert(t) => out.push_str(t),
                Kind::Change(t) => {
                    // com intervalo, o texto sai só no fim dele
                    let in_range = run.cmds[pc].a2.is_some() && run.cmds[pc].active;
                    if !in_range {
                        out.push_str(t);
                    }
                    deleted = true;
                    break;
                }
                Kind::Trans(map) => {
                    ps = ps.chars().map(|c| map.iter().find(|(a, _)| *a == c).map(|(_, b)| *b).unwrap_or(c)).collect();
                }
                Kind::Subst { re, rep, global, print, nth } => {
                    if let Some(n) = substitute(re, rep, *global, *nth, &ps) {
                        ps = n;
                        if *print {
                            emit(&mut out, &ps, idx);
                        }
                    }
                }
                Kind::Hold => run.hold = ps.clone(),
                Kind::HoldAppend => {
                    run.hold.push('\n');
                    run.hold.push_str(&ps);
                }
                Kind::Get => ps = run.hold.clone(),
                Kind::GetAppend => {
                    ps.push('\n');
                    ps.push_str(&run.hold);
                }
                Kind::Exchange => core::mem::swap(&mut ps, &mut run.hold),
                Kind::Next => {
                    if idx >= total {
                        // sem próxima linha: imprime e encerra, sem rodar o resto (como o GNU)
                        if !run.quiet {
                            emit(&mut out, &ps, idx);
                        }
                        flush_appended(&mut out, &mut appended);
                        break 'cycle;
                    }
                    if !run.quiet {
                        emit(&mut out, &ps, idx);
                    }
                    flush_appended(&mut out, &mut appended);
                    ps = all[idx].strip_suffix('\n').unwrap_or(all[idx]).to_string();
                    idx += 1;
                }
            }
            pc += 1;
        }
        if !deleted && !run.quiet {
            emit(&mut out, &ps, idx);
        }
        flush_appended(&mut out, &mut appended);
    }
    let _ = io;
    (out, quit)
}

/// Despeja o texto de `a`; se a linha anterior saiu sem `\n` (fim de arquivo sem quebra), fecha-a.
fn flush_appended(out: &mut String, appended: &mut Vec<String>) {
    for a in appended.drain(..) {
        if !out.is_empty() && !out.ends_with('\n') {
            out.push('\n');
        }
        out.push_str(&a);
    }
}

fn alloc_fmt(n: usize) -> String {
    format!("{n}\n")
}

pub fn main(io: &mut Io) -> u8 {
    let p = match opts::parse_or_fail(io, "ef", "nErsi", false) {
        Ok(p) => p,
        Err(c) => return c,
    };
    let mut operands = p.operands.clone();
    let mut script_parts: Vec<String> = Vec::new();
    for (c, v) in &p.flags {
        match (c, v) {
            ('e', Some(s)) => script_parts.push(s.clone()),
            ('f', Some(path)) => match io.input_or_fail(path) {
                Some(d) => script_parts.push(String::from_utf8_lossy(&d).trim_end_matches('\n').to_string()),
                None => return 2,
            },
            _ => {}
        }
    }
    if script_parts.is_empty() {
        if operands.is_empty() {
            io.fail("uso: sed [-nEri] [-e SCRIPT | -f ARQUIVO | SCRIPT] [arquivo...]");
            return 1;
        }
        script_parts.push(operands.remove(0));
    }
    let script = script_parts.join("\n");
    let mut parser = Parser { s: script.chars().collect(), i: 0, ere: p.has('E') || p.has('r') };
    let mut cmds = match parser.script() {
        Ok(c) => c,
        Err(e) => {
            io.fail(&format!("expressão inválida: {e}"));
            return 1;
        }
    };
    let quiet = p.has('n');
    let in_place = p.has('i');
    let mut run = Run { cmds: &mut cmds, quiet, hold: String::new() };

    if in_place {
        if operands.is_empty() {
            io.fail("-i precisa de pelo menos um arquivo");
            return 1;
        }
        let mut status = 0;
        for f in &operands {
            let Some(d) = io.input_or_fail(f) else {
                status = 2;
                continue;
            };
            let Ok(text) = String::from_utf8(d) else {
                io.fail(&format!("'{f}' não é texto UTF-8"));
                status = 2;
                continue;
            };
            // cada arquivo recomeça os intervalos e a numeração
            for c in run.cmds.iter_mut() {
                c.active = false;
            }
            let (out, quit) = run_stream(&mut run, &text, io);
            if let Err(e) = io.write_file(f, out.as_bytes()) {
                io.fail(&format!("não foi possível gravar '{f}': {e}"));
                return 2;
            }
            if let Some(c) = quit {
                return c;
            }
        }
        return status;
    }

    // Fluxo único: arquivos em sequência (ou a entrada padrão).
    let mut text = String::new();
    if operands.is_empty() {
        operands.push("-".to_string());
    }
    let mut status = 0;
    for f in &operands {
        let Some(d) = io.input_or_fail(f) else {
            status = 2;
            continue;
        };
        let Ok(s) = String::from_utf8(d) else {
            io.fail(&format!("'{f}' não é texto UTF-8"));
            status = 2;
            continue;
        };
        if !text.is_empty() && !text.ends_with('\n') {
            text.push('\n');
        }
        text.push_str(&s);
    }
    let (out, quit) = run_stream(&mut run, &text, io);
    io.puts(&out);
    quit.unwrap_or(status)
}

#[cfg(test)]
mod tests {
    use crate::testing::*;

    fn sed(args: &[&str], input: &str) -> String {
        let o = run_with("sed", args, input, &[]);
        assert_eq!(o.code, 0, "sed {args:?}: {}", o.err);
        o.out
    }

    #[test]
    fn substitute_basics() {
        assert_eq!(sed(&["s/a/X/"], "banana\n"), "bXnana\n");
        assert_eq!(sed(&["s/a/X/g"], "banana\n"), "bXnXnX\n");
        assert_eq!(sed(&["s/a/X/2"], "banana\n"), "banXna\n");
        assert_eq!(sed(&["s/a/X/2g"], "banana\n"), "banXnX\n");
        assert_eq!(sed(&["s/A/X/i"], "banana\n"), "bXnana\n");
        assert_eq!(sed(&["s|/|-|g"], "a/b/c\n"), "a-b-c\n");
        assert_eq!(sed(&["s/x*/-/g"], "abc\n"), "-a-b-c-\n");
        assert_eq!(sed(&["s/b*/X/g"], "abc\n"), "XaXcX\n");
    }

    #[test]
    fn groups_and_ampersand() {
        assert_eq!(sed(&["s/\\(a*\\)\\(b*\\)/\\2\\1/"], "aabbc\n"), "bbaac\n");
        assert_eq!(sed(&["-E", "s/(a+)(b+)/\\2-\\1/"], "xaabbx\n"), "xbb-aax\n");
        assert_eq!(sed(&["s/[0-9][0-9]*/<&>/g"], "a12b3\n"), "a<12>b<3>\n");
        assert_eq!(sed(&["s/a/\\&/"], "a\n"), "&\n");
        assert_eq!(sed(&["s/,/\\n/g"], "a,b\n"), "a\nb\n");
        // BRE: `+`, `(` e `|` são literais
        assert_eq!(sed(&["s/a+b/X/"], "a+b aab\n"), "X aab\n");
        assert_eq!(sed(&["s/(x)/[\\0]/"], "(x)\n"), "[(x)]\n");
        // ERE com \| e a\{2\}
        assert_eq!(sed(&["s/a\\{2\\}/X/"], "aaa\n"), "Xa\n");
        assert_eq!(sed(&["-E", "s/cat|dog/pet/g"], "cat dog\n"), "pet pet\n");
    }

    #[test]
    fn addresses() {
        let t = "1\n2\n3\n4\n5\n";
        assert_eq!(sed(&["-n", "2p"], t), "2\n");
        assert_eq!(sed(&["-n", "$p"], t), "5\n");
        assert_eq!(sed(&["-n", "2,4p"], t), "2\n3\n4\n");
        assert_eq!(sed(&["-n", "3,$p"], t), "3\n4\n5\n");
        assert_eq!(sed(&["2d"], t), "1\n3\n4\n5\n");
        assert_eq!(sed(&["2,3!d"], t), "2\n3\n");
        assert_eq!(sed(&["-n", "/2/,/4/p"], t), "2\n3\n4\n");
        assert_eq!(sed(&["-n", "/4/,/2/p"], t), "4\n5\n");
        assert_eq!(sed(&["-n", "4,2p"], t), "4\n");
        assert_eq!(sed(&["/3/d"], t), "1\n2\n4\n5\n");
        assert_eq!(sed(&["-n", "/^[24]$/p"], t), "2\n4\n");
    }

    #[test]
    fn other_commands() {
        let t = "a\nb\nc\n";
        assert_eq!(sed(&["-n", "$="], t), "3\n");
        assert_eq!(sed(&["2q"], t), "a\nb\n");
        assert_eq!(sed(&["-n", "2{p;p}"], t), "b\nb\n");
        assert_eq!(sed(&["y/abc/xyz/"], t), "x\ny\nz\n");
        assert_eq!(sed(&["1i\\inicio"], t), "inicio\na\nb\nc\n");
        assert_eq!(sed(&["2a depois"], t), "a\nb\ndepois\nc\n");
        assert_eq!(sed(&["2c trocado"], t), "a\ntrocado\nc\n");
        assert_eq!(sed(&["1,2c junto"], t), "junto\nc\n");
        assert_eq!(sed(&["-e", "1d", "-e", "s/c/C/"], t), "b\nC\n");
        assert_eq!(sed(&["1!G;h;$!d"], t), "c\nb\na\n"); // tac
        assert_eq!(sed(&["n;d"], "1\n2\n3\n4\n5\n"), "1\n3\n5\n");
        assert_eq!(sed(&["/b/{s/b/B/;p}"], t), "a\nB\nB\nc\n");
    }

    #[test]
    fn missing_final_newline_is_kept() {
        assert_eq!(sed(&["s/a/b/"], "a\na"), "b\nb");
        assert_eq!(sed(&["-n", "p"], "x"), "x");
        assert_eq!(sed(&["$a fim"], "x"), "x\nfim\n");
    }

    #[test]
    fn exit_code_of_q() {
        let o = run_with("sed", &["2q5"], "a\nb\nc\n", &[]);
        assert_eq!((o.code, o.out.as_str()), (5, "a\nb\n"));
    }

    #[test]
    fn files_and_in_place() {
        let f = [("a.txt", "um\ndois\n"), ("b.txt", "tres\n"), ("s.sed", "s/um/UM/\ns/tres/TRES/\n")];
        let o = run_with("sed", &["-n", "$p", "a.txt", "b.txt"], "", &f);
        assert_eq!(o.out, "tres\n");
        let o = run_with("sed", &["-f", "s.sed", "a.txt", "b.txt"], "", &f);
        assert_eq!(o.out, "UM\ndois\nTRES\n");
        let o = run_with("sed", &["-i", "s/o/0/g", "a.txt", "b.txt"], "", &f);
        assert_eq!(o.code, 0, "{}", o.err);
        assert_eq!(o.out, "");
        assert_eq!(o.written["a.txt"].as_deref(), Some("um\nd0is\n"));
        assert_eq!(o.written["b.txt"].as_deref(), Some("tres\n"));
        // -i: a numeração recomeça em cada arquivo
        let o = run_with("sed", &["-i", "1d", "a.txt", "b.txt"], "", &f);
        assert_eq!(o.written["a.txt"].as_deref(), Some("dois\n"));
        assert_eq!(o.written["b.txt"].as_deref(), Some(""));
    }

    #[test]
    fn errors() {
        for bad in ["s/a/b", "k", "s/\\(/x/", "2,p", "{p", "p}", "y/ab/c/", "s/a/\\1/", "pp"] {
            let o = run_with("sed", &[bad], "x\n", &[]);
            assert_eq!(o.code, 1, "{bad}: {:?}", o);
            assert!(o.err.starts_with("sed: expressão inválida"), "{bad}: {}", o.err);
        }
        assert_eq!(run_with("sed", &["p", "nada"], "", &[]).code, 2);
        assert_eq!(run_with("sed", &[], "", &[]).code, 1);
    }
}
