//! `wc [-lwcm] [arquivo...]` — linhas, palavras, bytes e caracteres.

use crate::{Io, opts};

#[derive(Default, Clone, Copy)]
struct Counts {
    lines: usize,
    words: usize,
    bytes: usize,
    chars: usize,
}

fn count(d: &[u8]) -> Counts {
    let mut c = Counts { bytes: d.len(), ..Default::default() };
    let mut in_word = false;
    for &b in d {
        if b == b'\n' {
            c.lines += 1;
        }
        if b & 0xC0 != 0x80 {
            c.chars += 1;
        }
        let space = matches!(b, b' ' | b'\t' | b'\n' | b'\r' | 0x0b | 0x0c);
        if space {
            in_word = false;
        } else if !in_word {
            in_word = true;
            c.words += 1;
        }
    }
    c
}

pub fn main(io: &mut Io) -> u8 {
    let p = match opts::parse_or_fail(io, "", "lwcm", false) {
        Ok(p) => p,
        Err(c) => return c,
    };
    let any = p.has('l') || p.has('w') || p.has('c') || p.has('m');
    let show = |c: char, default: bool| if any { p.has(c) } else { default };
    let (l, w, b, m) = (show('l', true), show('w', true), show('c', true), show('m', false));
    let files = if p.operands.is_empty() { vec!["-".to_string()] } else { p.operands.clone() };
    let explicit_stdin = p.operands.is_empty();
    let mut rows: Vec<(Counts, String)> = Vec::new();
    let mut code = 0;
    for f in &files {
        let Some(d) = io.input_or_fail(f) else {
            code = 1;
            continue;
        };
        rows.push((count(&d), if explicit_stdin { String::new() } else { f.clone() }));
    }
    if files.len() > 1 {
        let mut t = Counts::default();
        for (c, _) in &rows {
            t.lines += c.lines;
            t.words += c.words;
            t.bytes += c.bytes;
            t.chars += c.chars;
        }
        rows.push((t, "total".to_string()));
    }
    let fields = |c: &Counts| {
        let mut v = Vec::new();
        if l { v.push(c.lines); }
        if w { v.push(c.words); }
        if m { v.push(c.chars); }
        if b { v.push(c.bytes); }
        v
    };
    let width = rows.iter().flat_map(|(c, _)| fields(c)).max().map_or(1, |n| n.to_string().len());
    for (c, name) in &rows {
        let nums: Vec<String> = fields(c).iter().map(|n| format!("{n:>width$}")).collect();
        let mut line = nums.join(" ");
        if !name.is_empty() {
            line.push(' ');
            line.push_str(name);
        }
        line.push('\n');
        io.puts(&line);
    }
    code
}

#[cfg(test)]
mod tests {
    use crate::testing::*;

    #[test]
    fn contagens() {
        assert_eq!(run1("wc", &[], "a b\nc\n"), "2 3 6\n");
        assert_eq!(run1("wc", &["-l"], "a\nb\nc"), "2\n");
        assert_eq!(run1("wc", &["-w"], "  um  dois\ttrês \n"), "3\n");
        assert_eq!(run1("wc", &["-c"], "ação"), "6\n");
        assert_eq!(run1("wc", &["-m"], "ação"), "4\n");
        assert_eq!(run1("wc", &[], ""), "0 0 0\n");
    }

    #[test]
    fn varios_arquivos() {
        let o = run_with("wc", &["-l", "a", "b"], "", &[("a", "x\ny\n"), ("b", "z\n")]);
        assert_eq!(o.out, "2 a\n1 b\n3 total\n");
    }
}
