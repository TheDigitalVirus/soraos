//! `head [-n N | -c N | -N] [arquivo...]` — primeiras linhas (padrão 10) ou bytes.

use crate::{Io, lines, opts};

pub fn main(io: &mut Io) -> u8 {
    let p = match opts::parse_or_fail(io, "nc", "qv", true) {
        Ok(p) => p,
        Err(c) => return c,
    };
    let (bytes, n) = match count(&p) {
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
            io.put(&data[..data.len().min(n)]);
        } else {
            for l in lines(&data).into_iter().take(n) {
                io.put(l);
            }
        }
    }
    code
}

/// (contar bytes?, quantidade)
pub(crate) fn count(p: &opts::Parsed) -> Result<(bool, usize), String> {
    let parse = |v: &str| v.parse::<usize>().map_err(|_| format!("quantidade inválida: '{v}'"));
    if let Some(v) = p.value('c') {
        return Ok((true, parse(v)?));
    }
    if let Some(v) = p.value('n').or_else(|| p.value('#')) {
        return Ok((false, parse(v)?));
    }
    Ok((false, 10))
}

#[cfg(test)]
mod tests {
    use crate::testing::*;

    const T: &str = "1\n2\n3\n4\n5\n6\n7\n8\n9\n10\n11\n12\n";

    #[test]
    fn padrao_e_n() {
        assert_eq!(run1("head", &[], T), "1\n2\n3\n4\n5\n6\n7\n8\n9\n10\n");
        assert_eq!(run1("head", &["-n", "2"], T), "1\n2\n");
        assert_eq!(run1("head", &["-3"], T), "1\n2\n3\n");
        assert_eq!(run1("head", &["-c", "4"], T), "1\n2\n");
        assert_eq!(run1("head", &["-n", "0"], T), "");
        assert_eq!(run1("head", &["-n", "5"], "sem\nfim"), "sem\nfim");
    }

    #[test]
    fn arquivos() {
        let o = run_with("head", &["-n", "1", "a", "b"], "", &[("a", "x\ny\n"), ("b", "z\n")]);
        assert_eq!(o.out, "==> a <==\nx\n\n==> b <==\nz\n");
        let o = run_with("head", &["nada"], "", &[]);
        assert_eq!(o.code, 1);
        assert!(o.err.starts_with("head: não foi possível abrir 'nada'"));
        assert_eq!(run_with("head", &["-n", "x"], "", &[]).code, 2);
    }
}
