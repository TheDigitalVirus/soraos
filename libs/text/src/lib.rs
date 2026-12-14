//! Expressões regulares de tempo linear no tamanho do texto (sem retrocesso), para `grep` e afins (U1).
//!
//! Sintaxe ERE: literais, `.`, classes `[a-z]` `[^x]` `[[:alpha:]]`, âncoras `^` `$`, grupos `( )`,
//! alternância `|`, repetições `* + ? {n} {n,} {n,m}` e escapes (`\.`, `\n`, `\t`, `\d`, `\w`, `\s`
//! e as versões maiúsculas negadas). Sem referências anteriores no padrão (seriam exponenciais). Trabalha
//! em caracteres Unicode (grupos `( )` capturam: `captures_at`); `^`/`$` valem no começo/fim do texto dado (o `grep` casa linha a linha).
//!
//! A busca devolve o casamento mais à esquerda e, nele, o mais longo.

#![no_std]
extern crate alloc;

pub mod diff;
pub mod glob;
pub mod patch;

use alloc::string::{String, ToString};
use alloc::vec::Vec;
use core::fmt;

/// Limite de instruções do programa (protege contra `a{1000}{1000}`).
const MAX_PROG: usize = 20_000;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Error(pub String);

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

fn err<T>(m: &str) -> Result<T, Error> {
    Err(Error(m.to_string()))
}

#[derive(Debug, Clone)]
enum Node {
    Empty,
    Char(char),
    Any,
    Class(Vec<(char, char)>, bool),
    Bol,
    Eol,
    Cat(Vec<Node>),
    Alt(Vec<Node>),
    /// Grupo de captura (índice a partir de 1).
    Group(alloc::boxed::Box<Node>, usize),
    Repeat(alloc::boxed::Box<Node>, u32, Option<u32>),
}

#[derive(Debug, Clone)]
enum Inst {
    Char(char),
    Any,
    Class(Vec<(char, char)>, bool),
    Bol,
    Eol,
    /// Guarda a posição atual no registrador (2·grupo = início, 2·grupo+1 = fim).
    Save(usize),
    Split(usize, usize),
    Jmp(usize),
    Match,
}

struct Parser<'a> {
    s: &'a [char],
    i: usize,
    groups: usize,
}

