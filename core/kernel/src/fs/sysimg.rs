//! `sysimg`: imagem de sistema **somente leitura**, verificada por hash.
//!
//! Formato v1 (little-endian; gerado por `cargo xtask sysimg`, spec em
//! `docs/storage.md`):
//!
//! ```text
//! setor 0  (cabeçalho, 512 B)
//!   0  magic      "SORAIMG1"
//!   8  version    u32 = 1
//!   12 count      u32
//!   16 index_off  u64   (bytes)
//!   24 index_len  u64
//!   32 index_hash [u8; 32]  SHA-256 do índice
//! índice: count × { path_len u16, path utf-8, offset u64, len u64, sha256 [u8;32] }
//! dados:  cada arquivo alinhado a 512 B
//! ```
//! O índice é verificado na montagem; cada arquivo, a cada leitura.
//!
//! Origem (C11a): um disco virtio com a imagem (QEMU) ou o **ramdisk** que o
//! bootloader carrega junto com o kernel (a mesma imagem, dentro do pendrive
//! de boot — é assim que o `/sys` existe num PC de verdade).

use crate::sync::IrqMutex;
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;

use sha2::{Digest, Sha256};

use crate::drivers::virtio::{self, SECTOR};

pub const MAGIC: &[u8; 8] = b"SORAIMG1";
const VERSION: u32 = 1;
const MAX_INDEX: u64 = 1024 * 1024;

#[derive(Debug, Clone)]
pub struct Entry {
    pub path: String,
    offset: u64,
    pub len: u64,
    hash: [u8; 32],
}

/// De onde vêm os bytes da imagem.
#[derive(Clone, Copy)]
pub enum Source {
    /// Índice do disco em `virtio::BLK`.
    Disk(usize),
    /// Ramdisk do bootloader.
    Ram(&'static [u8]),
}

struct Mounted {
    src: Source,
    entries: Vec<Entry>,
}

static RAMDISK: IrqMutex<Option<&'static [u8]>> = IrqMutex::new(None);

/// Registra o ramdisk do bootloader (endereço virtual já mapeado).
///
/// # Safety
/// `addr..addr + len` tem de ser memória mapeada que nunca é liberada nem
/// escrita (o bootloader a reserva como `Bootloader` no mapa de memória).
pub unsafe fn set_ramdisk(addr: u64, len: u64) {
    if len == 0 {
        return;
    }
    // SAFETY: contrato desta função.
    let bytes = unsafe { core::slice::from_raw_parts(addr as *const u8, len as usize) };
    *RAMDISK.lock() = Some(bytes);
}

/// O ramdisk, se o bootloader carregou um.
pub fn ramdisk() -> Option<&'static [u8]> {
    *RAMDISK.lock()
}

static SYSIMG: IrqMutex<Option<Mounted>> = IrqMutex::new(None);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    NotMounted,
    NotFound,
    Io,
    Corrupt(&'static str),
    HashMismatch,
}

/// Lê `len` bytes a partir de `offset` (bytes) da origem.
fn read_at(src: Source, offset: u64, len: u64) -> Result<Vec<u8>, Error> {
    match src {
        Source::Disk(disk) => read_disk(disk, offset, len),
        Source::Ram(bytes) => {
            let end = offset
                .checked_add(len)
                .ok_or(Error::Corrupt("deslocamento inválido"))?;
            bytes
                .get(offset as usize..end as usize)
                .map(<[u8]>::to_vec)
                .ok_or(Error::Corrupt("leitura além do fim do ramdisk"))
        }
    }
}

fn read_disk(disk: usize, offset: u64, len: u64) -> Result<Vec<u8>, Error> {
    let first = offset / SECTOR as u64;
    let last = (offset + len.max(1) - 1) / SECTOR as u64;
    let sectors = (last - first + 1) as usize;
    let mut buf = vec![0u8; sectors * SECTOR];

    if last >= virtio::disk_sectors(disk).ok_or(Error::Io)? {
        return Err(Error::Corrupt("leitura além do fim do disco"));
    }
    virtio::read_sectors(disk, first, &mut buf).map_err(|_| Error::Io)?;

    let start = (offset - first * SECTOR as u64) as usize;
    Ok(buf[start..start + len as usize].to_vec())
}

fn u16_at(b: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_le_bytes(b.get(at..at + 2)?.try_into().ok()?))
}
fn u32_at(b: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(b.get(at..at + 4)?.try_into().ok()?))
}
fn u64_at(b: &[u8], at: usize) -> Option<u64> {
    Some(u64::from_le_bytes(b.get(at..at + 8)?.try_into().ok()?))
}

