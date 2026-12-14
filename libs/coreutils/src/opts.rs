//! Análise mínima de opções curtas (`-n 5`, `-n5`, `-abc`, `--`).

/// Opções e operandos reconhecidos.
#[derive(Debug, Default)]
pub struct Parsed {
    /// Na ordem em que apareceram: letra e valor (só para as que levam valor).
    pub flags: Vec<(char, Option<String>)>,
    pub operands: Vec<String>,
}

impl Parsed {
    pub fn has(&self, c: char) -> bool {
        self.flags.iter().any(|(f, _)| *f == c)
    }

    /// Último valor dado a `c`.
    pub fn value(&self, c: char) -> Option<&str> {
        self.flags.iter().rev().find(|(f, _)| *f == c).and_then(|(_, v)| v.as_deref())
    }
}

/// `valued`: letras que levam valor; `plain`: letras sem valor. Com `numeric`, `-5` vira a opção `#`
/// com o valor `5` (o `head -5` antigo). Opção desconhecida: `Err("opção inválida -- 'x'")`.
pub fn parse(args: &[String], valued: &str, plain: &str, numeric: bool) -> Result<Parsed, String> {
    let mut p = Parsed::default();
    let mut i = 0;
    let mut only_operands = false;
    while i < args.len() {
        let a = &args[i];
        i += 1;
        if only_operands || a == "-" || !a.starts_with('-') {
            p.operands.push(a.clone());
            continue;
        }
        if a == "--" {
            only_operands = true;
            continue;
        }
        let body = &a[1..];
        if numeric && body.chars().all(|c| c.is_ascii_digit()) {
            p.flags.push(('#', Some(body.to_string())));
            continue;
        }
        let mut chars = body.char_indices();
        while let Some((pos, c)) = chars.next() {
            if valued.contains(c) {
                let rest = &body[pos + c.len_utf8()..];
                let value = if !rest.is_empty() {
                    rest.to_string()
                } else if i < args.len() {
                    i += 1;
                    args[i - 1].clone()
                } else {
                    return Err(format!("a opção requer um argumento -- '{c}'"));
                };
                p.flags.push((c, Some(value)));
                break;
            } else if plain.contains(c) {
                p.flags.push((c, None));
            } else {
                return Err(format!("opção inválida -- '{c}'"));
            }
        }
    }
    Ok(p)
}

/// Analisa ou avisa o erro e devolve o código 2.
pub fn parse_or_fail(
    io: &mut crate::Io,
    valued: &str,
    plain: &str,
    numeric: bool,
) -> Result<Parsed, u8> {
    let args = io.rest();
    parse(&args, valued, plain, numeric).map_err(|e| {
        io.fail(&e);
        2
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(a: &[&str], valued: &str, plain: &str, numeric: bool) -> Result<Parsed, String> {
        parse(&a.iter().map(|s| s.to_string()).collect::<Vec<_>>(), valued, plain, numeric)
    }

    #[test]
    fn short_options() {
        let r = p(&["-n", "5", "-qv", "f", "-", "--", "-x"], "n", "qv", false).unwrap();
        assert_eq!(r.value('n'), Some("5"));
        assert!(r.has('q') && r.has('v'));
        assert_eq!(r.operands, ["f", "-", "-x"]);
        assert_eq!(p(&["-n5"], "n", "", false).unwrap().value('n'), Some("5"));
        assert_eq!(p(&["-12"], "n", "", true).unwrap().value('#'), Some("12"));
        assert!(p(&["-z"], "n", "", false).unwrap_err().contains("'z'"));
        assert!(p(&["-n"], "n", "", false).is_err());
    }
}