impl Parser<'_> {
    fn peek(&self) -> Option<char> {
        self.s.get(self.i).copied()
    }

    fn alt(&mut self) -> Result<Node, Error> {
        let mut branches = alloc::vec![self.cat()?];
        while self.peek() == Some('|') {
            self.i += 1;
            branches.push(self.cat()?);
        }
        Ok(if branches.len() == 1 { branches.pop().unwrap() } else { Node::Alt(branches) })
    }

    fn cat(&mut self) -> Result<Node, Error> {
        let mut items = Vec::new();
        while let Some(c) = self.peek() {
            if c == '|' || c == ')' {
                break;
            }
            items.push(self.repeat()?);
        }
        Ok(match items.len() {
            0 => Node::Empty,
            1 => items.pop().unwrap(),
            _ => Node::Cat(items),
        })
    }

    fn repeat(&mut self) -> Result<Node, Error> {
        let mut n = self.atom()?;
        loop {
            let (min, max) = match self.peek() {
                Some('*') => (0, None),
                Some('+') => (1, None),
                Some('?') => (0, Some(1)),
                Some('{') => match self.braces()? {
                    Some(r) => r,
                    None => break,
                },
                _ => break,
            };
            self.i += 1; // passa o operador (`*`, `+`, `?` ou o `}` de `{..}`)
            n = Node::Repeat(alloc::boxed::Box::new(n), min, max);
        }
        Ok(n)
    }

    /// `{n}`, `{n,}`, `{n,m}`; deixa `i` no `}`. `None` se não for repetição (a `{` vira literal).
    fn braces(&mut self) -> Result<Option<(u32, Option<u32>)>, Error> {
        let rest: String = self.s[self.i + 1..].iter().collect();
        let Some(end) = rest.find('}') else { return Ok(None) };
        let body = &rest[..end];
        let num = |t: &str| t.parse::<u32>().ok().filter(|n| *n <= 1000);
        let r = match body.split_once(',') {
            None => num(body).map(|n| (n, Some(n))),
            Some((a, "")) => num(a).map(|n| (n, None)),
            Some((a, b)) => match (num(a), num(b)) {
                (Some(a), Some(b)) if a <= b => Some((a, Some(b))),
                (Some(_), Some(_)) => return err("intervalo de repetição invertido"),
                _ => None,
            },
        };
        let Some(r) = r else { return Ok(None) };
        self.i += 1 + body.chars().count(); // posiciona no `}`
        Ok(Some(r))
    }

    fn atom(&mut self) -> Result<Node, Error> {
        let c = self.peek().unwrap();
        self.i += 1;
        Ok(match c {
            '(' => {
                self.groups += 1;
                let idx = self.groups;
                let n = self.alt()?;
                if self.peek() != Some(')') {
                    return err("parêntese não fechado");
                }
                self.i += 1;
                Node::Group(alloc::boxed::Box::new(n), idx)
            }
            '.' => Node::Any,
            '^' => Node::Bol,
            '$' => Node::Eol,
            '[' => self.class()?,
            '*' | '+' | '?' => return err("repetição sem nada antes"),
            '\\' => {
                let Some(e) = self.peek() else { return err("barra no fim do padrão") };
                self.i += 1;
                escape(e)
            }
            c => Node::Char(c),
        })
    }

    fn class(&mut self) -> Result<Node, Error> {
        let mut neg = false;
        if self.peek() == Some('^') {
            neg = true;
            self.i += 1;
        }
        let mut set: Vec<(char, char)> = Vec::new();
        let mut first = true;
        loop {
            let Some(c) = self.peek() else { return err("colchete não fechado") };
            self.i += 1;
            if c == ']' && !first {
                break;
            }
            first = false;
            if c == '[' && self.peek() == Some(':') {
                let rest: String = self.s[self.i + 1..].iter().collect();
                let Some(end) = rest.find(":]") else { return err("classe sem fim") };
                let name = &rest[..end];
                set.extend(named_class(name)?);
                self.i += 1 + name.chars().count() + 2;
                continue;
            }
            let lo = if c == '\\' && self.peek().is_some() {
                let e = self.peek().unwrap();
                self.i += 1;
                match escape(e) {
                    Node::Char(x) => x,
                    Node::Class(r, false) => {
                        set.extend(r);
                        continue;
                    }
                    _ => return err("escape inválido dentro de colchetes"),
                }
            } else {
                c
            };
            if self.peek() == Some('-') && self.s.get(self.i + 1).is_some_and(|n| *n != ']') {
                let hi = self.s[self.i + 1];
                self.i += 2;
                if hi < lo {
                    return err("intervalo de classe invertido");
                }
                set.push((lo, hi));
            } else {
                set.push((lo, lo));
            }
        }
        Ok(Node::Class(set, neg))
    }
}

fn named_class(n: &str) -> Result<Vec<(char, char)>, Error> {
    Ok(match n {
        "lower" => alloc::vec![('a', 'z')],
        "upper" => alloc::vec![('A', 'Z')],
        "digit" => alloc::vec![('0', '9')],
        "alpha" => alloc::vec![('a', 'z'), ('A', 'Z')],
        "alnum" => alloc::vec![('0', '9'), ('a', 'z'), ('A', 'Z')],
        "space" => alloc::vec![(' ', ' '), ('\t', '\r')],
        "blank" => alloc::vec![(' ', ' '), ('\t', '\t')],
        "punct" => alloc::vec![('!', '/'), (':', '@'), ('[', '`'), ('{', '~')],
        "xdigit" => alloc::vec![('0', '9'), ('a', 'f'), ('A', 'F')],
        _ => return err("classe desconhecida"),
    })
}

fn escape(e: char) -> Node {
    let word = alloc::vec![('0', '9'), ('a', 'z'), ('A', 'Z'), ('_', '_')];
    let digit = alloc::vec![('0', '9')];
    let space = alloc::vec![(' ', ' '), ('\t', '\r')];
    match e {
        'n' => Node::Char('\n'),
        't' => Node::Char('\t'),
        'r' => Node::Char('\r'),
        'd' => Node::Class(digit, false),
        'D' => Node::Class(digit, true),
        'w' => Node::Class(word, false),
        'W' => Node::Class(word, true),
        's' => Node::Class(space, false),
        'S' => Node::Class(space, true),
        c => Node::Char(c),
    }
}

