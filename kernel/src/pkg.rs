//! Pacotes instalados pelo usuário (I4b, ADR-037): o `sora:app/pkg` no Core.
//!
//! O app `pkg` baixa e entrega bytes; aqui o [`sora_pkg::store::Repo`] confere assinatura, hashes e
//! política e grava em `/data/apps/<nome>/`. Chaves de editor confiáveis: a da sysimg
//! (`SYSIMG_KEYS`) e as de `/data/etc/pkg-keys` (uma por linha, 64 hex).

use alloc::string::{String, ToString};
use alloc::vec::Vec;

use sora_pkg::store::{PkgFs, Repo, parse_keys};
use spin::Mutex;

use crate::fs::{sysimg::SYSIMG_KEYS, vfs};

/// Arquivo de chaves extras de editores.
pub const KEYS_FILE: &str = "/data/etc/pkg-keys";
/// Maior pacote que o Core aceita de uma vez (o teto do formato é 32 MiB de componente).
pub const MAX_DATA: u64 = 16 * 1024 * 1024;

struct KFs;

fn err(e: vfs::Error) -> String {
    alloc::format!("{e:?}")
}

impl PkgFs for KFs {
    fn read(&self, path: &str) -> Result<Vec<u8>, String> {
        vfs::read(path).map_err(err)
    }
    fn write(&mut self, path: &str, data: &[u8]) -> Result<(), String> {
        vfs::write(path, data).map_err(err)
    }
    fn mkdir(&mut self, path: &str) -> Result<(), String> {
        if vfs::exists(path).unwrap_or(false) {
            return Ok(());
        }
        vfs::mkdir(path).map_err(err)
    }
    fn list_dirs(&self, dir: &str) -> Vec<String> {
        vfs::list(dir).map(|v| v.into_iter().filter(|e| e.is_dir).map(|e| e.name).collect()).unwrap_or_default()
    }
    fn remove_file(&mut self, path: &str) -> Result<(), String> {
        vfs::remove(path).map_err(err)
    }
    fn remove_dir(&mut self, path: &str) -> Result<(), String> {
        vfs::remove(path).map_err(err)
    }
}

static REPO: Mutex<Option<Repo<KFs>>> = Mutex::new(None);

fn keys() -> Vec<[u8; 32]> {
    let mut k: Vec<[u8; 32]> = SYSIMG_KEYS.to_vec();
    if let Ok(b) = vfs::read(KEYS_FILE) {
        k.extend(parse_keys(&String::from_utf8_lossy(&b)));
    }
    k
}

fn with_repo<R>(f: impl FnOnce(&mut Repo<KFs>) -> R) -> R {
    let mut g = REPO.lock();
    let r = g.get_or_insert_with(|| Repo::new(KFs, keys()));
    r.set_keys(keys());
    f(r)
}

pub fn index(data: &[u8]) -> Result<String, String> {
    with_repo(|r| r.index(data))
}

pub fn install(name: &str, data: &[u8]) -> Result<String, String> {
    with_repo(|r| r.install(name, data))
}

pub fn list() -> String {
    with_repo(|r| r.list())
}

pub fn remove(name: &str) -> Result<(), String> {
    with_repo(|r| r.remove(name))
}

/// Mensagem quando o app não tem a capability.
pub fn denied() -> String {
    "capability 'pkg' negada pelo kernel".to_string()
}
