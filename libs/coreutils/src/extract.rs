//! Escrita segura na extração de `tar` e `unzip`: pastas intermediárias, arquivo temporário e
//! troca de nome (o destino nunca fica pela metade).

use crate::Io;

/// Junta `base` e `rel` (`rel` já passou por `sora_archive::safe::clean`).
pub fn join(base: &str, rel: &str) -> String {
    let base = base.trim_end_matches('/');
    if base.is_empty() {
        rel.to_string()
    } else if rel.is_empty() {
        base.to_string()
    } else {
        format!("{base}/{rel}")
    }
}

/// O caminho existe como pasta?
pub fn is_dir(io: &mut Io, path: &str) -> bool {
    io.list(path).is_ok()
}

/// Cria `path` e as pastas que faltam acima dele.
pub fn mkdir_p(io: &mut Io, path: &str) -> Result<(), String> {
    let mut acc = String::new();
    for part in path.split('/').filter(|p| !p.is_empty()) {
        if !acc.is_empty() || path.starts_with('/') {
            acc.push('/');
        }
        acc.push_str(part);
        if is_dir(io, &acc) {
            continue;
        }
        if let Err(e) = io.make_dir(&acc) {
            if !is_dir(io, &acc) {
                return Err(format!("não foi possível criar a pasta '{acc}': {e}"));
            }
        }
    }
    Ok(())
}

/// Grava `data` em `path` por um arquivo temporário vizinho e `rename`; sem `rename` no host,
/// grava direto.
pub fn write_atomic(io: &mut Io, path: &str, data: &[u8]) -> Result<(), String> {
    let (dir, name) = match path.rsplit_once('/') {
        Some((d, n)) => (d, n),
        None => ("", path),
    };
    if !dir.is_empty() {
        mkdir_p(io, dir)?;
    }
    let tmp = if dir.is_empty() { format!(".{name}.sora-tmp") } else { format!("{dir}/.{name}.sora-tmp") };
    io.write_file(&tmp, data).map_err(|e| format!("não foi possível gravar '{path}': {e}"))?;
    match io.rename_file(&tmp, path) {
        Ok(()) => Ok(()),
        Err(_) => {
            // sem troca de nome (ou destino é uma pasta): tenta gravar direto e limpa o temporário
            let _ = io.remove_file(&tmp);
            io.write_file(path, data).map_err(|e| format!("não foi possível gravar '{path}': {e}"))
        }
    }
}

/// O arquivo existe (como arquivo)?
pub fn exists(io: &mut Io, path: &str) -> bool {
    io.input(path).is_ok() || is_dir(io, path)
}
