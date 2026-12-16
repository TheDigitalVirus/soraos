//! VFS mínimo: tabela fixa de montagens e API de arquivo inteiro.
//!
//! | Ponto | Sistema | Escrita |
//! |---|---|---|
//! | `/sys`  | `sysimg` (verificada por hash) | não |
//! | `/data` | sora-fs (ou FAT32 `SORADATA` legado) | sim |
//!
//! O FAT32 legado só é montado se o rótulo for `SORADATA`; o sora-fs, pela assinatura do superbloco: o kernel nunca escreve em
//! discos que não foram preparados para o SORAOS (ver `docs/storage.md`).
//!
//! Sem disco de dados (um PC de verdade, C11a), `/data` é um FAT32 formatado
//! na memória, em sora-fs (`mount_ram_data`): funciona igual, mas some ao desligar.

use alloc::collections::BTreeSet;
use alloc::string::{String, ToString};
use alloc::vec::Vec;

use sora_fat32::{BlockDevice, Fat32, IoError};
use spin::Mutex;

use super::sysimg;
use crate::drivers::{block, virtio};

pub const DATA_LABEL: &str = "SORADATA";

/// Onde fica o volume FAT32 legado: um disco virtio.
pub enum DataDisk {
    Virtio { index: usize, sectors: u64 },
}

impl BlockDevice for DataDisk {
    fn read(&mut self, lba: u64, buf: &mut [u8]) -> Result<(), IoError> {
        match self {
            DataDisk::Virtio { index, .. } => {
                virtio::read_sectors(*index, lba, buf).map_err(|_| IoError)
            }
        }
    }
    fn write(&mut self, lba: u64, buf: &[u8]) -> Result<(), IoError> {
        match self {
            DataDisk::Virtio { index, .. } => {
                virtio::write_sectors(*index, lba, buf).map_err(|_| IoError)
            }
        }
    }
    fn sectors(&self) -> u64 {
        self.sectors_total()
    }
}

impl DataDisk {
    fn sectors_total(&self) -> u64 {
        match self {
            DataDisk::Virtio { sectors, .. } => *sectors,
        }
    }
}

/// Volume de dados: sora-fs (F1, com commit atômico e `flush`) ou o FAT32 legado.
pub enum DataFs {
    Fat(Fat32<DataDisk>),
    Vibe(sora_fs::Fs<VibeDisk>),
}

/// O disco de dados visto pelo sora-fs: um disco virtio ou a memória (blocos de 512 bytes; o
/// sora-fs só pede múltiplos de 4 KiB).
pub enum VibeDisk {
    Virtio { index: usize, sectors: u64 },
    /// Partição `SORA-DATA` de um disco instalado (I5f): setores `first..first + sectors` do disco
    /// `disk` da camada de blocos (virtio, SATA ou NVMe).
    Part { disk: usize, first: u64, sectors: u64 },
    Ram(Mutex<Vec<u8>>),
}

fn vibe_io<T>(r: Result<T, ()>) -> sora_fs::Result<T> {
    r.map_err(|()| sora_fs::Error::Io)
}

impl sora_fs::BlockDevice for VibeDisk {
    fn block_size(&self) -> usize {
        512
    }
    fn num_blocks(&self) -> u64 {
        match self {
            VibeDisk::Virtio { sectors, .. } | VibeDisk::Part { sectors, .. } => *sectors,
            VibeDisk::Ram(m) => (m.lock().len() / 512) as u64,
        }
    }
    fn read_only(&self) -> bool {
        false
    }
    fn read_blocks(&self, lba: u64, buf: &mut [u8]) -> sora_fs::Result<()> {
        match self {
            VibeDisk::Virtio { index, .. } => vibe_io(virtio::read_sectors(*index, lba, buf)),
            VibeDisk::Part { disk, first, sectors } => {
                if lba + (buf.len() / 512) as u64 > *sectors {
                    return Err(sora_fs::Error::Io);
                }
                vibe_io(block::read(*disk, first + lba, buf))
            }
            VibeDisk::Ram(m) => {
                let at = lba as usize * 512;
                buf.copy_from_slice(m.lock().get(at..at + buf.len()).ok_or(sora_fs::Error::Io)?);
                Ok(())
            }
        }
    }
    fn write_blocks(&self, lba: u64, buf: &[u8]) -> sora_fs::Result<()> {
        match self {
            VibeDisk::Virtio { index, .. } => vibe_io(virtio::write_sectors(*index, lba, buf)),
            VibeDisk::Part { disk, first, sectors } => {
                if lba + (buf.len() / 512) as u64 > *sectors {
                    return Err(sora_fs::Error::Io);
                }
                // O sora-fs chama `flush` quando precisa de durabilidade; `block::write` já
                // esvazia o cache do disco, então aqui é só escrita.
                vibe_io(block::write(*disk, first + lba, buf))
            }
            VibeDisk::Ram(m) => {
                let at = lba as usize * 512;
                m.lock()
                    .get_mut(at..at + buf.len())
                    .ok_or(sora_fs::Error::Io)?
                    .copy_from_slice(buf);
                Ok(())
            }
        }
    }
    fn flush(&self) -> sora_fs::Result<()> {
        match self {
            VibeDisk::Virtio { index, .. } => vibe_io(virtio::flush(*index)),
            VibeDisk::Part { .. } | VibeDisk::Ram(_) => Ok(()),
        }
    }
}

