//! `grep [-EFiv cnlLoqsHh r] [-e PADRÃO]... PADRÃO [arquivo...]` — procura linhas.
//!
//! Padrões em ERE (`sora-text`, tempo linear); `-F` literal. Sem arquivos lê a entrada padrão.
//! Saída 0 = alguma linha casou, 1 = nenhuma, 2 = erro.

use sora_text::Regex;

use crate::{Io, chomp, lines, opts};

pub fn main(io: &mut Io) -> u8 {
    // `-e` pode repetir: separa a mão antes de passar às opções comuns.
    let p = match opts::parse_or_fail(io, "e", "EFivcnlLoqsHhr", false) {
        Ok(p) => p,
        Err(c) => return c,
    };
    let mut pats: Vec<String> =
        p.flags.iter().filter(|(c, _)| *c == 'e').filter_map(|(_, v)| v.clone()).collect();
    let mut operands = p.operands.clone();
    if pats.is_empty() {
        if operands.is_empty() {
            io.fail("uso: grep [opções] PADRÃO [arquivo...]");
            return 2;
        }
        pats.push(operands.remove(0));
    }
    let icase = p.has('i');
    let mut res: Vec<Regex> = Vec::new();
    for pat in &pats {
        // várias linhas num -e valem como vários padrões
        for one in pat.split('\n') {
            let r = if p.has('F') { Ok(Regex::literal(one, icase)) } else if icase { Regex::new_icase(one) } else { Regex::new(one) };
            match r {
                Ok(r) => res.push(r),
                Err(e) => {
                    io.fail(&format!("padrão inválido '{one}': {e}"));
                    return 2;
                }
            }
        }
    }
    // arquivos (com -r, pastas viram os arquivos dentro delas)
    let mut files: Vec<String> = Vec::new();
    let recursive = p.has('r');
    if operands.is_empty() {
        if recursive { operands.push(".".to_string()); } else { operands.push("-".to_string()); }
    }
    let mut code_err = false;
    for o in &operands {
        if recursive && o != "-" {
            expand(io, o, &mut files, &mut code_err);
        } else {
            files.push(o.clone());
        }
    }
    let many = files.len() > 1 || recursive;
    let with_name = if p.has('h') { false } else { p.has('H') || many };
    let (invert, count, number, only_names, other_names, only_match, quiet, silent) = (
        p.has('v'), p.has('c'), p.has('n'), p.has('l'), p.has('L'), p.has('o'), p.has('q'), p.has('s'),
    );
    let mut any = false;
    for f in &files {
        let data = match io.input(f) {
            Ok(d) => d,
            Err(e) => {
                if !silent {
                    io.fail(&format!("não foi possível abrir '{f}': {e}"));
                }
                code_err = true;
                continue;
            }
        };
        let shown = if f == "-" { "(entrada padrão)" } else { f.as_str() };
        let mut n_match = 0usize;
        for (i, raw) in lines(&data).into_iter().enumerate() {
            let line = String::from_utf8_lossy(chomp(raw)).into_owned();
            let hit = res.iter().any(|r| r.is_match(&line));
            if hit == invert {
                continue;
            }
            n_match += 1;
            any = true;
            if quiet {
                io.finish();
                return 0;
            }
            if count || only_names || other_names {
                continue;
            }
            let mut prefix = String::new();
            if with_name { prefix.push_str(shown); prefix.push(':'); }
            if number { prefix.push_str(&format!("{}:", i + 1)); }
            if only_match && !invert {
                let mut from = 0;
                while from <= line.len() {
                    let best = res.iter().filter_map(|r| r.find_at(&line, from)).min_by_key(|&(s, e)| (s, usize::MAX - e));
                    let Some((s, e)) = best else { break };
                    if e > s {
                        io.puts(&format!("{prefix}{}\n", &line[s..e]));
                        from = e;
                    } else {
                        // casamento vazio: avança um caractere
                        from = s + line[s..].chars().next().map_or(1, char::len_utf8);
                    }
                }
            } else {
                io.puts(&format!("{prefix}{line}\n"));
            }
        }
        if count {
            let pre = if with_name { format!("{shown}:") } else { String::new() };
            io.puts(&format!("{pre}{n_match}\n"));
        }
        if only_names && n_match > 0 {
            io.puts(&format!("{shown}\n"));
        }
        if other_names && n_match == 0 {
            io.puts(&format!("{shown}\n"));
        }
    }
    if code_err { 2 } else if any { 0 } else { 1 }
}

