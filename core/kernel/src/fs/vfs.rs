//! VFS mínimo: tabela fixa de montagens e API de arquivo inteiro.
//!
//! | Ponto | Sistema | Escrita |
//! |---|---|---|
//! | `/sys`  | `sysimg` (verificada por hash) | não |
//! | `/data` | FAT32 com rótulo `SORADATA` | sim |
//!
//! O FAT32 só é montado se o rótulo for `SORADATA`: o kernel nunca escreve em
//! discos que não foram preparados para o SORAOS (ver `docs/storage.md`).
//!
//! Sem disco de dados (um PC de verdade, C11a), `/data` é um FAT32 formatado
//! na memória (`mount_ram_data`): funciona igual, mas some ao desligar.

use alloc::collections::BTreeSet;
use alloc::string::{String, ToString};
use alloc::vec::Vec;

use sora_fat32::{BlockDevice, Fat32, IoError};
use spin::Mutex;

use super::sysimg;
use crate::drivers::virtio;

pub const DATA_LABEL: &str = "SORADATA";

/// Onde fica o volume de dados: um disco virtio ou a memória.
pub enum DataDisk {
    Virtio { index: usize, sectors: u64 },
    Ram(Vec<u8>),
}

impl BlockDevice for DataDisk {
    fn read(&mut self, lba: u64, buf: &mut [u8]) -> Result<(), IoError> {
        match self {
            DataDisk::Virtio { index, .. } => {
                virtio::read_sectors(*index, lba, buf).map_err(|_| IoError)
            }
            DataDisk::Ram(m) => {
                let at = lba as usize * 512;
                buf.copy_from_slice(m.get(at..at + buf.len()).ok_or(IoError)?);
                Ok(())
            }
        }
    }
    fn write(&mut self, lba: u64, buf: &[u8]) -> Result<(), IoError> {
        match self {
            DataDisk::Virtio { index, .. } => {
                virtio::write_sectors(*index, lba, buf).map_err(|_| IoError)
            }
            DataDisk::Ram(m) => {
                let at = lba as usize * 512;
                m.get_mut(at..at + buf.len())
                    .ok_or(IoError)?
                    .copy_from_slice(buf);
                Ok(())
            }
        }
    }
    fn sectors(&self) -> u64 {
        match self {
            DataDisk::Virtio { sectors, .. } => *sectors,
            DataDisk::Ram(m) => (m.len() / 512) as u64,
        }
    }
}

static DATA: Mutex<Option<Fat32<DataDisk>>> = Mutex::new(None);
static RAM_DATA: core::sync::atomic::AtomicBool = core::sync::atomic::AtomicBool::new(false);

/// Tamanho do `/data` na memória (o FAT32 pede ~33 MiB no mínimo).
pub const RAM_DATA_BYTES: usize = 40 * 1024 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    /// Caminho fora de qualquer montagem.
    NoMount,
    NotMounted,
    ReadOnly,
    NotFound,
    Sysimg(sysimg::Error),
    Fat(sora_fat32::Error),
}

impl From<sora_fat32::Error> for Error {
    fn from(e: sora_fat32::Error) -> Self {
        match e {
            sora_fat32::Error::NotFound => Error::NotFound,
            e => Error::Fat(e),
        }
    }
}

