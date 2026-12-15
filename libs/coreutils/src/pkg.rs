//! `pkg` — instala, lista e remove pacotes (I4c, ADR-037).
//!
//! ```text
//! pkg update [URL]       baixa e confere o índice do repositório (guarda a URL em .sora-pkg-repo)
//! pkg install NOME...    baixa o índice e cada pacote, e o sistema confere e instala
//! pkg upgrade [NOME...]  atualiza os pacotes instalados que têm versão mais nova no repositório
//! pkg list               pacotes instalados
//! pkg remove NOME...     remove pacotes instalados
//! ```
//! Quem baixa é este programa (`http://` ou `https://`); quem **confia** é o sistema (`sora:app/pkg`):
//! assinatura, hashes, política de capabilities e anti-rollback.

use crate::{Io, web};

/// Repositório gravado na pasta pessoal.
const REPO_FILE: &str = ".sora-pkg-repo";
const TIMEOUT_MS: u32 = 30_000;
const USAGE: &str = "uso: pkg update [URL] | install NOME... | upgrade [NOME...] | remove NOME... | list";

pub fn main(io: &mut Io) -> u8 {
    let args = io.rest();
    let (cmd, rest) = match args.split_first() {
        Some((c, r)) => (c.as_str(), r.to_vec()),
        None => {
            io.fail(USAGE);
            return 2;
        }
    };
    let r = match cmd {
        "update" => update(io, rest.first().map(String::as_str)),
        "install" if !rest.is_empty() => install(io, &rest),
        "upgrade" => upgrade(io, &rest),
        "remove" if !rest.is_empty() => remove(io, &rest),
        "list" if rest.is_empty() => list(io),
        _ => {
            io.fail(USAGE);
            return 2;
        }
    };
    match r {
        Ok(()) => 0,
        Err(e) => {
            io.fail(&e);
            1
        }
    }
}

/// `https://host/dir` → `https://host/dir/`.
fn normalize(url: &str) -> Result<String, String> {
    let u = url.trim();
    if !u.starts_with("http://") && !u.starts_with("https://") {
        return Err(format!("URL do repositório inválida: {u} (use http:// ou https://)"));
    }
    Ok(if u.ends_with('/') { u.to_string() } else { format!("{u}/") })
}

fn repo_url(io: &mut Io, given: Option<&str>) -> Result<String, String> {
    if let Some(u) = given {
        return normalize(u);
    }
    let b = io.input(REPO_FILE).map_err(|_| "nenhum repositório configurado (use: pkg update URL)".to_string())?;
    normalize(String::from_utf8_lossy(&b).lines().next().unwrap_or(""))
}

fn get(io: &mut Io, url: &str) -> Result<Vec<u8>, String> {
    let r = web::fetch(io, url, TIMEOUT_MS)?;
    if r.status != 200 {
        return Err(format!("{url}: o servidor respondeu HTTP {}", r.status));
    }
    Ok(r.body)
}

/// Baixa o índice e entrega ao sistema; devolve o texto conferido.
fn fetch_index(io: &mut Io, base: &str) -> Result<String, String> {
    let data = get(io, &format!("{base}index"))?;
    io.pkg()?.index(&data)
}

fn update(io: &mut Io, url: Option<&str>) -> Result<(), String> {
    let base = repo_url(io, url)?;
    let text = fetch_index(io, &base)?;
    if url.is_some() {
        io.write_file(REPO_FILE, format!("{base}\n").as_bytes())?;
    }
    let mut lines = text.lines();
    let head = lines.next().unwrap_or("");
    let (channel, generation) = head.split_once(' ').unwrap_or((head, "?"));
    let pkgs: Vec<&str> = lines.collect();
    io.puts(&format!("repositório {base}\ncanal {channel}, geração {generation}: {} pacote(s)\n", pkgs.len()));
    for l in pkgs {
        let f: Vec<&str> = l.split(' ').collect();
        if let [name, version, ..] = f.as_slice() {
            io.puts(&format!("  {name} {version}\n"));
        }
    }
    Ok(())
}

