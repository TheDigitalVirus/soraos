//! `unzip [-lpoq] [-d pasta] arquivo.zip [membro...]` — extrai arquivos zip.
//!
//! Métodos *stored* e *deflate*, zip64. `-l` lista, `-p` escreve na saída padrão, `-o` sobrescreve
//! (sem ele, arquivo existente é pulado com aviso), `-d` escolhe a pasta, `-q` cala os nomes.
//! Mesma extração segura do `tar`: nomes limpos por `safe::clean`, links nunca criados, CRC
//! conferido, gravação por temporário + `rename`. Saída 0 = ok, 1 = avisos (pulou/ignorou algo),
//! 2 = erro.

use sora_archive::safe;
use sora_archive::zip::{Archive, Kind};

use crate::{Io, extract, opts};

/// Teto por entrada (proteção contra bombas de compressão).
const LIMIT: u64 = 256 << 20;

pub fn main(io: &mut Io) -> u8 {
    let p = match opts::parse_or_fail(io, "d", "lpoq", false) {
        Ok(p) => p,
        Err(c) => return c,
    };
    let Some(path) = p.operands.first().cloned() else {
        io.fail("uso: unzip [-lpoq] [-d pasta] arquivo.zip [membro...]");
        return 2;
    };
    let members: Vec<String> = p.operands[1..].to_vec();
    let Some(data) = io.input_or_fail(&path) else { return 2 };
    let ar = match Archive::open(&data) {
        Ok(a) => a,
        Err(e) => {
            io.fail(&format!("{path}: {e}"));
            return 2;
        }
    };
    let want = |name: &str| {
        members.is_empty()
            || members.iter().any(|m| {
                let m = m.trim_end_matches('/');
                name == m || name.strip_prefix(m).is_some_and(|r| r.starts_with('/'))
            })
    };
    if p.has('l') {
        io.puts("  Tamanho  Nome\n");
        let mut total = 0;
        let mut n = 0;
        for e in &ar.entries {
            let shown = safe::clean(&e.name).unwrap_or_else(|_| e.name.clone());
            if !want(&shown) {
                continue;
            }
            io.puts(&format!("{:>9}  {}\n", e.size, e.name));
            total += e.size;
            n += 1;
        }
        io.puts(&format!("{total:>9}  {n} arquivo(s)\n"));
        return 0;
    }
    let base = p.value('d').unwrap_or("").to_string();
    let to_stdout = p.has('p');
    let quiet = p.has('q') || to_stdout;
    let overwrite = p.has('o');
    if !to_stdout && !base.is_empty() {
        if let Err(e) = extract::mkdir_p(io, &base) {
            io.fail(&e);
            return 2;
        }
    }
    let mut status = 0;
    for e in &ar.entries {
        let clean = match safe::clean(&e.name) {
            Ok(c) => c,
            Err(why) => {
                io.fail(&format!("'{}': {why}; entrada ignorada", e.name.escape_debug()));
                status = status.max(1);
                continue;
            }
        };
        if clean.is_empty() || !want(&clean) {
            continue;
        }
        let dest = extract::join(&base, &clean);
        match e.kind {
            Kind::Symlink => {
                io.fail(&format!("'{clean}': link simbólico não é extraído; entrada ignorada"));
                status = status.max(1);
            }
            Kind::Dir => {
                if to_stdout {
                    continue;
                }
                if let Err(m) = extract::mkdir_p(io, &dest) {
                    io.fail(&m);
                    return 2;
                }
                if !quiet {
                    io.puts(&format!("   criando: {clean}/\n"));
                }
            }
            Kind::File => {
                let body = match ar.read(e, LIMIT) {
                    Ok(b) => b,
                    Err(er) => {
                        io.fail(&format!("'{clean}': {er}"));
                        status = 2;
                        continue;
                    }
                };
                if to_stdout {
                    io.put(&body);
                    continue;
                }
                if !overwrite && extract::exists(io, &dest) {
                    io.fail(&format!("'{dest}' já existe; pulando (use -o para sobrescrever)"));
                    status = status.max(1);
                    continue;
                }
                if let Err(m) = extract::write_atomic(io, &dest, &body) {
                    io.fail(&m);
                    status = 2;
                    continue;
                }
                if !quiet {
                    io.puts(&format!("  extraindo: {clean}\n"));
                }
            }
        }
    }
    status
}

#[cfg(test)]
mod tests {
    use crate::testing::*;

    const PY: &[u8] = include_bytes!("../../archive/tests/py.zip");

    #[test]
    fn list_and_extract() {
        let l = run_fs("unzip", &["-l", "a.zip"], b"", &[("a.zip", PY)]);
        assert_eq!(l.code, 0, "{}", l.err);
        let out = String::from_utf8_lossy(&l.out);
        assert!(out.contains("ola.txt") && out.contains("sub/rep.txt") && out.contains("3 arquivo(s)"), "{out}");
        let x = run_fs("unzip", &["a.zip", "-d", "dest"], b"", &[("a.zip", PY)]);
        assert_eq!(x.code, 0, "{}", x.err);
        assert_eq!(x.files["dest/ola.txt"], b"ola mundo\n");
        assert_eq!(x.files["dest/sub/rep.txt"], b"repete ".repeat(200));
        assert!(x.dirs.contains("dest/sub"));
        assert!(x.files.keys().all(|k| !k.contains("sora-tmp")));
        let p = run_fs("unzip", &["-p", "a.zip", "ola.txt"], b"", &[("a.zip", PY)]);
        assert_eq!(p.out, b"ola mundo\n");
        let m = run_fs("unzip", &["-q", "a.zip", "sub"], b"", &[("a.zip", PY)]);
        assert_eq!(m.files.keys().filter(|k| k.starts_with("sub/")).count(), 1);
        assert!(!m.files.contains_key("ola.txt"));
    }

    #[test]
    fn existing_files_need_dash_o() {
        let f: [(&str, &[u8]); 2] = [("a.zip", PY), ("ola.txt", b"antigo")];
        let x = run_fs("unzip", &["a.zip"], b"", &f);
        assert_eq!(x.code, 1);
        assert!(x.err.contains("já existe"));
        assert_eq!(x.files["ola.txt"], b"antigo");
        let x = run_fs("unzip", &["-o", "a.zip"], b"", &f);
        assert_eq!((x.code, x.files["ola.txt"].as_slice()), (0, &b"ola mundo\n"[..]));
    }

    #[test]
    fn errors() {
        assert_eq!(run_fs("unzip", &[], b"", &[]).code, 2);
        assert_eq!(run_fs("unzip", &["nada.zip"], b"", &[]).code, 2);
        let o = run_fs("unzip", &["x.zip"], b"", &[("x.zip", b"nao e zip")]);
        assert_eq!(o.code, 2);
        // CRC adulterado: a entrada é recusada e nada é gravado
        let mut bad = PY.to_vec();
        let i = bad.windows(4).position(|w| w == [0x50, 0x4B, 1, 2]).unwrap();
        bad[i + 16] ^= 0xFF;
        let o = run_fs("unzip", &["a.zip"], b"", &[("a.zip", &bad)]);
        assert_eq!(o.code, 2);
        assert!(o.err.contains("CRC"), "{}", o.err);
        assert!(!o.files.contains_key("ola.txt"));
    }
}
