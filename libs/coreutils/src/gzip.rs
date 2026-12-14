//! `gzip [-dcktf1-9] [arquivo...]`, `gunzip` e `zcat` — compressão gzip.
//!
//! Sem arquivos (ou com `-`) lê a entrada padrão e escreve na saída padrão. Com arquivos, `gzip x`
//! cria `x.gz` e apaga `x` (a menos que `-k` ou `-c`); `gunzip x.gz` faz o inverso. Não sobrescreve
//! sem `-f`. O nível (`-1`..`-9`) é aceito e ignorado: há um só. Saída 0 = ok, 1 = erro.

use sora_flate as flate;

use crate::{Io, extract, opts};

/// Teto da saída descomprimida (proteção contra bombas de compressão).
pub const LIMIT: usize = 256 << 20;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    /// `gzip`: comprime, ou descomprime com `-d`.
    Auto,
    /// `gunzip`.
    Decompress,
    /// `zcat`.
    Cat,
}

pub fn main(io: &mut Io, mode: Mode) -> u8 {
    let p = match opts::parse_or_fail(io, "", "dcktf123456789", false) {
        Ok(p) => p,
        Err(c) => return c,
    };
    let decompress = mode != Mode::Auto || p.has('d') || p.has('t');
    let to_stdout = mode == Mode::Cat || p.has('c');
    let test = p.has('t');
    let keep = p.has('k');
    let force = p.has('f');
    let mut files = p.operands.clone();
    if files.is_empty() {
        files.push("-".to_string());
    }
    let mut status = 0;
    for f in &files {
        let Some(data) = io.input_or_fail(f) else {
            status = 1;
            continue;
        };
        let (name_in, name_out) = if f == "-" {
            (None, None)
        } else if decompress {
            match f.strip_suffix(".gz").or_else(|| f.strip_suffix(".tgz")) {
                Some(base) if !base.is_empty() && f.ends_with(".gz") => (Some(f.clone()), Some(base.to_string())),
                Some(base) if !base.is_empty() => (Some(f.clone()), Some(format!("{base}.tar"))),
                _ => {
                    if !to_stdout && !test {
                        io.fail(&format!("{f}: sufixo desconhecido -- ignorado"));
                        status = 1;
                        continue;
                    }
                    (Some(f.clone()), None)
                }
            }
        } else {
            (Some(f.clone()), Some(format!("{f}.gz")))
        };
        let result: Vec<u8> = if decompress {
            match flate::gzip_decompress(&data, LIMIT) {
                Ok((d, _)) => d,
                Err(e) => {
                    io.fail(&format!("{f}: {e}"));
                    status = 1;
                    continue;
                }
            }
        } else {
            let base = f.rsplit('/').next().unwrap_or(f);
            flate::gzip_compress(&data, if f == "-" { None } else { Some(base) }, 0)
        };
        if test {
            continue;
        }
        if to_stdout || name_out.is_none() {
            io.put(&result);
            continue;
        }
        let out_path = name_out.unwrap();
        if !force && extract::exists(io, &out_path) {
            io.fail(&format!("{out_path} já existe; não sobrescrevo (use -f)"));
            status = 1;
            continue;
        }
        if let Err(e) = io.write_file(&out_path, &result) {
            io.fail(&format!("não foi possível gravar '{out_path}': {e}"));
            status = 1;
            continue;
        }
        if !keep {
            if let Some(src) = name_in {
                if let Err(e) = io.remove_file(&src) {
                    io.fail(&format!("não foi possível apagar '{src}': {e}"));
                    status = 1;
                }
            }
        }
    }
    status
}

#[cfg(test)]
mod tests {
    use crate::testing::*;

    #[test]
    fn stdin_roundtrip() {
        let z = run_fs("gzip", &[], b"ola ola ola ola\n", &[]);
        assert_eq!(z.code, 0, "{}", z.err);
        assert_eq!(&z.out[..2], &[0x1F, 0x8B]);
        let d = run_fs("gunzip", &[], &z.out, &[]);
        assert_eq!(d.out, b"ola ola ola ola\n");
        let d = run_fs("gzip", &["-d"], &z.out, &[]);
        assert_eq!(d.out, b"ola ola ola ola\n");
        let d = run_fs("zcat", &[], &z.out, &[]);
        assert_eq!(d.out, b"ola ola ola ola\n");
    }

    #[test]
    fn files_replace_original_unless_kept() {
        let o = run_fs("gzip", &["a.txt"], b"", &[("a.txt", b"conteudo\n")]);
        assert_eq!(o.code, 0, "{}", o.err);
        assert!(!o.files.contains_key("a.txt"));
        let gz = o.files["a.txt.gz"].clone();
        let o = run_fs("gunzip", &["a.txt.gz"], b"", &[("a.txt.gz", &gz)]);
        assert_eq!(o.files["a.txt"], b"conteudo\n");
        assert!(!o.files.contains_key("a.txt.gz"));
        let o = run_fs("gzip", &["-k", "a.txt"], b"", &[("a.txt", b"x")]);
        assert!(o.files.contains_key("a.txt") && o.files.contains_key("a.txt.gz"));
        // -c deixa tudo e escreve na saída
        let o = run_fs("gzip", &["-c", "a.txt"], b"", &[("a.txt", b"x")]);
        assert_eq!(&o.out[..2], &[0x1F, 0x8B]);
        assert_eq!(o.files.len(), 1);
    }

    #[test]
    fn refuses_overwrite_and_bad_input() {
        let o = run_fs("gzip", &["a"], b"", &[("a", b"x"), ("a.gz", b"velho")]);
        assert_eq!(o.code, 1);
        assert!(o.err.contains("já existe"), "{}", o.err);
        assert_eq!(o.files["a.gz"], b"velho");
        let o = run_fs("gzip", &["-f", "a"], b"", &[("a", b"x"), ("a.gz", b"velho")]);
        assert_eq!(o.code, 0);
        assert_ne!(o.files["a.gz"], b"velho");
        let o = run_fs("gunzip", &["a.txt"], b"", &[("a.txt", b"x")]);
        assert_eq!(o.code, 1);
        assert!(o.err.contains("sufixo desconhecido"));
        let o = run_fs("gunzip", &[], b"isto nao e gzip nao e gzip", &[]);
        assert_eq!(o.code, 1);
        assert!(o.err.contains("não é um arquivo gzip"), "{}", o.err);
        let o = run_fs("gzip", &["-t"], &run_fs("gzip", &[], b"abc", &[]).out, &[]);
        assert_eq!((o.code, o.out.len()), (0, 0));
    }

    #[test]
    fn corrupted_gzip_leaves_source() {
        let mut gz = run_fs("gzip", &[], b"abcabcabcabc", &[]).out;
        let n = gz.len();
        gz[n - 6] ^= 1;
        let o = run_fs("gunzip", &["x.gz"], b"", &[("x.gz", &gz)]);
        assert_eq!(o.code, 1);
        assert!(o.files.contains_key("x.gz") && !o.files.contains_key("x"));
    }
}