fn install(io: &mut Io, names: &[String]) -> Result<(), String> {
    let base = repo_url(io, None)?;
    let text = fetch_index(io, &base)?;
    for name in names {
        // `nome versão tamanho sha256 arquivo`: o sistema reconfere tudo; aqui só se acha o arquivo.
        let file = text
            .lines()
            .skip(1)
            .filter_map(|l| {
                let f: Vec<&str> = l.split(' ').collect();
                (f.len() == 5 && f[0] == name).then(|| f[4].to_string())
            })
            .next()
            .ok_or_else(|| format!("o repositório não tem o pacote {name}"))?;
        let data = get(io, &format!("{base}{file}"))?;
        let done = io.pkg()?.install(name, &data)?;
        io.puts(&format!("instalado: {done}\n"));
    }
    Ok(())
}

/// Versão `a.b.c` como números (partes não numéricas valem 0); `a` é mais nova que `b`?
fn newer(a: &str, b: &str) -> bool {
    let parts = |v: &str| v.split('.').map(|p| p.parse::<u64>().unwrap_or(0)).collect::<Vec<_>>();
    let (mut x, mut y) = (parts(a), parts(b));
    let n = x.len().max(y.len());
    x.resize(n, 0);
    y.resize(n, 0);
    x > y
}

/// Atualiza os instalados (ou só `names`) que o índice traz em versão mais nova.
fn upgrade(io: &mut Io, names: &[String]) -> Result<(), String> {
    let base = repo_url(io, None)?;
    let text = fetch_index(io, &base)?;
    let installed = io.pkg()?.installed();
    let mut todo: Vec<(String, String)> = Vec::new();
    for l in installed.lines() {
        let Some((name, have)) = l.split_once(' ') else { continue };
        if !names.is_empty() && !names.iter().any(|n| n == name) {
            continue;
        }
        let entry = text.lines().skip(1).map(|l| l.split(' ').collect::<Vec<_>>()).find(|f| f.len() == 5 && f[0] == name);
        if let Some(f) = entry
            && newer(f[1], have)
        {
            todo.push((name.to_string(), f[4].to_string()));
        }
    }
    for n in names {
        if !installed.lines().any(|l| l.split(' ').next() == Some(n.as_str())) {
            return Err(format!("{n} não está instalado"));
        }
    }
    if todo.is_empty() {
        io.puts("nenhum pacote para atualizar\n");
        return Ok(());
    }
    for (name, file) in todo {
        let data = get(io, &format!("{base}{file}"))?;
        let done = io.pkg()?.install(&name, &data)?;
        io.puts(&format!("atualizado: {done}\n"));
    }
    Ok(())
}

fn list(io: &mut Io) -> Result<(), String> {
    let text = io.pkg()?.installed();
    if text.is_empty() {
        io.puts("nenhum pacote instalado\n");
    } else {
        io.puts(&text);
    }
    Ok(())
}

fn remove(io: &mut Io, names: &[String]) -> Result<(), String> {
    for name in names {
        io.pkg()?.remove(name)?;
        io.puts(&format!("removido: {name}\n"));
    }
    Ok(())
}


#[cfg(test)]
mod tests {
    use super::*;
    use crate::PkgOps;
    use crate::testing::Canned;
    use std::collections::BTreeMap;

    #[derive(Default)]
    struct Mock {
        indexed: Vec<usize>,
        installed: Vec<(String, usize)>,
        removed: Vec<String>,
    }
    impl PkgOps for Mock {
        fn index(&mut self, d: &[u8]) -> Result<String, String> {
            self.indexed.push(d.len());
            Ok("stable 3\nbtop 1.2.0 4 aa btop.sorapkg\nhtop 2.0 4 bb htop.sorapkg\n".into())
        }
        fn install(&mut self, n: &str, d: &[u8]) -> Result<String, String> {
            self.installed.push((n.into(), d.len()));
            Ok(format!("{n} 1.2.0"))
        }
        fn installed(&mut self) -> String {
            self.installed.iter().map(|(n, _)| format!("{n} 1.2.0\n")).collect()
        }
        fn remove(&mut self, n: &str) -> Result<(), String> {
            self.removed.push(n.into());
            if n == "ruim" { Err("ruim não está instalado".into()) } else { Ok(()) }
        }
    }