fn parse_index(raw: &[u8], count: u32) -> Result<Vec<Entry>, Error> {
    let bad = Error::Corrupt("índice malformado");
    let mut entries = Vec::with_capacity(count as usize);
    let mut at = 0;
    for _ in 0..count {
        let plen = u16_at(raw, at).ok_or(bad)? as usize;
        at += 2;
        let path = core::str::from_utf8(raw.get(at..at + plen).ok_or(bad)?)
            .map_err(|_| bad)?
            .into();
        at += plen;
        let offset = u64_at(raw, at).ok_or(bad)?;
        let len = u64_at(raw, at + 8).ok_or(bad)?;
        let hash = raw
            .get(at + 16..at + 48)
            .ok_or(bad)?
            .try_into()
            .map_err(|_| bad)?;
        at += 48;
        entries.push(Entry {
            path,
            offset,
            len,
            hash,
        });
    }
    Ok(entries)
}

/// Abre e verifica (cabeçalho + hash do índice) a imagem de `src`.
/// `Err(NotFound)` se não houver imagem ali.
fn open(src: Source) -> Result<Mounted, Error> {
    let header = read_at(src, 0, SECTOR as u64).map_err(|_| Error::NotFound)?;
    if &header[..8] != MAGIC {
        return Err(Error::NotFound);
    }
    let bad = Error::Corrupt("cabeçalho malformado");
    if u32_at(&header, 8).ok_or(bad)? != VERSION {
        return Err(Error::Corrupt("versão de sysimg não suportada"));
    }
    let count = u32_at(&header, 12).ok_or(bad)?;
    let index_off = u64_at(&header, 16).ok_or(bad)?;
    let index_len = u64_at(&header, 24).ok_or(bad)?;
    if index_len > MAX_INDEX {
        return Err(Error::Corrupt("índice grande demais"));
    }
    let index = read_at(src, index_off, index_len)?;
    if Sha256::digest(&index).as_slice() != &header[32..64] {
        return Err(Error::HashMismatch);
    }
    Ok(Mounted {
        src,
        entries: parse_index(&index, count)?,
    })
}

impl Mounted {
    fn read(&self, path: &str) -> Result<Vec<u8>, Error> {
        let e = self
            .entries
            .iter()
            .find(|e| e.path == path)
            .ok_or(Error::NotFound)?;
        let data = read_at(self.src, e.offset, e.len)?;
        if Sha256::digest(&data).as_slice() != e.hash {
            return Err(Error::HashMismatch);
        }
        Ok(data)
    }
}

/// Procura a `sysimg` (discos virtio primeiro, depois o ramdisk), verifica o
/// índice e monta. Retorna o número de arquivos e se veio do ramdisk.
pub fn mount() -> Result<(usize, bool), Error> {
    let disks = (0..virtio::disk_count()).map(Source::Disk);
    for src in disks.chain(ramdisk().map(Source::Ram)) {
        match open(src) {
            Ok(m) => {
                let n = m.entries.len();
                let ram = matches!(src, Source::Ram(_));
                *SYSIMG.lock() = Some(m);
                return Ok((n, ram));
            }
            Err(Error::NotFound) => continue,
            Err(e) => return Err(e),
        }
    }
    Err(Error::NotFound)
}

/// Confere o ramdisk contra a imagem montada (gate `FS sysimg ramdisk`):
/// mesma lista de arquivos e cada arquivo lido com hash correto e idêntico.
/// Retorna quantos arquivos foram comparados.
pub fn verify_ramdisk() -> Result<usize, Error> {
    let ram = open(Source::Ram(ramdisk().ok_or(Error::NotFound)?))?;
    let paths: Vec<String> = list().into_iter().map(|e| e.path).collect();
    let ram_paths: Vec<String> = ram.entries.iter().map(|e| e.path.clone()).collect();
    if paths != ram_paths {
        return Err(Error::Corrupt("ramdisk com outra lista de arquivos"));
    }
    for p in &paths {
        if ram.read(p)? != read(p)? {
            return Err(Error::Corrupt("arquivo diferente no ramdisk"));
        }
    }
    Ok(paths.len())
}

/// Lê um arquivo inteiro, verificando o SHA-256.
pub fn read(path: &str) -> Result<Vec<u8>, Error> {
    let (src, entry) = {
        let guard = SYSIMG.lock();
        let m = guard.as_ref().ok_or(Error::NotMounted)?;
        let e = m
            .entries
            .iter()
            .find(|e| e.path == path)
            .ok_or(Error::NotFound)?;
        (m.src, e.clone())
    };
    let data = read_at(src, entry.offset, entry.len)?;
    if Sha256::digest(&data).as_slice() != entry.hash {
        return Err(Error::HashMismatch);
    }
    Ok(data)
}

/// Lista os caminhos da imagem.
pub fn list() -> Vec<Entry> {
    SYSIMG
        .lock()
        .as_ref()
        .map(|m| m.entries.clone())
        .unwrap_or_default()
}