impl From<sysimg::Error> for Error {
    fn from(e: sysimg::Error) -> Self {
        match e {
            sysimg::Error::NotFound => Error::NotFound,
            e => Error::Sysimg(e),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DirEntry {
    pub name: String,
    pub is_dir: bool,
    pub size: u64,
}

enum Target<'a> {
    Sys(&'a str),
    Data(&'a str),
}

fn resolve(path: &str) -> Result<Target<'_>, Error> {
    fn under<'a>(path: &'a str, mount: &str) -> Option<&'a str> {
        let rest = path.strip_prefix(mount)?;
        match rest {
            "" => Some("/"),
            r if r.starts_with('/') => Some(r),
            _ => None,
        }
    }
    if let Some(p) = under(path, "/sys") {
        Ok(Target::Sys(p))
    } else if let Some(p) = under(path, "/data") {
        Ok(Target::Data(p))
    } else {
        Err(Error::NoMount)
    }
}

/// Procura o disco de dados (FAT32 `SORADATA`) e monta em `/data`.
pub fn mount_data() -> Result<(), Error> {
    let disks = virtio::disk_count();
    for index in 0..disks {
        let Some(sectors) = virtio::disk_sectors(index) else {
            continue;
        };
        if let Ok(fs) = Fat32::mount(DataDisk::Virtio { index, sectors })
            && fs.label() == DATA_LABEL
        {
            *DATA.lock() = Some(fs);
            return Ok(());
        }
    }
    Err(Error::NotMounted)
}

/// Formata um FAT32 `SORADATA` na memória e o monta em `/data` (sem disco de
/// dados). O conteúdo some ao desligar.
pub fn mount_ram_data() -> Result<(), Error> {
    let mut disk = DataDisk::Ram(alloc::vec![0u8; RAM_DATA_BYTES]);
    sora_fat32::format(&mut disk, DATA_LABEL, 0x5241_4D30)?;
    *DATA.lock() = Some(Fat32::mount(disk)?);
    RAM_DATA.store(true, core::sync::atomic::Ordering::Relaxed);
    Ok(())
}

/// `/data` está na memória (não persiste)?
pub fn data_in_ram() -> bool {
    RAM_DATA.load(core::sync::atomic::Ordering::Relaxed)
}

/// Executa `f` com o volume de dados. Se outra tarefa estiver com ele (por
/// exemplo, outro processo no meio de uma syscall de arquivo, que dorme
/// esperando o disco), **cede a vez** em vez de girar: com interrupções
/// desligadas, girar travaria a CPU inteira.
fn with_data<T>(f: impl FnOnce(&mut Fat32<DataDisk>) -> Result<T, Error>) -> Result<T, Error> {
    let mut guard = loop {
        match DATA.try_lock() {
            Some(g) => break g,
            None => crate::sched::yield_now(),
        }
    };
    f(guard.as_mut().ok_or(Error::NotMounted)?)
}

pub fn read(path: &str) -> Result<Vec<u8>, Error> {
    match resolve(path)? {
        Target::Sys(p) => Ok(sysimg::read(p)?),
        Target::Data(p) => with_data(|fs| Ok(fs.read_file(p)?)),
    }
}

pub fn write(path: &str, data: &[u8]) -> Result<(), Error> {
    match resolve(path)? {
        Target::Sys(_) => Err(Error::ReadOnly),
        Target::Data(p) => with_data(|fs| Ok(fs.write_file(p, data)?)),
    }
}

pub fn mkdir(path: &str) -> Result<(), Error> {
    match resolve(path)? {
        Target::Sys(_) => Err(Error::ReadOnly),
        Target::Data(p) => with_data(|fs| Ok(fs.mkdir(p)?)),
    }
}

pub fn remove(path: &str) -> Result<(), Error> {
    match resolve(path)? {
        Target::Sys(_) => Err(Error::ReadOnly),
        Target::Data(p) => with_data(|fs| Ok(fs.remove(p)?)),
    }
}

pub fn exists(path: &str) -> Result<bool, Error> {
    match resolve(path)? {
        Target::Sys(p) => Ok(sysimg::list().iter().any(|e| e.path == p)),
        Target::Data(p) => with_data(|fs| Ok(fs.exists(p)?)),
    }
}

pub fn list(path: &str) -> Result<Vec<DirEntry>, Error> {
    match resolve(path)? {
        Target::Sys(p) => Ok(list_sysimg(p)),
        Target::Data(p) => with_data(|fs| {
            Ok(fs
                .list(p)?
                .into_iter()
                .map(|e| DirEntry {
                    name: e.name,
                    is_dir: e.is_dir,
                    size: e.size as u64,
                })
                .collect())
        }),
    }
}

/// A `sysimg` guarda só caminhos de arquivos; diretórios são implícitos.
fn list_sysimg(dir: &str) -> Vec<DirEntry> {
    let prefix = if dir.ends_with('/') {
        dir.to_string()
    } else {
        alloc::format!("{dir}/")
    };
    let mut dirs = BTreeSet::new();
    let mut out = Vec::new();
    for e in sysimg::list() {
        let Some(rest) = e.path.strip_prefix(&prefix) else {
            continue;
        };
        match rest.split_once('/') {
            Some((d, _)) => {
                dirs.insert(d.to_string());
            }
            None => out.push(DirEntry {
                name: rest.to_string(),
                is_dir: false,
                size: e.len,
            }),
        }
    }
    out.extend(dirs.into_iter().map(|name| DirEntry {
        name,
        is_dir: true,
        size: 0,
    }));
    out
}
