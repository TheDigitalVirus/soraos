//! `find [caminho...] [-name GLOB] [-iname GLOB] [-type f|d] [-maxdepth N] [-mindepth N]`
//! — lista arquivos e pastas a partir de cada caminho (padrão `.`).
//!
//! `GLOB`: `*`, `?`, `[abc]`, `[a-z]`, `[!x]`. Caminhos saem como foram dados, mais `/nome`.

use crate::Io;

/// Casa `name` com o glob `pat` (sem `/`).
pub fn glob(pat: &str, name: &str, icase: bool) -> bool {
    let fold = |c: char| if icase { c.to_lowercase().next().unwrap_or(c) } else { c };
    let p: Vec<char> = pat.chars().map(fold).collect();
    let t: Vec<char> = name.chars().map(fold).collect();
    // programação dinâmica: m[j] = o padrão consumido até aqui casa t[..j]
    let mut cur = vec![false; t.len() + 1];
    cur[0] = true;
    let mut i = 0;
    while i < p.len() {
        let mut next = vec![false; t.len() + 1];
        match p[i] {
            '*' => {
                let mut any = false;
                for j in 0..=t.len() {
                    any |= cur[j];
                    next[j] = any;
                }
                i += 1;
            }
            '?' => {
                for j in 0..t.len() {
                    next[j + 1] = cur[j];
                }
                i += 1;
            }
            '[' => {
                let mut k = i + 1;
                let neg = matches!(p.get(k), Some('!' | '^'));
                if neg { k += 1; }
                let start = k;
                let mut set: Vec<(char, char)> = Vec::new();
                while k < p.len() && (p[k] != ']' || k == start) {
                    if k + 2 < p.len() && p[k + 1] == '-' && p[k + 2] != ']' {
                        set.push((p[k], p[k + 2]));
                        k += 3;
                    } else {
                        set.push((p[k], p[k]));
                        k += 1;
                    }
                }
                if k >= p.len() {
                    // colchete sem fim: `[` literal
                    for j in 0..t.len() {
                        next[j + 1] = cur[j] && t[j] == '[';
                    }
                    i += 1;
                } else {
                    for j in 0..t.len() {
                        next[j + 1] = cur[j] && (set.iter().any(|&(a, b)| t[j] >= a && t[j] <= b) != neg);
                    }
                    i = k + 1;
                }
            }
            '\\' if i + 1 < p.len() => {
                for j in 0..t.len() {
                    next[j + 1] = cur[j] && t[j] == p[i + 1];
                }
                i += 2;
            }
            c => {
                for j in 0..t.len() {
                    next[j + 1] = cur[j] && t[j] == c;
                }
                i += 1;
            }
        }
        cur = next;
    }
    cur[t.len()]
}

struct Filter {
    name: Option<(String, bool)>,
    kind: Option<char>,
    max_depth: usize,
    min_depth: usize,
}

pub fn main(io: &mut Io) -> u8 {
    let args = io.rest();
    let mut roots: Vec<String> = Vec::new();
    let mut f = Filter { name: None, kind: None, max_depth: usize::MAX, min_depth: 0 };
    let mut i = 0;
    while i < args.len() && !args[i].starts_with('-') {
        roots.push(args[i].clone());
        i += 1;
    }
    while i < args.len() {
        let key = args[i].as_str();
        let Some(val) = args.get(i + 1) else {
            io.fail(&format!("falta o argumento de '{key}'"));
            return 2;
        };
        match key {
            "-name" => f.name = Some((val.clone(), false)),
            "-iname" => f.name = Some((val.clone(), true)),
            "-type" if val == "f" || val == "d" => f.kind = val.chars().next(),
            "-maxdepth" | "-mindepth" => match val.parse::<usize>() {
                Ok(n) => if key == "-maxdepth" { f.max_depth = n } else { f.min_depth = n },
                Err(_) => {
                    io.fail(&format!("número inválido: '{val}'"));
                    return 2;
                }
            },
            _ => {
                io.fail(&format!("expressão não suportada: '{key} {val}'"));
                return 2;
            }
        }
        i += 2;
    }
    if roots.is_empty() {
        roots.push(".".to_string());
    }
    let mut code = 0;
    for r in &roots {
        let dir = if r == "." { "" } else { r.as_str() };
        // a própria raiz: é pasta se a listagem funciona
        let listing = io.list(dir);
        let root_is_dir = listing.is_ok();
        if !root_is_dir && io.input(r).is_err() {
            io.fail(&format!("'{r}': não existe"));
            code = 1;
            continue;
        }
        visit(io, r, if root_is_dir { Some(listing.unwrap_or_default()) } else { None }, 0, &f);
    }
    code
}

