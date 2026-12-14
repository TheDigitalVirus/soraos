//! `patch [-pN] [-R] [-i diff] [--dry-run] [arquivo]` — aplica um diff unificado.
//!
//! Lê o diff de `-i` ou da entrada padrão. Cada bloco é procurado onde o cabeçalho manda e, se o
//! arquivo mudou, mais perto ou mais longe (sem fuzz: o contexto tem que casar). **Tudo ou nada**:
//! primeiro calcula o resultado de todos os arquivos; só se todos casam é que grava. `-pN` tira N
//! componentes do caminho, `-R` desfaz o diff, `--dry-run` só confere. Saída 0 = aplicado,
//! 1 = algum bloco não casou (nada foi gravado), 2 = erro.

use sora_text::patch as engine;

use crate::{Io, opts};

pub fn main(io: &mut Io) -> u8 {
    let mut dry = false;
    let mut args = io.rest();
    args.retain(|a| {
        if a == "--dry-run" {
            dry = true;
            false
        } else {
            true
        }
    });
    let p = match opts::parse(&args, "pi", "RN", false) {
        Ok(p) => p,
        Err(e) => {
            io.fail(&e);
            return 2;
        }
    };
    let strip = match p.value('p') {
        None => 0,
        Some(v) => match v.parse::<usize>() {
            Ok(n) => n,
            Err(_) => {
                io.fail(&format!("valor inválido para -p: '{v}'"));
                return 2;
            }
        },
    };
    let reverse = p.has('R');
    let src = p.value('i').unwrap_or("-").to_string();
    let Some(text) = io.input_or_fail(&src) else { return 2 };
    let files = match engine::parse(&text) {
        Ok(f) => f,
        Err(e) => {
            io.fail(&e);
            return 2;
        }
    };
    if p.operands.len() > 1 || (p.operands.len() == 1 && files.len() > 1) {
        io.fail("um arquivo de destino só serve para um diff de um arquivo");
        return 2;
    }

    // Fase 1: calcula tudo, sem tocar em nada.
    enum Act {
        Write(String, Vec<u8>),
        Remove(String),
    }
    let mut acts: Vec<Act> = Vec::new();
    let mut failed = false;
    for fp in &files {
        // No sentido inverso, criar vira apagar e apagar vira criar.
        let (old_n, new_n) = if reverse { (&fp.new_name, &fp.old_name) } else { (&fp.old_name, &fp.new_name) };
        let creating = old_n == "/dev/null";
        let deleting = new_n == "/dev/null";
        let target = match p.operands.first() {
            Some(t) => t.clone(),
            None => {
                let pick = if deleting { old_n } else { new_n };
                match engine::strip_path(pick, strip) {
                    Some(t) => t,
                    None => {
                        io.fail(&format!("o caminho '{pick}' não tem {strip} componente(s) para tirar com -p{strip}"));
                        return 2;
                    }
                }
            }
        };
        let orig = if creating {
            Vec::new()
        } else {
            match io.input(&target) {
                Ok(d) => d,
                Err(e) => {
                    io.fail(&format!("não foi possível abrir '{target}': {e}"));
                    return 2;
                }
            }
        };
        match engine::apply(&orig, &fp.hunks, reverse) {
            Ok((out, applied)) => {
                let verb = if dry { "conferido" } else { "aplicado" };
                io.puts(&format!("{verb}: {target}\n"));
                for (n, a) in applied.iter().enumerate() {
                    if a.offset != 0 {
                        io.puts(&format!("  bloco #{} com deslocamento de {} linha(s)\n", n + 1, a.offset));
                    }
                }
                if deleting && out.is_empty() {
                    acts.push(Act::Remove(target));
                } else {
                    acts.push(Act::Write(target, out));
                }
            }
            Err(e) => {
                io.fail(&format!("{target}: {e}"));
                failed = true;
            }
        }
    }
    if failed {
        io.fail("nada foi alterado");
        return 1;
    }
    if dry {
        return 0;
    }
    // Fase 2: grava.
    for a in acts {
        let r = match &a {
            Act::Write(t, d) => io.write_file(t, d).map_err(|e| (t.clone(), e)),
            Act::Remove(t) => io.remove_file(t).map_err(|e| (t.clone(), e)),
        };
        if let Err((t, e)) = r {
            io.fail(&format!("não foi possível gravar '{t}': {e}"));
            return 2;
        }
    }
    0
}

