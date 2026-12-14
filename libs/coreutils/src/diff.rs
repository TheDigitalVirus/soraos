//! `diff [-u] [-U N] [-q] arquivo1 arquivo2` — diferenças linha a linha, no formato unificado.
//!
//! Só existe o formato unificado (é o que o `patch` lê); `-u` é aceito por costume e `-U N` muda o
//! contexto (3 por padrão). `-` é a entrada padrão. Saída 0 = iguais, 1 = diferem, 2 = erro.

use sora_text::diff as engine;

use crate::{Io, opts};

pub fn main(io: &mut Io) -> u8 {
    let p = match opts::parse_or_fail(io, "U", "uq", false) {
        Ok(p) => p,
        Err(c) => return c,
    };
    if p.operands.len() != 2 {
        io.fail("uso: diff [-u] [-U N] [-q] arquivo1 arquivo2");
        return 2;
    }
    let context = match p.value('U') {
        None => 3,
        Some(v) => match v.parse::<usize>() {
            Ok(n) => n,
            Err(_) => {
                io.fail(&format!("contexto inválido: '{v}'"));
                return 2;
            }
        },
    };
    let (an, bn) = (p.operands[0].clone(), p.operands[1].clone());
    if an == "-" && bn == "-" {
        io.fail("só um dos arquivos pode ser a entrada padrão");
        return 2;
    }
    let Some(a) = io.input_or_fail(&an) else { return 2 };
    let Some(b) = io.input_or_fail(&bn) else { return 2 };
    let (la, lb) = (engine::split_lines(&a), engine::split_lines(&b));
    if p.has('q') {
        if engine::differs(&engine::diff(&la, &lb)) {
            io.puts(&format!("Os arquivos {an} e {bn} são diferentes\n"));
            return 1;
        }
        return 0;
    }
    let out = engine::unified(&an, &bn, &la, &lb, context);
    if out.is_empty() {
        return 0;
    }
    io.put(&out);
    1
}

#[cfg(test)]
mod tests {
    use crate::testing::*;

    #[test]
    fn unified_output_and_exit_codes() {
        let f = [("a", "1\n2\n3\n"), ("b", "1\nX\n3\n"), ("c", "1\n2\n3\n")];
        let o = run_with("diff", &["a", "b"], "", &f);
        assert_eq!(o.code, 1);
        assert_eq!(o.out, "--- a\n+++ b\n@@ -1,3 +1,3 @@\n 1\n-2\n+X\n 3\n");
        let o = run_with("diff", &["-u", "a", "c"], "", &f);
        assert_eq!((o.code, o.out.as_str()), (0, ""));
        let o = run_with("diff", &["-U", "0", "a", "b"], "", &f);
        assert_eq!(o.out, "--- a\n+++ b\n@@ -2 +2 @@\n-2\n+X\n");
        let o = run_with("diff", &["-q", "a", "b"], "", &f);
        assert_eq!((o.code, o.out.as_str()), (1, "Os arquivos a e b são diferentes\n"));
    }

    #[test]
    fn stdin_and_errors() {
        let f = [("a", "x\n")];
        let o = run_with("diff", &["a", "-"], "y\n", &f);
        assert_eq!(o.code, 1);
        assert!(o.out.contains("-x\n+y\n"), "{}", o.out);
        let o = run_with("diff", &["a", "nada"], "", &f);
        assert_eq!(o.code, 2);
        assert!(o.err.contains("diff: não foi possível abrir 'nada'"));
        assert_eq!(run_with("diff", &["a"], "", &f).code, 2);
    }
}