fn emit(n: &Node, p: &mut Vec<Inst>) -> Result<(), Error> {
    if p.len() > MAX_PROG {
        return err("expressão grande demais");
    }
    match n {
        Node::Empty => {}
        Node::Char(c) => p.push(Inst::Char(*c)),
        Node::Any => p.push(Inst::Any),
        Node::Class(r, neg) => p.push(Inst::Class(r.clone(), *neg)),
        Node::Bol => p.push(Inst::Bol),
        Node::Eol => p.push(Inst::Eol),
        Node::Group(x, idx) => {
            p.push(Inst::Save(2 * idx));
            emit(x, p)?;
            p.push(Inst::Save(2 * idx + 1));
        }
        Node::Cat(v) => {
            for x in v {
                emit(x, p)?;
            }
        }
        Node::Alt(v) => {
            let mut jumps = Vec::new();
            for (i, x) in v.iter().enumerate() {
                if i + 1 < v.len() {
                    let split = p.len();
                    p.push(Inst::Split(split + 1, 0));
                    emit(x, p)?;
                    jumps.push(p.len());
                    p.push(Inst::Jmp(0));
                    let next = p.len();
                    p[split] = Inst::Split(split + 1, next);
                } else {
                    emit(x, p)?;
                }
            }
            let end = p.len();
            for j in jumps {
                p[j] = Inst::Jmp(end);
            }
        }
        Node::Repeat(x, min, max) => {
            for _ in 0..*min {
                emit(x, p)?;
            }
            match max {
                None => {
                    let split = p.len();
                    p.push(Inst::Split(split + 1, 0));
                    emit(x, p)?;
                    p.push(Inst::Jmp(split));
                    let end = p.len();
                    p[split] = Inst::Split(split + 1, end);
                }
                Some(m) => {
                    let mut splits = Vec::new();
                    for _ in *min..*m {
                        splits.push(p.len());
                        p.push(Inst::Split(0, 0));
                        emit(x, p)?;
                    }
                    let end = p.len();
                    for s in splits {
                        p[s] = Inst::Split(s + 1, end);
                    }
                }
            }
        }
    }
    Ok(())
}

/// Trechos casados (em bytes) do casamento inteiro e de cada grupo.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Captures {
    slots: Vec<usize>,
}

impl Captures {
    /// Trecho do grupo `i` (0 = casamento inteiro); `None` se o grupo não participou.
    pub fn get(&self, i: usize) -> Option<(usize, usize)> {
        let (a, b) = (*self.slots.get(2 * i)?, *self.slots.get(2 * i + 1)?);
        (a != usize::MAX && b != usize::MAX).then_some((a, b))
    }

    /// Quantos grupos (contando o 0).
    pub fn len(&self) -> usize {
        self.slots.len() / 2
    }

    pub fn is_empty(&self) -> bool {
        false
    }
}

/// Expressão regular compilada.
#[derive(Debug, Clone)]
pub struct Regex {
    prog: Vec<Inst>,
    fold: bool,
    /// Quantos grupos de captura o padrão tem.
    groups: usize,
}

fn lower(c: char) -> char {
    c.to_lowercase().next().unwrap_or(c)
}

impl Regex {
    pub fn new(pattern: &str) -> Result<Self, Error> {
        Self::build(pattern, false)
    }

    /// Ignora diferença entre maiúsculas e minúsculas.
    pub fn new_icase(pattern: &str) -> Result<Self, Error> {
        Self::build(pattern, true)
    }

    /// Texto literal (sem metacaracteres).
    pub fn literal(text: &str, icase: bool) -> Self {
        let mut prog: Vec<Inst> = text.chars().map(|c| Inst::Char(if icase { lower(c) } else { c })).collect();
        prog.push(Inst::Match);
        Regex { prog, fold: icase, groups: 0 }
    }

