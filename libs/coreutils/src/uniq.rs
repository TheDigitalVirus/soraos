//! `uniq [-c] [-d] [-u] [-i] [entrada [saída]]` — colapsa linhas adjacentes repetidas.

use crate::{Io, chomp, lines, opts};

pub fn main(io: &mut Io) -> u8 {
    let p = match opts::parse_or_fail(io, "", "cdui", false) {
        Ok(p) => p,
        Err(c) => return c,
    };
    let path = p.operands.first().cloned().unwrap_or_else(|| "-".to_string());
    let Some(data) = io.input_or_fail(&path) else { return 1 };
    let fold = |l: &[u8]| -> Vec<u8> {
        if p.has('i') { chomp(l).to_ascii_lowercase() } else { chomp(l).to_vec() }
    };
    let mut groups: Vec<(Vec<u8>, usize, Vec<u8>)> = Vec::new(); // chave, contagem, primeira linha
    for l in lines(&data) {
        let k = fold(l);
        match groups.last_mut() {
            Some(g) if g.0 == k => g.1 += 1,
            _ => groups.push((k, 1, chomp(l).to_vec())),
        }
    }
    for (_, n, first) in groups {
        if (p.has('d') && n < 2) || (p.has('u') && n != 1) {
            continue;
        }
        if p.has('c') {
            io.puts(&format!("{n:>7} "));
        }
        io.put(&first);
        io.put(b"\n");
    }
    0
}

#[cfg(test)]
mod tests {
    use crate::testing::*;

    const T: &str = "a\na\nb\nc\nc\nc\nA\n";

    #[test]
    fn modos() {
        assert_eq!(run1("uniq", &[], T), "a\nb\nc\nA\n");
        assert_eq!(run1("uniq", &["-c"], T), "      2 a\n      1 b\n      3 c\n      1 A\n");
        assert_eq!(run1("uniq", &["-d"], T), "a\nc\n");
        assert_eq!(run1("uniq", &["-u"], T), "b\nA\n");
        assert_eq!(run1("uniq", &["-i"], T), "a\nb\nc\nA\n");
        assert_eq!(run1("uniq", &["-i", "-c"], "a\nA\nb\n"), "      2 a\n      1 b\n");
    }
}