fn vibe_err(e: sora_fs::Error) -> Error {
    use sora_fat32::Error as F;
    use sora_fs::Error as V;
    match e {
        V::NotFound => Error::NotFound,
        V::Exists => Error::Fat(F::AlreadyExists),
        V::NotDir => Error::Fat(F::NotADirectory),
        V::IsDir => Error::Fat(F::IsADirectory),
        V::NotEmpty => Error::Fat(F::DirectoryNotEmpty),
        V::NoSpace | V::FileTooLarge => Error::Fat(F::NoSpace),
        V::NameTooLong | V::InvalidName | V::Invalid => Error::Fat(F::InvalidName),
        V::ReadOnly => Error::ReadOnly,
        V::Corrupt => Error::Fat(F::Corrupt("sora-fs")),
        _ => Error::Fat(F::Io),
    }
}

/// Relógio de parede (ns desde 1970) para as datas de modificação do sora-fs.
fn wall_clock() -> sora_fs::Clock {
    alloc::boxed::Box::new(|| {
        let (s, n) = crate::time::wall();
        s * 1_000_000_000 + n as u64
    })
}

impl DataFs {
    fn rename(&mut self, from: &str, to: &str) -> Result<(), Error> {
        match self {
            DataFs::Fat(_) => Err(Error::ReadOnly),
            DataFs::Vibe(f) => {
                f.rename_path(from, to).map_err(vibe_err)?;
                f.sync().map_err(vibe_err)
            }
        }
    }
    /// (total, livre) em bytes.
    fn usage(&mut self) -> (u64, u64) {
        match self {
            DataFs::Fat(_) => (0, 0),
            DataFs::Vibe(f) => {
                let s = f.statfs();
                (s.total_blocks * s.block_size as u64, s.avail_blocks * s.block_size as u64)
            }
        }
    }
    fn read_file(&mut self, p: &str) -> Result<Vec<u8>, Error> {
        match self {
            DataFs::Fat(f) => Ok(f.read_file(p)?),
            DataFs::Vibe(f) => f.read_file(p).map_err(vibe_err),
        }
    }
    /// Grava e **só retorna depois do commit durável** (superbloco + `flush`).
    fn write_file(&mut self, p: &str, d: &[u8]) -> Result<(), Error> {
        match self {
            DataFs::Fat(f) => Ok(f.write_file(p, d)?),
            DataFs::Vibe(f) => {
                f.write_file(p, d).map_err(vibe_err)?;
                f.sync().map_err(vibe_err)
            }
        }
    }
    fn mkdir(&mut self, p: &str) -> Result<(), Error> {
        match self {
            DataFs::Fat(f) => Ok(f.mkdir(p)?),
            DataFs::Vibe(f) => {
                let (dir, name) = f.resolve_parent(p).map_err(vibe_err)?;
                f.mkdir(dir, name).map_err(vibe_err)?;
                f.sync().map_err(vibe_err)
            }
        }
    }
    fn remove(&mut self, p: &str) -> Result<(), Error> {
        match self {
            DataFs::Fat(f) => Ok(f.remove(p)?),
            DataFs::Vibe(f) => {
                f.remove(p).map_err(vibe_err)?;
                f.sync().map_err(vibe_err)
            }
        }
    }
    fn exists(&mut self, p: &str) -> Result<bool, Error> {
        match self {
            DataFs::Fat(f) => Ok(f.exists(p)?),
            DataFs::Vibe(f) => match f.resolve(p) {
                Ok(_) => Ok(true),
                Err(sora_fs::Error::NotFound) => Ok(false),
                Err(e) => Err(vibe_err(e)),
            },
        }
    }
    fn list(&mut self, p: &str) -> Result<Vec<DirEntry>, Error> {
        match self {
            DataFs::Fat(f) => Ok(f
                .list(p)?
                .into_iter()
                .map(|e| DirEntry {
                    name: e.name,
                    is_dir: e.is_dir,
                    size: e.size as u64,
                    mtime: 0,
                })
                .collect()),
            DataFs::Vibe(f) => {
                let dir = f.resolve(p).map_err(vibe_err)?;
                let mut out = Vec::new();
                for e in f.read_dir(dir).map_err(vibe_err)? {
                    let st = f.stat(e.ino).map_err(vibe_err)?;
                    out.push(DirEntry {
                        name: e.name().into(),
                        is_dir: e.kind == sora_fs::Kind::Dir,
                        size: st.size,
                        mtime: st.mtime / 1_000_000_000,
                    });
                }
                Ok(out)
            }
        }
    }
}

