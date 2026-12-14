//! `tar -c|-x|-t [-v] [-z] [-f arquivo] [-C pasta] [membro...]` — arquivos tar.
//!
//! Lê ustar, pax e GNU (nomes longos); grava ustar (nome longo vira pax). `-z` comprime/descomprime
//! com gzip (na leitura, o gzip também é reconhecido sozinho). Sem `-f` (ou com `-f -`), usa a
//! saída/entrada padrão. A primeira opção pode vir sem o `-` (`tar czf a.tgz pasta`).
//!
//! **Extração segura:** nomes passam por `safe::clean` (sem `..`, sem caminho absoluto, sem
//! unidade, sem `\`), links e arquivos especiais nunca são criados e cada arquivo é gravado em
//! temporário + `rename`. Entrada recusada = aviso e saída 2, o resto continua. Datas não são
//! lidas do disco nem restauradas (`mtime` 0 ao criar).

use sora_archive::safe;
use sora_archive::tar::{self, Kind};
use sora_flate as flate;

use crate::gzip::LIMIT;
use crate::{Io, extract, opts};

pub fn main(io: &mut Io) -> u8 {
    let mut args = io.rest();
    if args.first().is_some_and(|a| !a.starts_with('-')) {
        args[0] = format!("-{}", args[0]);
    }
    let p = match opts::parse(&args, "fC", "cxtvzk", false) {
        Ok(p) => p,
        Err(e) => {
            io.fail(&e);
            return 2;
        }
    };
    let modes = ['c', 'x', 't'].iter().filter(|&&m| p.has(m)).count();
    if modes != 1 {
        io.fail("use exatamente uma das ações -c, -x ou -t");
        return 2;
    }
    let verbose = p.has('v');
    let gz = p.has('z');
    let archive = p.value('f').filter(|f| *f != "-").map(str::to_string);
    let base = p.value('C').unwrap_or("").to_string();
    if p.has('c') {
        create(io, &p.operands, archive, &base, gz, verbose)
    } else {
        let Some(raw) = io.input_or_fail(archive.as_deref().unwrap_or("-")) else { return 2 };
        let data = if gz || raw.starts_with(&[0x1F, 0x8B]) {
            match flate::gzip_decompress(&raw, LIMIT) {
                Ok((d, _)) => d,
                Err(e) => {
                    io.fail(&format!("gzip: {e}"));
                    return 2;
                }
            }
        } else {
            raw
        };
        let entries = match tar::read(&data) {
            Ok(e) => e,
            Err(e) => {
                io.fail(&format!("arquivo tar inválido: {e}"));
                return 2;
            }
        };
        if p.has('x') { extract_all(io, &entries, &p.operands, &base, verbose) } else { list(io, &entries, &p.operands, verbose) }
    }
}

fn wanted(clean: &str, members: &[String]) -> bool {
    members.is_empty()
        || members.iter().any(|m| {
            let m = m.trim_end_matches('/');
            clean == m || clean.strip_prefix(m).is_some_and(|r| r.starts_with('/'))
        })
}

fn list(io: &mut Io, entries: &[tar::Entry], members: &[String], verbose: bool) -> u8 {
    for e in entries {
        let shown = safe::clean(&e.path).unwrap_or_else(|_| e.path.clone());
        if !wanted(&shown, members) {
            continue;
        }
        if verbose {
            let t = match e.kind {
                Kind::Dir => 'd',
                Kind::Symlink => 'l',
                Kind::Hardlink => 'h',
                Kind::File => '-',
                Kind::Other(_) => '?',
            };
            io.puts(&format!("{t}{:04o} {:>9} {}\n", e.mode, e.size, e.path));
        } else {
            io.puts(&format!("{}\n", e.path));
        }
    }
    0
}

