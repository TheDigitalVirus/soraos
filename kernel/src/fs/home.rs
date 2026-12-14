//! Pasta pessoal do usuário (`/data/home`) para `sora:app/fs` (A2a).
//!
//! Aplica as regras de `host_common::fs` (nomes 8.3 minúsculos, nada fora da
//! raiz) e traduz os erros do FAT32 para as mesmas mensagens da Linux Edition.
//! Confere cada pasta intermediária para dar os mesmos erros
//! (`não existe: a` antes de `a/b`).

use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec::Vec;

use sora_fat32::Error as FatError;
use sora_host_common::fs::{self as rules, Entry, Fs, FsError, MAX_FILE};

use super::vfs::{self, Error};

pub const ROOT: &str = "/data/home";

/// Cria `/data/home` se não existir.
pub fn ensure() -> Result<(), Error> {
    match vfs::mkdir(ROOT) {
        Ok(()) | Err(Error::Fat(FatError::AlreadyExists)) => Ok(()),
        Err(e) => Err(e),
    }
}

fn map(e: Error, key: &str) -> FsError {
    let key = key.to_string();
    match e {
        Error::NotFound => FsError::NotFound(key),
        Error::Fat(FatError::NotADirectory) => FsError::NotADirectory(key),
        Error::Fat(FatError::IsADirectory) => FsError::IsADirectory(key),
        Error::Fat(FatError::AlreadyExists) => FsError::AlreadyExists(key),
        Error::Fat(FatError::DirectoryNotEmpty) => FsError::NotEmpty(key),
        Error::Fat(FatError::InvalidName) => FsError::InvalidPath(key),
        Error::Fat(FatError::NoSpace) => FsError::NoSpace,
        e => FsError::Io(format!("{e:?}")),
    }
}

fn real(parts: &[&str]) -> String {
    if parts.is_empty() {
        ROOT.into()
    } else {
        format!("{ROOT}/{}", parts.join("/"))
    }
}

/// O que existe em `parts` (via listagem da pasta-mãe).
fn stat(parts: &[&str]) -> Result<Option<Entry>, FsError> {
    let Some((name, parent)) = parts.split_last() else {
        return Ok(Some(Entry {
            name: String::new(),
            is_dir: true,
            size: 0,
            mtime: 0,
        }));
    };
    let entries = vfs::list(&real(parent)).map_err(|e| map(e, &rules::canonical(parent)))?;
    Ok(entries
        .into_iter()
        .find(|e| e.name == *name)
        .map(|e| Entry {
            name: e.name,
            is_dir: e.is_dir,
            size: e.size,
            mtime: e.mtime,
        }))
}

/// Valida o caminho e confere as pastas intermediárias.
fn resolve(path: &str) -> Result<(Vec<&str>, String), FsError> {
    let parts = rules::parse(path)?;
    for i in 1..parts.len() {
        let prefix = &parts[..i];
        match stat(prefix)? {
            Some(e) if e.is_dir => {}
            Some(_) => return Err(FsError::NotADirectory(rules::canonical(prefix))),
            None => return Err(FsError::NotFound(rules::canonical(prefix))),
        }
    }
    let key = rules::canonical(&parts);
    Ok((parts, key))
}

/// Abre (e com `create`, cria vazio) um arquivo da pasta pessoal e devolve o caminho real no VFS.
/// Vale as mesmas regras de `sora:app/fs`: nomes 8.3, nada fora da raiz, pastas intermediárias
/// existentes. Diretórios são recusados.
pub fn open(path: &str, create: bool) -> Result<String, FsError> {
    let (parts, key) = resolve(path)?;
    if parts.is_empty() {
        return Err(FsError::IsADirectory(key));
    }
    match stat(&parts)? {
        Some(e) if e.is_dir => Err(FsError::IsADirectory(key)),
        Some(_) => Ok(real(&parts)),
        None if create => {
            vfs::write(&real(&parts), &[]).map_err(|e| map(e, &key))?;
            Ok(real(&parts))
        }
        None => Err(FsError::NotFound(key)),
    }
}