static DATA: Mutex<Option<DataFs>> = Mutex::new(None);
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
    /// Segundos desde 1970 (0 = desconhecido).
    pub mtime: u64,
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
        // sora-fs primeiro (F1); senão o FAT32 `SORADATA` legado.
        let vdisk = VibeDisk::Virtio { index, sectors };
        if matches!(sora_fs::probe(&vdisk), Ok(sora_fs::Probe::VibeFs)) {
            let opts = sora_fs::MountOptions {
                cache_bytes: 1 << 20,
                clock: Some(wall_clock()),
                ..sora_fs::MountOptions::default()
            };
            if let Ok(fs) = sora_fs::Fs::mount(vdisk, opts) {
                *DATA.lock() = Some(DataFs::Vibe(fs));
                return Ok(());
            }
            continue;
        }
        if let Ok(fs) = Fat32::mount(DataDisk::Virtio { index, sectors })
            && fs.label() == DATA_LABEL
        {
            *DATA.lock() = Some(DataFs::Fat(fs));
            return Ok(());
        }
    }
    // Disco instalado (I5f): a partição `SORA-DATA` do disco de onde o sistema subiu.
    if let Some(disk) = installed_data_partition() {
        let opts = sora_fs::MountOptions {
            cache_bytes: 1 << 20,
            clock: Some(wall_clock()),
            ..sora_fs::MountOptions::default()
        };
        if matches!(sora_fs::probe(&disk), Ok(sora_fs::Probe::VibeFs))
            && let Ok(fs) = sora_fs::Fs::mount(disk, opts)
        {
            *DATA.lock() = Some(DataFs::Vibe(fs));
            return Ok(());
        }
    }
    Err(Error::NotMounted)
}

/// A partição `SORA-DATA` do disco instalado de onde o sistema subiu (A/B na GPT), se houver.
fn installed_data_partition() -> Option<VibeDisk> {
    let Some(sysimg::Boot::Slot { disk, control, .. }) = sysimg::boot_state() else {
        return None;
    };
    // `control == 0` é o disco A/B dos gates (sem GPT).
    if control == 0 {
        return None;
    }
    let p = crate::storage::partition(disk, sora_parts::layout::Role::Data)?;
    Some(VibeDisk::Part { disk, first: p.first_lba, sectors: p.sectors() })
}

/// Formata um sora-fs na memória e o monta em `/data` (sem disco de
/// dados). O conteúdo some ao desligar.
pub fn mount_ram_data() -> Result<(), Error> {
    let disk = VibeDisk::Ram(Mutex::new(alloc::vec![0u8; RAM_DATA_BYTES]));
    let opts = sora_fs::FormatOptions {
        blocks: None,
        uuid: 0x5241_4D30,
        time: 0,
    };
    sora_fs::format(&disk, &opts).map_err(vibe_err)?;
    let mount = sora_fs::MountOptions {
        cache_bytes: 1 << 20,
        clock: Some(wall_clock()),
        ..sora_fs::MountOptions::default()
    };
    *DATA.lock() = Some(DataFs::Vibe(
        sora_fs::Fs::mount(disk, mount).map_err(vibe_err)?,
    ));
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
fn with_data<T>(f: impl FnOnce(&mut DataFs) -> Result<T, Error>) -> Result<T, Error> {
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
        Target::Data(p) => with_data(|fs| fs.read_file(p)),
    }
}

pub fn write(path: &str, data: &[u8]) -> Result<(), Error> {
    match resolve(path)? {
        Target::Sys(_) => Err(Error::ReadOnly),
        Target::Data(p) => with_data(|fs| fs.write_file(p, data)),
    }
}

pub fn mkdir(path: &str) -> Result<(), Error> {
    match resolve(path)? {
        Target::Sys(_) => Err(Error::ReadOnly),
        Target::Data(p) => with_data(|fs| fs.mkdir(p)),
    }
}

pub fn remove(path: &str) -> Result<(), Error> {
    match resolve(path)? {
        Target::Sys(_) => Err(Error::ReadOnly),
        Target::Data(p) => with_data(|fs| fs.remove(p)),
    }
}

pub fn exists(path: &str) -> Result<bool, Error> {
    match resolve(path)? {
        Target::Sys(p) => Ok(sysimg::list().iter().any(|e| e.path == p)),
        Target::Data(p) => with_data(|fs| fs.exists(p)),
    }
}

/// Renomeia dentro de `/data` (a camada de cima só deixa `/data/home`).
pub fn rename(from: &str, to: &str) -> Result<(), Error> {
    match (resolve(from)?, resolve(to)?) {
        (Target::Data(a), Target::Data(b)) => with_data(|fs| fs.rename(a, b)),
        _ => Err(Error::ReadOnly),
    }
}

/// (total, livre) do volume de dados; `None` se o caminho não é de `/data`.
pub fn data_usage() -> Option<(u64, u64)> {
    with_data(|fs| Ok(fs.usage())).ok()
}

pub fn list(path: &str) -> Result<Vec<DirEntry>, Error> {
    match resolve(path)? {
        Target::Sys(p) => Ok(list_sysimg(p)),
        Target::Data(p) => with_data(|fs| fs.list(p)),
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
                mtime: 0,
            }),
        }
    }
    out.extend(dirs.into_iter().map(|name| DirEntry {
        name,
        is_dir: true,
        size: 0,
        mtime: 0,
    }));
    out
}