fn extract_all(io: &mut Io, entries: &[tar::Entry], members: &[String], base: &str, verbose: bool) -> u8 {
    let mut status = 0;
    if !base.is_empty() {
        if let Err(e) = extract::mkdir_p(io, base) {
            io.fail(&e);
            return 2;
        }
    }
    for e in entries {
        let clean = match safe::clean(&e.path) {
            Ok(c) => c,
            Err(why) => {
                io.fail(&format!("'{}': {why}; entrada ignorada", e.path.escape_debug()));
                status = 2;
                continue;
            }
        };
        if clean.is_empty() || !wanted(&clean, members) {
            continue;
        }
        let dest = extract::join(base, &clean);
        match e.kind {
            Kind::Dir => {
                if let Err(m) = extract::mkdir_p(io, &dest) {
                    io.fail(&m);
                    status = 2;
                    continue;
                }
            }
            Kind::File => {
                if let Err(m) = extract::write_atomic(io, &dest, e.data) {
                    io.fail(&m);
                    status = 2;
                    continue;
                }
            }
            Kind::Symlink | Kind::Hardlink | Kind::Other(_) => {
                io.fail(&format!("'{clean}': link ou arquivo especial não é extraído; entrada ignorada"));
                status = 2;
                continue;
            }
        }
        if verbose {
            io.puts(&format!("{clean}\n"));
        }
    }
    status
}

fn collect(io: &mut Io, base: &str, rel: &str, out: &mut Vec<(String, bool)>, skip: &Option<String>) -> Result<(), String> {
    let real = extract::join(base, rel);
    if skip.as_deref() == Some(real.as_str()) {
        return Ok(());
    }
    if let Ok(mut items) = io.list(&real) {
        out.push((rel.to_string(), true));
        items.sort();
        for (name, _) in items {
            collect(io, base, &extract::join(rel, &name), out, skip)?;
        }
        return Ok(());
    }
    match io.input(&real) {
        Ok(_) => {
            out.push((rel.to_string(), false));
            Ok(())
        }
        Err(e) => Err(format!("não foi possível abrir '{real}': {e}")),
    }
}

fn create(io: &mut Io, operands: &[String], archive: Option<String>, base: &str, gz: bool, verbose: bool) -> u8 {
    if operands.is_empty() {
        io.fail("não vou criar um arquivo vazio: informe o que arquivar");
        return 2;
    }
    let skip = archive.as_ref().map(|a| extract::join(base, a)).or_else(|| archive.clone());
    let mut items: Vec<(String, bool)> = Vec::new();
    for op in operands {
        let clean = match safe::clean(op) {
            Ok(c) if !c.is_empty() => c,
            Ok(_) => ".".to_string(),
            Err(why) => {
                io.fail(&format!("'{op}': {why}; não arquivo"));
                return 2;
            }
        };
        let rel = if clean == "." { String::new() } else { clean };
        if let Err(e) = collect(io, base, &rel, &mut items, &skip) {
            io.fail(&e);
            return 2;
        }
    }
    let mut w = tar::Writer::new();
    for (rel, is_dir) in items {
        if rel.is_empty() {
            continue;
        }
        let r = if is_dir {
            w.add_dir(&rel, 0o755, 0)
        } else {
            let real = extract::join(base, &rel);
            match io.input(&real) {
                Ok(d) => w.add_file(&rel, &d, 0o644, 0),
                Err(e) => {
                    io.fail(&format!("não foi possível abrir '{real}': {e}"));
                    return 2;
                }
            }
        };
        if let Err(e) = r {
            io.fail(&format!("'{rel}': {e}"));
            return 2;
        }
        if verbose {
            // com a saída padrão ocupada pelo tar, o relato vai para o erro
            let line = format!("{rel}\n");
            if archive.is_some() { io.puts(&line) } else { io.fail(rel.as_str()) }
        }
    }
    let mut bytes = w.finish();
    if gz {
        bytes = flate::gzip_compress(&bytes, None, 0);
    }
    match archive {
        Some(a) => {
            if let Err(e) = io.write_file(&a, &bytes) {
                io.fail(&format!("não foi possível gravar '{a}': {e}"));
                return 2;
            }
        }
        None => io.put(&bytes),
    }
    0
}

#[cfg(test)]
mod tests {
    use crate::testing::*;
    use sora_archive::tar as t;

    fn sample() -> Vec<(&'static str, &'static [u8])> {
        vec![("src/a.txt", b"alfa\n"), ("src/sub/b.txt", b"beta\n"), ("src/sub/c.bin", &[0u8, 1, 2, 255])]
    }