/// `Fs` da pasta pessoal sobre o VFS.
pub struct HomeFs;

impl Fs for HomeFs {
    fn read(&mut self, path: &str) -> Result<Vec<u8>, FsError> {
        let (parts, key) = resolve(path)?;
        match stat(&parts)? {
            None => Err(FsError::NotFound(key)),
            Some(e) if e.is_dir => Err(FsError::IsADirectory(key)),
            Some(e) if e.size > MAX_FILE as u64 => Err(FsError::TooLarge),
            Some(_) => vfs::read(&real(&parts)).map_err(|e| map(e, &key)),
        }
    }

    fn write(&mut self, path: &str, data: &[u8]) -> Result<(), FsError> {
        let (parts, key) = resolve(path)?;
        if parts.is_empty() || stat(&parts)?.is_some_and(|e| e.is_dir) {
            return Err(FsError::IsADirectory(key));
        }
        if data.len() > MAX_FILE {
            return Err(FsError::TooLarge);
        }
        vfs::write(&real(&parts), data).map_err(|e| map(e, &key))
    }

    fn list(&mut self, path: &str) -> Result<Vec<Entry>, FsError> {
        let (parts, key) = resolve(path)?;
        match stat(&parts)? {
            None => return Err(FsError::NotFound(key)),
            Some(e) if !e.is_dir => return Err(FsError::NotADirectory(key)),
            Some(_) => {}
        }
        let entries = vfs::list(&real(&parts)).map_err(|e| map(e, &key))?;
        Ok(rules::tidy(
            entries
                .into_iter()
                .map(|e| Entry {
                    name: e.name,
                    is_dir: e.is_dir,
                    size: e.size,
                    mtime: e.mtime,
                })
                .collect(),
        ))
    }

    fn mkdir(&mut self, path: &str) -> Result<(), FsError> {
        let (parts, key) = resolve(path)?;
        if parts.is_empty() || stat(&parts)?.is_some() {
            return Err(FsError::AlreadyExists(key));
        }
        vfs::mkdir(&real(&parts)).map_err(|e| map(e, &key))
    }

    fn remove(&mut self, path: &str) -> Result<(), FsError> {
        let (parts, key) = resolve(path)?;
        if parts.is_empty() {
            return Err(FsError::InvalidPath(path.into()));
        }
        match stat(&parts)? {
            None => return Err(FsError::NotFound(key)),
            Some(e) if e.is_dir => {
                let inside = vfs::list(&real(&parts)).map_err(|e| map(e, &key))?;
                if inside.iter().any(|e| e.name != "." && e.name != "..") {
                    return Err(FsError::NotEmpty(key));
                }
            }
            Some(_) => {}
        }
        vfs::remove(&real(&parts)).map_err(|e| map(e, &key))
    }

    fn rename(&mut self, from: &str, to: &str) -> Result<(), FsError> {
        let (pf, kf) = resolve(from)?;
        let (pt, kt) = resolve(to)?;
        if pf.is_empty() || pt.is_empty() {
            return Err(FsError::InvalidPath(from.into()));
        }
        let Some(src) = stat(&pf)? else {
            return Err(FsError::NotFound(kf));
        };
        if kf == kt {
            return Ok(());
        }
        if src.is_dir && kt.starts_with(&alloc::format!("{kf}/")) {
            return Err(FsError::InvalidPath(to.into()));
        }
        match stat(&pt)? {
            Some(d) if d.is_dir => return Err(FsError::IsADirectory(kt)),
            Some(_) if src.is_dir => return Err(FsError::AlreadyExists(kt)),
            Some(_) => vfs::remove(&real(&pt)).map_err(|e| map(e, &kt))?,
            None => {}
        }
        match vfs::rename(&real(&pf), &real(&pt)) {
            Ok(()) => Ok(()),
            // Volume sem renomear: arquivos ainda se movem copiando.
            Err(_) if !src.is_dir => {
                let data = self.read(from)?;
                self.write(to, &data)?;
                self.remove(from)
            }
            Err(e) => Err(map(e, &kf)),
        }
    }
}
