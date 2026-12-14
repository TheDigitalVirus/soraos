//! `tail [-n N | -n +N | -c N | -N] [arquivo...]` — últimas linhas (padrão 10) ou bytes.

use crate::{Io, lines, opts};

pub fn main(io: &mut Io) -> u8 {
    let p = match opts::parse_or_fail(io, "nc", "qv", true) {
        Ok(p) => p,
        Err(c) => return c,
    };
    let (bytes, from, n) = match spec(&p) {
        Ok(v) => v,
        Err(e) => {
            io.fail(&e);
            return 2;
        }
    };
    let files = if p.operands.is_empty() { vec!["-".to_string()] } else { p.operands.clone() };
    let header = (files.len() > 1 && !p.has('q')) || p.has('v');
    let mut code = 0;
    for (i, f) in files.iter().enumerate() {
        let Some(data) = io.input_or_fail(f) else {
            code = 1;
            continue;
        };
        if header {
            let name = if f == "-" { "entrada padrão" } else { f };
            io.puts(&format!("{}==> {name} <==\n", if i > 0 { "\n" } else { "" }));
        }
        if bytes {
            let start = if from { n.saturating_sub(1).min(data.len()) } else { data.len().saturating_sub(n) };
            io.put(&data[start..]);
        } else {
            let ls = lines(&data);
            let start = if from { n.saturating_sub(1).min(ls.len()) } else { ls.len().saturating_sub(n) };
            for l in &ls[start..] {
                io.put(l);
            }
        }
    }
    code
}

/// (bytes?, a partir de N (`+N`)?, N)
fn spec(p: &opts::Parsed) -> Result<(bool, bool, usize), String> {
    let (bytes, v) = if let Some(v) = p.value('c') {
        (true, v)
    } else if let Some(v) = p.value('n').or_else(|| p.value('#')) {
        (false, v)
    } else {
        return Ok((false, false, 10));
    };
    let (from, digits) = match v.strip_prefix('+') {
        Some(r) => (true, r),
        None => (false, v.strip_prefix('-').unwrap_or(v)),
    };
    let n = digits.parse::<usize>().map_err(|_| format!("quantidade inválida: '{v}'"))?;
    Ok((bytes, from, n))
}

#[cfg(test)]
mod tests {
    use crate::testing::*;

    const T: &str = "1\n2\n3\n4\n5\n6\n7\n8\n9\n10\n11\n12\n";

    #[test]
    fn ultimas() {
        assert_eq!(run1("tail", &[], T), "3\n4\n5\n6\n7\n8\n9\n10\n11\n12\n");
        assert_eq!(run1("tail", &["-n", "2"], T), "11\n12\n");
        assert_eq!(run1("tail", &["-2"], T), "11\n12\n");
        assert_eq!(run1("tail", &["-n", "+11"], T), "11\n12\n");
        assert_eq!(run1("tail", &["-c", "3"], T), "12\n");
        assert_eq!(run1("tail", &["-n", "2"], "a\nb\nc"), "b\nc");
        assert_eq!(run1("tail", &["-n", "0"], T), "");
        assert_eq!(run1("tail", &["-n", "+99"], T), "");
    }
}
