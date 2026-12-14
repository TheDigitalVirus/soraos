//! `tr [-d] [-s] [-c] CONJ1 [CONJ2]` — traduz, apaga ou comprime caracteres.
//!
//! Conjuntos: caracteres, intervalos `a-z`, escapes `\n \t \\` e as classes
//! `[:lower:] [:upper:] [:digit:] [:alpha:] [:alnum:] [:space:] [:blank:] [:punct:]`.

use crate::{Io, opts};

fn expand(s: &str) -> Result<Vec<char>, String> {
    let cs: Vec<char> = s.chars().collect();
    let mut out = Vec::new();
    let mut i = 0;
    while i < cs.len() {
        if cs[i] == '[' && cs.get(i + 1) == Some(&':') {
            let rest: String = cs[i + 2..].iter().collect();
            let end = rest.find(":]").ok_or_else(|| format!("classe sem fim em '{s}'"))?;
            let name = &rest[..end];
            let set: Vec<char> = match name {
                "lower" => ('a'..='z').collect(),
                "upper" => ('A'..='Z').collect(),
                "digit" => ('0'..='9').collect(),
                "alpha" => ('a'..='z').chain('A'..='Z').collect(),
                "alnum" => ('0'..='9').chain('a'..='z').chain('A'..='Z').collect(),
                "space" => vec![' ', '\t', '\n', '\r', '\x0b', '\x0c'],
                "blank" => vec![' ', '\t'],
                "punct" => (33u8..127).map(char::from).filter(|c| c.is_ascii_punctuation()).collect(),
                _ => return Err(format!("classe desconhecida: [:{name}:]")),
            };
            out.extend(set);
            i += 2 + name.chars().count() + 2;
            continue;
        }
        let c = if cs[i] == '\\' && i + 1 < cs.len() {
            i += 1;
            match cs[i] {
                'n' => '\n',
                't' => '\t',
                'r' => '\r',
                '0' => '\0',
                o => o,
            }
        } else {
            cs[i]
        };
        if cs.get(i + 1) == Some(&'-') && i + 2 < cs.len() {
            let hi = cs[i + 2];
            if hi < c {
                return Err(format!("intervalo invertido: {c}-{hi}"));
            }
            out.extend(c..=hi);
            i += 3;
        } else {
            out.push(c);
            i += 1;
        }
    }
    Ok(out)
}

pub fn main(io: &mut Io) -> u8 {
    let p = match opts::parse_or_fail(io, "", "dsc", false) {
        Ok(p) => p,
        Err(c) => return c,
    };
    let (del, sq, comp) = (p.has('d'), p.has('s'), p.has('c'));
    let need = if del && !sq { 1 } else if del || sq { 1 + usize::from(del && sq) } else { 2 };
    let need = if !del && sq { 1 } else { need };
    if p.operands.len() < need || p.operands.len() > 2 || (del && !sq && p.operands.len() != 1) {
        io.fail("quantidade de conjuntos inválida");
        return 2;
    }
    let set1 = match expand(&p.operands[0]) {
        Ok(v) => v,
        Err(e) => {
            io.fail(&e);
            return 2;
        }
    };
    let set2 = match p.operands.get(1).map(|s| expand(s)) {
        Some(Ok(v)) => v,
        Some(Err(e)) => {
            io.fail(&e);
            return 2;
        }
        None => Vec::new(),
    };
    let in1 = |c: char| set1.contains(&c) != comp;
    let translating = !del && !set2.is_empty();
    if translating && set2.is_empty() {
        io.fail("o segundo conjunto está vazio");
        return 2;
    }
    let map = |c: char| -> char {
        if !translating || !in1(c) {
            return c;
        }
        if comp {
            return *set2.last().unwrap();
        }
        let idx = set1.iter().position(|&x| x == c).unwrap();
        *set2.get(idx).unwrap_or_else(|| set2.last().unwrap())
    };
    let squeeze_set: &[char] = if translating || (sq && del) { &set2 } else { &set1 };
    let sq_has = |c: char| if comp && !translating && !del { !set1.contains(&c) } else { squeeze_set.contains(&c) };
    let data = io.stdin_all();
    let text = String::from_utf8_lossy(&data);
    let mut out = String::with_capacity(text.len());
    let mut last: Option<char> = None;
    for c in text.chars() {
        if del && in1(c) {
            continue;
        }
        let m = map(c);
        if sq && sq_has(m) && last == Some(m) {
            continue;
        }
        out.push(m);
        last = Some(m);
    }
    io.puts(&out);
    0
}

#[cfg(test)]
mod tests {
    use crate::testing::*;

    #[test]
    fn traduz() {
        assert_eq!(run1("tr", &["a-z", "A-Z"], "olá mundo\n"), "OLá MUNDO\n");
        assert_eq!(run1("tr", &["[:lower:]", "[:upper:]"], "abc\n"), "ABC\n");
        assert_eq!(run1("tr", &["abc", "x"], "aabbcc\n"), "xxxxxx\n");
        assert_eq!(run1("tr", &["\\n", " "], "a\nb\n"), "a b ");
    }

    #[test]
    fn apaga_e_comprime() {
        assert_eq!(run1("tr", &["-d", "0-9"], "a1b22c\n"), "abc\n");
        assert_eq!(run1("tr", &["-d", "-c", "0-9"], "a1b22c\n"), "122");
        assert_eq!(run1("tr", &["-s", " "], "a   b  c\n"), "a b c\n");
        assert_eq!(run1("tr", &["-s", "a-z", "A-Z"], "aabbc\n"), "ABC\n");
        assert_eq!(run1("tr", &["-cs", "[:alnum:]", "\\n"], "um, dois!\n"), "um\ndois\n");
    }

    #[test]
    fn erros() {
        assert_eq!(run_with("tr", &[], "", &[]).code, 2);
        assert_eq!(run_with("tr", &["a"], "", &[]).code, 2);
        assert_eq!(run_with("tr", &["z-a", "x"], "", &[]).code, 2);
    }
}