    fn ok(body: &[u8]) -> Vec<u8> {
        let mut r = format!("HTTP/1.0 200 OK\r\nContent-Length: {}\r\n\r\n", body.len()).into_bytes();
        r.extend_from_slice(body);
        r
    }

    /// Executa `pkg` com rede de mentira, arquivos em memória (só `.sora-pkg-repo`) e o `Mock`.
    fn run(args: &[&str], files: &[(&str, &str)], conns: Vec<Vec<Vec<u8>>>, mock: &mut Mock) -> (u8, String, String, BTreeMap<String, String>, String) {
        let mut net = Canned::conns(conns);
        let store = std::cell::RefCell::new(files.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect::<BTreeMap<_, _>>());
        let (mut out, mut err) = (Vec::new(), Vec::new());
        let mut stdin = || None;
        let mut read = |p: &str| store.borrow().get(p).map(|s| s.as_bytes().to_vec()).ok_or_else(|| "não existe".to_string());
        let mut sink = |fd: u8, b: &[u8]| if fd == 1 { out.extend_from_slice(b) } else { err.extend_from_slice(b) };
        let mut write = |p: &str, d: &[u8]| {
            store.borrow_mut().insert(p.to_string(), String::from_utf8_lossy(d).into_owned());
            Ok(())
        };
        let mut rm = |_: &str| Ok(());
        let mut full = vec!["pkg".to_string()];
        full.extend(args.iter().map(|s| s.to_string()));
        let mut io = Io::new(full, vec![], &mut stdin, &mut read, &mut sink)
            .with_net(&mut net)
            .with_write(&mut write, &mut rm)
            .with_pkg(mock);
        let code = crate::run(&mut io);
        drop(io);
        let sent = String::from_utf8_lossy(&net.sent).into_owned();
        let saved = store.borrow().clone();
        (code, String::from_utf8_lossy(&out).into_owned(), String::from_utf8_lossy(&err).into_owned(), saved, sent)
    }

    #[test]
    fn update_saves_the_repo_and_lists() {
        let mut m = Mock::default();
        let (c, o, e, saved, sent) = run(&["update", "http://h:80/repo"], &[], vec![vec![ok(b"INDICE")]], &mut m);
        assert_eq!((c, e.as_str()), (0, ""));
        assert!(sent.starts_with("GET /repo/index HTTP/1.0"), "{sent}");
        assert_eq!(saved.get(REPO_FILE).map(String::as_str), Some("http://h:80/repo/\n"));
        assert_eq!(o, "repositório http://h:80/repo/\ncanal stable, geração 3: 2 pacote(s)\n  btop 1.2.0\n  htop 2.0\n");
        assert_eq!(m.indexed, [6]);
    }

    #[test]
    fn install_downloads_index_then_each_package() {
        let mut m = Mock::default();
        let conns = vec![vec![ok(b"INDICE")], vec![ok(b"PACOTE")]];
        let (c, o, e, _, sent) = run(&["install", "btop"], &[(REPO_FILE, "http://h/r/\n")], conns, &mut m);
        assert_eq!((c, o.as_str(), e.as_str()), (0, "instalado: btop 1.2.0\n", ""));
        assert!(sent.contains("GET /r/index ") && sent.contains("GET /r/btop.sorapkg "), "{sent}");
        assert_eq!(m.installed, [("btop".to_string(), 6)]);
    }