fn visit(io: &mut Io, path: &str, listing: Option<Vec<(String, bool)>>, depth: usize, f: &Filter) {
    let is_dir = listing.is_some();
    let base = path.rsplit('/').next().unwrap_or(path);
    let base = if path == "." { "." } else { base };
    let name_ok = f.name.as_ref().is_none_or(|(g, ic)| glob(g, base, *ic));
    let kind_ok = f.kind.is_none_or(|k| (k == 'd') == is_dir);
    if depth >= f.min_depth && name_ok && kind_ok {
        io.puts(&format!("{path}\n"));
    }
    if let Some(entries) = listing {
        if depth >= f.max_depth {
            return;
        }
        for (n, d) in entries {
            let child = if path == "." || path.is_empty() { if path == "." { format!("./{n}") } else { n.clone() } } else { format!("{}/{n}", path.trim_end_matches('/')) };
            let sub = if d { io.list(&child.trim_start_matches("./").to_string()).ok() } else { None };
            visit(io, &child, if d { Some(sub.unwrap_or_default()) } else { None }, depth + 1, f);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::glob;
    use crate::testing::*;

    #[test]
    fn globs() {
        assert!(glob("*.txt", "a.txt", false));
        assert!(!glob("*.txt", "a.txt.bak", false));
        assert!(glob("a?c", "abc", false));
        assert!(glob("[a-c]x", "bx", false));
        assert!(!glob("[!a-c]x", "bx", false));
        assert!(glob("*", "", false));
        assert!(glob("A*", "abc", true));
        assert!(glob("a*b*c", "aXXbYYc", false));
        assert!(!glob("a*b*c", "aXXbYY", false));
        assert!(glob("\\*", "*", false));
    }

    const F: [(&str, &str); 4] = [("a.txt", ""), ("d/b.txt", ""), ("d/e/c.md", ""), ("d/e/f.txt", "")];

    #[test]
    fn lista() {
        let o = run_with("find", &[], "", &F);
        assert_eq!(o.out, ".\n./a.txt\n./d\n./d/b.txt\n./d/e\n./d/e/c.md\n./d/e/f.txt\n");
        let o = run_with("find", &["d", "-name", "*.txt"], "", &F);
        assert_eq!(o.out, "d/b.txt\nd/e/f.txt\n");
        let o = run_with("find", &[".", "-type", "d"], "", &F);
        assert_eq!(o.out, ".\n./d\n./d/e\n");
        let o = run_with("find", &["d", "-maxdepth", "1", "-type", "f"], "", &F);
        assert_eq!(o.out, "d/b.txt\n");
        let o = run_with("find", &["d", "-mindepth", "2"], "", &F);
        assert_eq!(o.out, "d/e/c.md\nd/e/f.txt\n");
    }

    #[test]
    fn erros() {
        assert_eq!(run_with("find", &["nada"], "", &F).code, 1);
        assert_eq!(run_with("find", &["-foo", "x"], "", &F).code, 2);
        assert_eq!(run_with("find", &["-type", "x"], "", &F).code, 2);
        assert_eq!(run_with("find", &["a.txt"], "", &F).out, "a.txt\n");
    }
}
