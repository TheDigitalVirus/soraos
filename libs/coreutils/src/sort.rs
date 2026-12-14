//! `sort [-r] [-n] [-u] [-f] [-b] [-k N] [-t C] [arquivo...]` — ordena linhas.
//!
//! Estável; `-k N` ordena pelo campo N (a partir de 1) até o fim da linha.

use crate::{Io, chomp, lines, opts};
use core::cmp::Ordering;

/// Número no começo do texto (espaços, sinal, dígitos, fração); sem número vale 0.
fn leading_number(s: &[u8]) -> f64 {
    let t = String::from_utf8_lossy(s);
    let t = t.trim_start();
    let end = t
        .char_indices()
        .find(|&(i, c)| !(c.is_ascii_digit() || c == '.' || (i == 0 && (c == '-' || c == '+'))))
        .map_or(t.len(), |(i, _)| i);
    t[..end].parse().unwrap_or(0.0)
}

/// Posição em que começa o campo `k` (a partir de 1); `None` se a linha tem menos campos.
fn field_start(line: &[u8], k: usize, sep: Option<u8>) -> Option<usize> {
    let mut start = 0;
    let mut idx = 1;
    let mut i = 0;
    while idx < k && i < line.len() {
        match sep {
            Some(s) => {
                if line[i] == s {
                    idx += 1;
                    start = i + 1;
                }
                i += 1;
            }
            None => {
                // campos separados por brancos; o branco inicial pertence ao campo seguinte
                while i < line.len() && (line[i] == b' ' || line[i] == b'\t') { i += 1; }
                while i < line.len() && !(line[i] == b' ' || line[i] == b'\t') { i += 1; }
                idx += 1;
                start = i;
            }
        }
    }
    if idx < k { None } else { Some(start) }
}

fn key<'a>(line: &'a [u8], field: Option<(usize, Option<usize>)>, sep: Option<u8>) -> &'a [u8] {
    let Some((a, b)) = field else { return line };
    let Some(s) = field_start(line, a, sep) else { return &[] };
    let e = match b {
        None => line.len(),
        Some(b) => field_start(line, b + 1, sep).map_or(line.len(), |e| if sep.is_some() { e - 1 } else { e }),
    };
    &line[s..e.max(s)]
}

/// `N` ou `N,M` (campos a partir de 1).
fn parse_k(v: &str) -> Option<(usize, Option<usize>)> {
    let (a, b) = match v.split_once(',') {
        Some((a, b)) => (a, Some(b)),
        None => (v, None),
    };
    let a: usize = a.parse().ok().filter(|n| *n >= 1)?;
    let b = match b {
        Some(b) => Some(b.parse::<usize>().ok().filter(|n| *n >= a)?),
        None => None,
    };
    Some((a, b))
}

pub fn main(io: &mut Io) -> u8 {
    let p = match opts::parse_or_fail(io, "kt", "rnufbc", false) {
        Ok(p) => p,
        Err(c) => return c,
    };
    let field = match p.value('k') {
        None => None,
        Some(v) => match parse_k(v) {
            Some(r) => Some(r),
            None => {
                io.fail(&format!("campo inválido: '{v}'"));
                return 2;
            }
        },
    };
    let sep = match p.value('t') {
        None => None,
        Some(t) if t.len() == 1 => Some(t.as_bytes()[0]),
        Some(_) => {
            io.fail("o separador deve ser um único byte");
            return 2;
        }
    };
    let files = if p.operands.is_empty() { vec!["-".to_string()] } else { p.operands.clone() };
    let mut all: Vec<Vec<u8>> = Vec::new();
    let mut code = 0;
    for f in &files {
        let Some(d) = io.input_or_fail(f) else {
            code = 2;
            continue;
        };
        all.extend(lines(&d).into_iter().map(|l| chomp(l).to_vec()));
    }
    let (num, fold, blanks) = (p.has('n'), p.has('f'), p.has('b'));
    let prep = |l: &[u8]| -> Vec<u8> {
        let mut k = key(l, field, sep);
        if blanks {
            while let [b' ' | b'\t', rest @ ..] = k { k = rest; }
        }
        if fold { k.to_ascii_lowercase() } else { k.to_vec() }
    };
    let cmp = |a: &Vec<u8>, b: &Vec<u8>| -> Ordering {
        let (ka, kb) = (prep(a), prep(b));
        let o = if num {
            leading_number(&ka).partial_cmp(&leading_number(&kb)).unwrap_or(Ordering::Equal)
        } else {
            ka.cmp(&kb)
        };
        o
    };
    if p.has('c') {
        for w in all.windows(2) {
            let o = cmp(&w[0], &w[1]);
            let bad = if p.has('r') { o == Ordering::Less } else { o == Ordering::Greater };
            if bad || (p.has('u') && o == Ordering::Equal) {
                io.fail("a entrada não está ordenada");
                return 1;
            }
        }
        return code;
    }
    all.sort_by(|a, b| {
        let o = cmp(a, b);
        if p.has('r') { o.reverse() } else { o }
    });
    if p.has('u') {
        all.dedup_by(|b, a| cmp(a, b) == Ordering::Equal);
    }
    for l in all {
        io.put(&l);
        io.put(b"\n");
    }
    code
}

#[cfg(test)]
mod tests {
    use crate::testing::*;

    #[test]
    fn basico() {
        assert_eq!(run1("sort", &[], "b\na\nc\n"), "a\nb\nc\n");
        assert_eq!(run1("sort", &["-r"], "b\na\nc\n"), "c\nb\na\n");
        assert_eq!(run1("sort", &["-u"], "b\na\nb\n"), "a\nb\n");
        assert_eq!(run1("sort", &[], "sem\nfim"), "fim\nsem\n");
        assert_eq!(run1("sort", &["-f"], "b\nA\nc\n"), "A\nb\nc\n");
    }

    #[test]
    fn numerico_e_campos() {
        assert_eq!(run1("sort", &["-n"], "10\n9\n100\n-3\nx\n"), "-3\nx\n9\n10\n100\n");
        assert_eq!(run1("sort", &["-nr"], "10\n9\n100\n"), "100\n10\n9\n");
        assert_eq!(run1("sort", &["-t:", "-k2", "-n"], "a:10\nb:9\nc:100\n"), "b:9\na:10\nc:100\n");
        assert_eq!(run1("sort", &["-k2"], "x b\ny a\n"), "y a\nx b\n");
    }

    #[test]
    fn estavel_e_checagem() {
        assert_eq!(run1("sort", &["-k1,1", "-f"], "a 2\nA 1\n"), "a 2\nA 1\n");
        assert_eq!(run_with("sort", &["-c"], "b\na\n", &[]).code, 1);
        assert_eq!(run_with("sort", &["-c"], "a\nb\n", &[]).code, 0);
    }
}