/// Arquivos dentro de `path` (ou o próprio, se for arquivo).
fn expand(io: &mut Io, path: &str, out: &mut Vec<String>, err: &mut bool) {
    let dir = if path == "." { "" } else { path };
    match io.list(dir) {
        Ok(entries) => {
            for (name, is_dir) in entries {
                let full = if path == "." { name.clone() } else { format!("{}/{name}", path.trim_end_matches('/')) };
                if is_dir {
                    expand(io, &full, out, err);
                } else {
                    out.push(full);
                }
            }
        }
        Err(_) => out.push(path.to_string()), // não é pasta: trata como arquivo
    }
    let _ = err;
}

#[cfg(test)]
mod tests {
    use crate::testing::*;

    const T: &str = "um gato\ndois cães\nTrês gatos\n";

    #[test]
    fn basico() {
        assert_eq!(run1("grep", &["gato"], T), "um gato\nTrês gatos\n");
        assert_eq!(run1("grep", &["-i", "três"], T), "Três gatos\n");
        assert_eq!(run1("grep", &["-v", "gato"], T), "dois cães\n");
        assert_eq!(run1("grep", &["-c", "gato"], T), "2\n");
        assert_eq!(run1("grep", &["-n", "cães"], T), "2:dois cães\n");
        assert_eq!(run1("grep", &["-E", "^(um|dois) "], T), "um gato\ndois cães\n");
        assert_eq!(run1("grep", &["-e", "um", "-e", "dois"], T), "um gato\ndois cães\n");
        assert_eq!(run1("grep", &["-F", "a.c"], "abc\na.c\n"), "a.c\n");
    }

    #[test]
    fn so_o_trecho() {
        assert_eq!(run1("grep", &["-o", "[0-9]+"], "a 12 b 345\n"), "12\n345\n");
        assert_eq!(run1("grep", &["-on", "x"], "xax\n"), "1:x\n1:x\n");
    }

    #[test]
    fn codigos_de_saida() {
        assert_eq!(run_with("grep", &["gato"], T, &[]).code, 0);
        assert_eq!(run_with("grep", &["zebra"], T, &[]).code, 1);
        assert_eq!(run_with("grep", &["(a"], T, &[]).code, 2);
        assert_eq!(run_with("grep", &[], "", &[]).code, 2);
        assert_eq!(run_with("grep", &["x", "nada"], "", &[]).code, 2);
        assert_eq!(run_with("grep", &["-q", "gato"], T, &[]).out, "");
    }

    #[test]
    fn arquivos_e_recursivo() {
        let f = [("a.txt", "x\nbusca\n"), ("d/b.txt", "busca aqui\n"), ("d/c.txt", "nada\n")];
        let o = run_with("grep", &["busca", "a.txt", "d/b.txt"], "", &f);
        assert_eq!(o.out, "a.txt:busca\nd/b.txt:busca aqui\n");
        let o = run_with("grep", &["-r", "busca"], "", &f);
        assert_eq!(o.out, "a.txt:busca\nd/b.txt:busca aqui\n");
        let o = run_with("grep", &["-l", "busca", "a.txt", "d/c.txt"], "", &f);
        assert_eq!(o.out, "a.txt\n");
        let o = run_with("grep", &["-L", "busca", "a.txt", "d/c.txt"], "", &f);
        assert_eq!(o.out, "d/c.txt\n");
        assert_eq!(run_with("grep", &["-h", "busca", "a.txt", "d/b.txt"], "", &f).out, "busca\nbusca aqui\n");
    }
}