    #[test]
    fn create_list_extract_roundtrip() {
        for z in [false, true] {
            let flags = if z { "-czf" } else { "-cf" };
            let o = run_fs("tar", &[flags, "out.tar", "src"], b"", &sample());
            assert_eq!(o.code, 0, "{}", o.err);
            let ar = o.files["out.tar"].clone();
            assert_eq!(z, ar.starts_with(&[0x1F, 0x8B]));
            let l = run_fs("tar", &["-tf", "out.tar"], b"", &[("out.tar", &ar)]);
            assert_eq!(String::from_utf8_lossy(&l.out), "src/\nsrc/a.txt\nsrc/sub/\nsrc/sub/b.txt\nsrc/sub/c.bin\n");
            let x = run_fs("tar", &["xf", "out.tar", "-C", "dest"], b"", &[("out.tar", &ar)]);
            assert_eq!(x.code, 0, "{}", x.err);
            assert_eq!(x.files["dest/src/a.txt"], b"alfa\n");
            assert_eq!(x.files["dest/src/sub/c.bin"], [0, 1, 2, 255]);
            assert!(x.dirs.contains("dest/src/sub"));
            assert!(x.files.keys().all(|k| !k.contains("sora-tmp")), "temporário sobrou: {:?}", x.files.keys());
        }
    }

    #[test]
    fn stdout_stdin_and_member_filter() {
        let o = run_fs("tar", &["-c", "src"], b"", &sample());
        let ar = o.out.clone();
        assert_eq!(ar.len() % 512, 0);
        let x = run_fs("tar", &["-x", "src/sub"], &ar, &[]);
        assert_eq!(x.code, 0, "{}", x.err);
        let mut keys: Vec<&str> = x.files.keys().map(String::as_str).collect();
        keys.sort();
        assert_eq!(keys, ["src/sub/b.txt", "src/sub/c.bin"]);
        let v = run_fs("tar", &["-tvf", "-"], &ar, &[]);
        assert!(v.out.starts_with(b"d0755"), "{}", String::from_utf8_lossy(&v.out));
    }

    #[test]
    fn extraction_refuses_unsafe_entries() {
        let mut w = t::Writer::new();
        w.add_file("../fora.txt", b"x", 0o644, 0).unwrap();
        w.add_file("/abs.txt", b"x", 0o644, 0).unwrap();
        w.add_file("a/../../b.txt", b"x", 0o644, 0).unwrap();
        w.add_file("C:/win.txt", b"x", 0o644, 0).unwrap();
        w.add_file("ok/./bom.txt", b"bom", 0o644, 0).unwrap();
        let ar = w.finish();
        let x = run_fs("tar", &["-xf", "a.tar"], b"", &[("a.tar", &ar)]);
        assert_eq!(x.code, 2);
        assert_eq!(x.err.matches("entrada ignorada").count(), 4, "{}", x.err);
        assert_eq!(x.files.keys().map(String::as_str).collect::<Vec<_>>(), ["a.tar", "ok/bom.txt"]);
    }

    #[test]
    fn extraction_never_creates_links() {
        // monta um tar com symlink "lnk -> /etc" e um arquivo que tentaria passar por ele
        let mut w = t::Writer::new();
        w.add_file("lnk/escape.txt", b"x", 0o644, 0).unwrap();
        let mut ar = w.finish();
        // vira o 1º cabeçalho em symlink com alvo absoluto (recalcula a soma)
        let mut h = ar[..512].to_vec();
        h[0..3].copy_from_slice(b"lnk");
        h[3..14].fill(0);
        h[156] = b'2';
        h[157..161].copy_from_slice(b"/etc");
        h[148..156].fill(b' ');
        let sum: u32 = h.iter().map(|&b| b as u32).sum();
        h[148..154].copy_from_slice(format!("{sum:06o}").as_bytes());
        h[154] = 0;
        ar[..512].copy_from_slice(&h);
        let x = run_fs("tar", &["-xf", "a.tar"], b"", &[("a.tar", &ar)]);
        assert_eq!(x.code, 2);
        assert!(x.err.contains("link ou arquivo especial"), "{}", x.err);
        assert_eq!(x.files.len(), 1); // só o próprio a.tar
    }

    #[test]
    fn usage_errors() {
        assert_eq!(run_fs("tar", &[], b"", &[]).code, 2);
        assert_eq!(run_fs("tar", &["-cx"], b"", &[]).code, 2);
        assert_eq!(run_fs("tar", &["-cf", "a.tar"], b"", &[]).code, 2);
        assert_eq!(run_fs("tar", &["-cf", "a.tar", "nada"], b"", &[]).code, 2);
        assert_eq!(run_fs("tar", &["-cf", "a.tar", "../x"], b"", &[("../x", b"")]).code, 2);
        let o = run_fs("tar", &["-tf", "a"], b"", &[("a", b"nao sou tar")]);
        assert_eq!(o.code, 2);
    }
}