    #[test]
    fn errors() {
        let mut m = Mock::default();
        // Sem repositório configurado.
        let (c, _, e, _, _) = run(&["install", "btop"], &[], vec![], &mut m);
        assert_eq!(c, 1);
        assert!(e.contains("nenhum repositório"), "{e}");
        // Pacote que o índice não tem: nada é baixado além do índice.
        let (c, _, e, _, _) = run(&["install", "nada"], &[(REPO_FILE, "http://h/\n")], vec![vec![ok(b"I")]], &mut m);
        assert_eq!(c, 1);
        assert!(e.contains("não tem o pacote nada"), "{e}");
        // Servidor com 404.
        let nf = b"HTTP/1.0 404 Not Found\r\n\r\n".to_vec();
        let (c, _, e, _, _) = run(&["update", "http://h/"], &[], vec![vec![nf]], &mut m);
        assert_eq!(c, 1);
        assert!(e.contains("HTTP 404"), "{e}");
        // URL ruim e uso.
        assert_eq!(run(&["update", "ftp://x"], &[], vec![], &mut m).0, 1);
        assert_eq!(run(&[], &[], vec![], &mut m).0, 2);
        assert_eq!(run(&["install"], &[], vec![], &mut m).0, 2);
        assert_eq!(run(&["foo"], &[], vec![], &mut m).0, 2);
    }

    #[test]
    fn versions() {
        assert!(newer("1.2.1", "1.2.0") && newer("2.0", "1.9.9") && newer("1.10.0", "1.9.0"));
        assert!(!newer("1.2.0", "1.2.0") && !newer("1.2", "1.2.0") && !newer("1.1.9", "1.2.0"));
    }

    #[test]
    fn upgrade_installs_only_newer_ones() {
        // O índice do Mock traz btop 1.2.0 e htop 2.0; o instalado tem btop 1.1.0 (mais velho) e htop 2.0.
        struct Old(Mock);
        impl PkgOps for Old {
            fn index(&mut self, d: &[u8]) -> Result<String, String> {
                self.0.index(d)
            }
            fn install(&mut self, n: &str, d: &[u8]) -> Result<String, String> {
                self.0.install(n, d)
            }
            fn installed(&mut self) -> String {
                "btop 1.1.0\nhtop 2.0\n".into()
            }
            fn remove(&mut self, n: &str) -> Result<(), String> {
                self.0.remove(n)
            }
        }
        let mut old = Old(Mock::default());
        let mut net = Canned::conns(vec![vec![ok(b"INDICE")], vec![ok(b"PACOTE")]]);
        let (mut out, mut err) = (Vec::new(), Vec::new());
        let mut stdin = || None;
        let mut read = |p: &str| if p == REPO_FILE { Ok(b"http://h/r/\n".to_vec()) } else { Err("não existe".to_string()) };
        let mut sink = |fd: u8, b: &[u8]| if fd == 1 { out.extend_from_slice(b) } else { err.extend_from_slice(b) };
        let mut io = Io::new(vec!["pkg".into(), "upgrade".into()], vec![], &mut stdin, &mut read, &mut sink).with_net(&mut net).with_pkg(&mut old);
        assert_eq!(crate::run(&mut io), 0);
        drop(io);
        assert_eq!(String::from_utf8_lossy(&out), "atualizado: btop 1.2.0\n");
        let sent = String::from_utf8_lossy(&net.sent).into_owned();
        assert!(sent.contains("GET /r/btop.sorapkg ") && !sent.contains("htop.sorapkg"), "{sent}");
        assert_eq!(old.0.installed, [("btop".to_string(), 6)]);
    }

    #[test]
    fn list_and_remove() {
        let mut m = Mock::default();
        assert_eq!(run(&["list"], &[], vec![], &mut m).1, "nenhum pacote instalado\n");
        m.installed.push(("btop".into(), 1));
        assert_eq!(run(&["list"], &[], vec![], &mut m).1, "btop 1.2.0\n");
        let (c, o, _, _, _) = run(&["remove", "btop"], &[], vec![], &mut m);
        assert_eq!((c, o.as_str()), (0, "removido: btop\n"));
        let (c, _, e, _, _) = run(&["remove", "ruim"], &[], vec![], &mut m);
        assert_eq!(c, 1);
        assert!(e.contains("ruim não está instalado"), "{e}");
    }
}