#[cfg(test)]
mod tests {
    use crate::testing::*;

    const DIFF: &str = "--- a/f.txt\n+++ b/f.txt\n@@ -1,3 +1,3 @@\n um\n-dois\n+DOIS\n tres\n";

    #[test]
    fn applies_with_strip() {
        let o = run_with("patch", &["-p1"], DIFF, &[("f.txt", "um\ndois\ntres\n")]);
        assert_eq!(o.code, 0, "{}", o.err);
        assert_eq!(o.out, "aplicado: f.txt\n");
        assert_eq!(o.written["f.txt"].as_deref(), Some("um\nDOIS\ntres\n"));
    }

    #[test]
    fn reverse_and_dry_run() {
        let f = [("f.txt", "um\nDOIS\ntres\n"), ("d.diff", DIFF)];
        let o = run_with("patch", &["-p1", "-R", "-i", "d.diff"], "", &f);
        assert_eq!(o.code, 0, "{}", o.err);
        assert_eq!(o.written["f.txt"].as_deref(), Some("um\ndois\ntres\n"));
        let o = run_with("patch", &["-p1", "-R", "--dry-run", "-i", "d.diff"], "", &f);
        assert_eq!(o.code, 0);
        assert!(o.written.is_empty());
        assert_eq!(o.out, "conferido: f.txt\n");
    }

    #[test]
    fn all_or_nothing() {
        let two = format!("{DIFF}--- a/g.txt\n+++ b/g.txt\n@@ -1 +1 @@\n-x\n+y\n");
        let f = [("f.txt", "um\ndois\ntres\n"), ("g.txt", "outro\n")];
        let o = run_with("patch", &["-p1"], &two, &f);
        assert_eq!(o.code, 1);
        assert!(o.written.is_empty(), "nada pode ser gravado: {:?}", o.written);
        assert!(o.err.contains("g.txt: bloco #1 não casa"), "{}", o.err);
        assert!(o.err.ends_with("patch: nada foi alterado\n"), "{}", o.err);
    }

    #[test]
    fn create_delete_and_explicit_target() {
        let new = "--- /dev/null\n+++ b/novo.txt\n@@ -0,0 +1,2 @@\n+a\n+b\n";
        let o = run_with("patch", &["-p1"], new, &[]);
        assert_eq!(o.code, 0, "{}", o.err);
        assert_eq!(o.written["novo.txt"].as_deref(), Some("a\nb\n"));
        let del = "--- a/novo.txt\n+++ /dev/null\n@@ -1,2 +0,0 @@\n-a\n-b\n";
        let o = run_with("patch", &["-p1"], del, &[("novo.txt", "a\nb\n")]);
        assert_eq!(o.written["novo.txt"], None);
        // arquivo explícito ignora os nomes do diff
        let o = run_with("patch", &["outro.txt"], DIFF, &[("outro.txt", "um\ndois\ntres\n")]);
        assert_eq!(o.written["outro.txt"].as_deref(), Some("um\nDOIS\ntres\n"));
    }

    #[test]
    fn errors() {
        assert_eq!(run_with("patch", &[], "lixo\n", &[]).code, 2);
        assert_eq!(run_with("patch", &["-p3"], DIFF, &[]).code, 2);
        assert_eq!(run_with("patch", &["-p1"], DIFF, &[]).code, 2); // arquivo não existe
    }

    #[test]
    fn diff_then_patch_roundtrip() {
        let a: String = (1..=50).map(|i| format!("linha {i}\n")).collect();
        let b = a.replace("linha 7\n", "sete\nmais\n").replace("linha 40\n", "");
        let f = [("a", a.as_str()), ("b", b.as_str())];
        let d = run_with("diff", &["a", "b"], "", &f);
        assert_eq!(d.code, 1);
        let o = run_with("patch", &["a"], &d.out, &f);
        assert_eq!(o.code, 0, "{}", o.err);
        assert_eq!(o.written["a"].as_deref(), Some(b.as_str()));
    }
}