    fn build(pattern: &str, fold: bool) -> Result<Self, Error> {
        let chars: Vec<char> = pattern.chars().collect();
        let mut p = Parser { s: &chars, i: 0, groups: 0 };
        let ast = p.alt()?;
        if p.i < chars.len() {
            return err("parêntese fechado sem abrir");
        }
        let mut prog = Vec::new();
        emit(&ast, &mut prog)?;
        prog.push(Inst::Match);
        if fold {
            for i in prog.iter_mut() {
                match i {
                    Inst::Char(c) => *c = lower(*c),
                    Inst::Class(r, _) => {
                        let extra: Vec<(char, char)> = r
                            .iter()
                            .flat_map(|&(a, b)| {
                                let mut v = Vec::new();
                                // só intervalos ASCII têm par de caixa simples
                                if a.is_ascii() && b.is_ascii() {
                                    let (x, y) = (a as u8, b as u8);
                                    for c in x..=y {
                                        let ch = c as char;
                                        if ch.is_ascii_alphabetic() {
                                            let o = if ch.is_ascii_lowercase() { ch.to_ascii_uppercase() } else { ch.to_ascii_lowercase() };
                                            v.push((o, o));
                                        }
                                    }
                                }
                                v
                            })
                            .collect();
                        r.extend(extra);
                    }
                    _ => {}
                }
            }
        }
        Ok(Regex { prog, fold, groups: p.groups })
    }

    /// Há casamento em algum ponto de `text`?
    pub fn is_match(&self, text: &str) -> bool {
        self.find(text).is_some()
    }

    /// Casamento mais à esquerda e mais longo: (início, fim) em bytes.
    pub fn find(&self, text: &str) -> Option<(usize, usize)> {
        self.find_at(text, 0)
    }

    /// Como [`find`](Self::find), começando a busca em `from` (índice de byte em fronteira de caractere).
    pub fn find_at(&self, text: &str, from: usize) -> Option<(usize, usize)> {
        let n = self.prog.len();
        let mut cur: Vec<(usize, usize)> = Vec::new(); // (pc, início), por prioridade
        let mut next: Vec<(usize, usize)> = Vec::new();
        let mut seen = alloc::vec![usize::MAX; n]; // geração em que o pc entrou na lista
        let mut generation = 0usize;
        let mut best: Option<(usize, usize)> = None;
        let mut pos = from;
        let total = text.len();
        loop {
            // novo ponto de partida (só enquanto não achou casamento)
            if best.is_none() {
                self.add(&mut cur, &mut seen, generation, 0, pos, pos, text);
            }
            for &(pc, start) in &cur {
                if matches!(self.prog[pc], Inst::Match) {
                    match best {
                        Some((s, e)) if start > s || (start == s && pos <= e) => {}
                        _ => best = Some((start, pos)),
                    }
                }
            }
            if pos >= total || (cur.is_empty() && best.is_some()) {
                break;
            }
            let ch = text[pos..].chars().next().unwrap();
            let len = ch.len_utf8();
            let cmp = if self.fold { lower(ch) } else { ch };
            generation += 1;
            next.clear();
            for &(pc, start) in &cur {
                if best.is_some_and(|(bs, _)| start > bs) {
                    continue;
                }
                let ok = match &self.prog[pc] {
                    Inst::Char(c) => *c == cmp,
                    Inst::Any => true,
                    Inst::Class(r, neg) => r.iter().any(|&(a, b)| ch >= a && ch <= b) != *neg,
                    _ => false,
                };
                if ok {
                    self.add(&mut next, &mut seen, generation, pc + 1, start, pos + len, text);
                }
            }
            core::mem::swap(&mut cur, &mut next);
            pos += len;
        }
        best
    }

    /// Quantos grupos de captura o padrão tem (sem contar o casamento inteiro).
    pub fn group_count(&self) -> usize {
        self.groups
    }

    /// Como [`find_at`](Self::find_at), com os trechos de cada grupo (`get(0)` = casamento inteiro).
    /// Entre casamentos de mesmo início e fim vale o de maior prioridade (esquerda primeiro).
    pub fn captures_at(&self, text: &str, from: usize) -> Option<Captures> {
        let n = self.prog.len();
        let slots = 2 * (self.groups + 1);
        type Th = (usize, usize, Vec<usize>);
        let mut cur: Vec<Th> = Vec::new();
        let mut next: Vec<Th> = Vec::new();
        let mut seen = alloc::vec![usize::MAX; n];
        let mut generation = 0usize;
        let mut best: Option<(usize, usize, Vec<usize>)> = None;
        let mut pos = from;
        let total = text.len();
        loop {
            if best.is_none() {
                let caps = alloc::vec![usize::MAX; slots];
                self.add_caps(&mut cur, &mut seen, generation, 0, pos, pos, text, caps);
            }
            for (pc, start, caps) in &cur {
                if matches!(self.prog[*pc], Inst::Match) {
                    match &best {
                        Some((s, e, _)) if *start > *s || (*start == *s && pos <= *e) => {}
                        _ => best = Some((*start, pos, caps.clone())),
                    }
                }
            }
            if pos >= total || (cur.is_empty() && best.is_some()) {
                break;
            }
            let ch = text[pos..].chars().next().unwrap();
            let len = ch.len_utf8();
            let cmp = if self.fold { lower(ch) } else { ch };
            generation += 1;
            next.clear();
            for (pc, start, caps) in &cur {
                if best.as_ref().is_some_and(|(bs, _, _)| *start > *bs) {
                    continue;
                }
                let ok = match &self.prog[*pc] {
                    Inst::Char(c) => *c == cmp,
                    Inst::Any => true,
                    Inst::Class(r, neg) => r.iter().any(|&(a, b)| ch >= a && ch <= b) != *neg,
                    _ => false,
                };
                if ok {
                    self.add_caps(&mut next, &mut seen, generation, pc + 1, *start, pos + len, text, caps.clone());
                }
            }
            core::mem::swap(&mut cur, &mut next);
            pos += len;
        }
        best.map(|(s, e, mut caps)| {
            caps[0] = s;
            caps[1] = e;
            Captures { slots: caps }
        })
    }

