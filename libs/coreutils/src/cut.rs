//! `cut -f LISTA [-d DELIM] [-s]` / `cut -c LISTA` / `cut -b LISTA` — recorta colunas.
//!
//! `LISTA`: `N`, `N-M`, `N-`, `-M`, separados por vírgula (a partir de 1).

use crate::{Io, chomp, lines, opts};

fn ranges(s: &str) -> Result<Vec<(usize, usize)>, String> {
    let mut out = Vec::new();
    for part in s.split(',') {
        let bad = || format!("lista inválida: '{s}'");
        let (a, b) = match part.split_once('-') {
            None => {
                let n: usize = part.parse().map_err(|_| bad())?;
                (n, n)
            }
            Some((a, b)) => {
                let a = if a.is_empty() { 1 } else { a.parse().map_err(|_| bad())? };
                let b = if b.is_empty() { usize::MAX } else { b.parse().map_err(|_| bad())? };
                (a, b)
            }
        };
        if a == 0 || b < a {
            return Err(bad());
        }
        out.push((a, b));
    }
    Ok(out)
}

fn picked(r: &[(usize, usize)], i: usize) -> bool {
    r.iter().any(|&(a, b)| i >= a && i <= b)
}

pub fn main(io: &mut Io) -> u8 {
    let p = match opts::parse_or_fail(io, "fdcb", "s", false) {
        Ok(p) => p,
        Err(c) => return c,
    };
    let modes = ['f', 'c', 'b'].iter().filter(|m| p.value(**m).is_some()).count();
    if modes != 1 {
        io.fail("é preciso exatamente um entre -f, -c e -b");
        return 2;
    }
    let delim = match p.value('d') {
        None => b'\t',
        Some(d) if d.len() == 1 => d.as_bytes()[0],
        Some(_) => {
            io.fail("o delimitador deve ser um único byte");
            return 2;
        }
    };
    let field_mode = p.value('f').is_some();
    let list = p.value('f').or(p.value('c')).or(p.value('b')).unwrap_or("");
    let r = match ranges(list) {
        Ok(r) => r,
        Err(e) => {
            io.fail(&e);
            return 2;
        }
    };
    let chars = p.value('c').is_some();
    let files = if p.operands.is_empty() { vec!["-".to_string()] } else { p.operands.clone() };
    let mut code = 0;
    for f in &files {
        let Some(data) = io.input_or_fail(f) else {
            code = 1;
            continue;
        };
        for raw in lines(&data) {
            let line = chomp(raw);
            let out: Vec<u8> = if field_mode {
                if !line.contains(&delim) {
                    if p.has('s') { continue; }
                    line.to_vec()
                } else {
                    let sel: Vec<&[u8]> = line
                        .split(|&b| b == delim)
                        .enumerate()
                        .filter(|(i, _)| picked(&r, i + 1))
                        .map(|(_, s)| s)
                        .collect();
                    sel.join(&delim)
                }
            } else if chars {
                let s = String::from_utf8_lossy(line);
                s.chars().enumerate().filter(|(i, _)| picked(&r, i + 1)).map(|(_, c)| c).collect::<String>().into_bytes()
            } else {
                line.iter().enumerate().filter(|(i, _)| picked(&r, i + 1)).map(|(_, &b)| b).collect()
            };
            io.put(&out);
            io.put(b"\n");
        }
    }
    code
}

#[cfg(test)]
mod tests {
    use crate::testing::*;

    #[test]
    fn campos() {
        let t = "a:b:c\nd:e:f\nsem\n";
        assert_eq!(run1("cut", &["-d", ":", "-f", "2"], t), "b\ne\nsem\n");
        assert_eq!(run1("cut", &["-d:", "-f1,3"], t), "a:c\nd:f\nsem\n");
        assert_eq!(run1("cut", &["-d:", "-f2-", "-s"], t), "b:c\ne:f\n");
        assert_eq!(run1("cut", &["-f1"], "x\ty\n"), "x\n");
    }

    #[test]
    fn caracteres() {
        assert_eq!(run1("cut", &["-c", "2-3"], "abcdef\n"), "bc\n");
        assert_eq!(run1("cut", &["-c", "-2,5-"], "abcdef\n"), "abef\n");
        assert_eq!(run1("cut", &["-c", "2"], "ação\n"), "ç\n");
    }

    #[test]
    fn erros() {
        assert_eq!(run_with("cut", &[], "", &[]).code, 2);
        assert_eq!(run_with("cut", &["-f0"], "", &[]).code, 2);
        assert_eq!(run_with("cut", &["-f", "3-1"], "", &[]).code, 2);
    }
}