    #[allow(clippy::too_many_arguments)]
    fn add_caps(&self, list: &mut Vec<(usize, usize, Vec<usize>)>, seen: &mut [usize], generation: usize, pc: usize, start: usize, pos: usize, text: &str, caps: Vec<usize>) {
        let mut stack = alloc::vec![(pc, caps)];
        while let Some((pc, mut caps)) = stack.pop() {
            if seen[pc] == generation {
                continue;
            }
            seen[pc] = generation;
            match &self.prog[pc] {
                Inst::Jmp(t) => stack.push((*t, caps)),
                Inst::Save(k) => {
                    caps[*k] = pos;
                    stack.push((pc + 1, caps));
                }
                Inst::Split(a, b) => {
                    stack.push((*b, caps.clone()));
                    stack.push((*a, caps));
                }
                Inst::Bol => {
                    if pos == 0 {
                        stack.push((pc + 1, caps));
                    }
                }
                Inst::Eol => {
                    if pos == text.len() {
                        stack.push((pc + 1, caps));
                    }
                }
                _ => list.push((pc, start, caps)),
            }
        }
    }

    /// Segue `Split`/`Jmp`/âncoras a partir de `pc` e junta as instruções que consomem (ou casam) em `list`.
    #[allow(clippy::too_many_arguments)]
    fn add(&self, list: &mut Vec<(usize, usize)>, seen: &mut [usize], generation: usize, pc: usize, start: usize, pos: usize, text: &str) {
        let mut stack = alloc::vec![pc];
        while let Some(pc) = stack.pop() {
            if seen[pc] == generation {
                continue;
            }
            seen[pc] = generation;
            match &self.prog[pc] {
                Inst::Jmp(t) => stack.push(*t),
                Inst::Save(_) => stack.push(pc + 1),
                Inst::Split(a, b) => {
                    stack.push(*b);
                    stack.push(*a);
                }
                Inst::Bol => {
                    if pos == 0 {
                        stack.push(pc + 1);
                    }
                }
                Inst::Eol => {
                    if pos == text.len() {
                        stack.push(pc + 1);
                    }
                }
                _ => list.push((pc, start)),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn f(p: &str, t: &str) -> Option<(usize, usize)> {
        Regex::new(p).unwrap().find(t)
    }

    #[test]
    fn literais_e_pontos() {
        assert_eq!(f("abc", "xxabcxx"), Some((2, 5)));
        assert_eq!(f("a.c", "abc"), Some((0, 3)));
        assert_eq!(f("abc", "ab"), None);
        assert_eq!(f("", "abc"), Some((0, 0)));
        assert_eq!(f("ç.o", "ação"), Some((1, 6)));
    }

    #[test]
    fn ancoras() {
        assert_eq!(f("^ab", "abab"), Some((0, 2)));
        assert_eq!(f("^b", "ab"), None);
        assert_eq!(f("b$", "abb"), Some((2, 3)));
        assert_eq!(f("^$", ""), Some((0, 0)));
        assert_eq!(f("^$", "a"), None);
    }

    #[test]
    fn repeticoes() {
        assert_eq!(f("ab*c", "xacx abbbc"), Some((1, 3)));
        assert_eq!(f("a+", "baaac"), Some((1, 4)));
        assert_eq!(f("colou?r", "color"), Some((0, 5)));
        assert_eq!(f("a{2,3}", "aaaa"), Some((0, 3)));
        assert_eq!(f("a{2}", "a a aa"), Some((4, 6)));
        assert_eq!(f("a{2,}", "caaaa"), Some((1, 5)));
        assert_eq!(f("x{", "x{"), Some((0, 2)));
        assert_eq!(f("(ab)+", "ababab!"), Some((0, 6)));
    }

    #[test]
    fn alternancia_mais_longa() {
        assert_eq!(f("cat|dog", "hotdog"), Some((3, 6)));
        assert_eq!(f("a|ab", "ab"), Some((0, 2)));
        assert_eq!(f("abcd|c", "abcd"), Some((0, 4)));
        assert_eq!(f("(a|b)*c", "abbac"), Some((0, 5)));
    }

    #[test]
    fn classes() {
        assert_eq!(f("[a-c]+", "xxabcabx"), Some((2, 7)));
        assert_eq!(f("[^a-c]+", "abxyc"), Some((2, 4)));
        assert_eq!(f("[[:digit:]]+", "ab123c"), Some((2, 5)));
        assert_eq!(f("[]x]+", "a]x]"), Some((1, 4)));
        assert_eq!(f("[a-]+", "x-a-"), Some((1, 4)));
        assert_eq!(f("\\d+\\.\\d", "v 12.5"), Some((2, 6)));
        assert_eq!(f("\\w+", "  ab_1 "), Some((2, 6)));
        assert_eq!(f("\\S+", "  ab "), Some((2, 4)));
    }

    #[test]
    fn icase_e_literal() {
        assert!(Regex::new_icase("OlÁ").unwrap().is_match("diz olá"));
        assert!(Regex::new_icase("[a-c]x").unwrap().is_match("Bx"));
        assert!(Regex::literal("a.c", false).is_match("xa.c"));
        assert!(!Regex::literal("a.c", false).is_match("abc"));
        assert!(Regex::literal("A.C", true).is_match("xa.c"));
    }

    #[test]
    fn erros() {
        for p in ["(a", "a)", "[a", "*a", "a\\", "a{3,1}", "[z-a]", "[[:xx:]]"] {
            assert!(Regex::new(p).is_err(), "{p}");
        }
        assert!(Regex::new("a{1000}{1000}").is_err());
    }

    #[test]
    fn tempo_linear() {
        // (a*)*b sobre "aaaa...": exponencial com retrocesso; aqui é linear.
        let text: String = "a".repeat(20_000);
        assert_eq!(f("(a*)*b", &text), None);
        assert_eq!(f("(a|aa)+$", &text), Some((0, 20_000)));
    }

    #[test]
    fn find_at_continua() {
        let r = Regex::new("a+").unwrap();
        assert_eq!(r.find_at("aa b aaa", 2), Some((5, 8)));
    }

    #[test]
    fn captura_grupos() {
        let r = Regex::new("(a+)(b*)c").unwrap();
        let t = "xaabbc";
        let c = r.captures_at(t, 0).unwrap();
        assert_eq!(c.get(0), Some((1, 6)));
        assert_eq!(c.get(1), Some((1, 3)));
        assert_eq!(c.get(2), Some((3, 5)));
        assert_eq!(r.group_count(), 2);
        // grupo que não participou
        let r = Regex::new("(a)|(b)").unwrap();
        let c = r.captures_at("b", 0).unwrap();
        assert_eq!((c.get(1), c.get(2)), (None, Some((0, 1))));
        // repetição: vale a última volta
        let r = Regex::new("(ab|c)+").unwrap();
        let c = r.captures_at("abcab", 0).unwrap();
        assert_eq!((c.get(0), c.get(1)), (Some((0, 5)), Some((3, 5))));
        // partindo de `from`
        let r = Regex::new("(o)").unwrap();
        assert_eq!(r.captures_at("foo", 2).unwrap().get(1), Some((2, 3)));
        assert!(r.captures_at("fa", 0).is_none());
        // casa o mesmo que `find`
        for (p, t) in [("a*", "baaa"), ("(x|xy)(z?)", "xyz"), ("^(a)", "ba")] {
            let r = Regex::new(p).unwrap();
            assert_eq!(r.find(t), r.captures_at(t, 0).and_then(|c| c.get(0)), "{p} {t}");
        }
    }
}
