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

use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;

use sha2::{Digest, Sha256};
use spin::Mutex;

use crate::drivers::virtio::{BLK, SECTOR};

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

struct Mounted {
    /// Índice do disco em `virtio::BLK`.
    disk: usize,
    entries: Vec<Entry>,
}

static SYSIMG: Mutex<Option<Mounted>> = Mutex::new(None);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    NotMounted,
    NotFound,
    Io,
    Corrupt(&'static str),
    HashMismatch,
}

/// Lê `len` bytes a partir de `offset` (bytes) do disco `disk`.
fn read_at(disk: usize, offset: u64, len: u64) -> Result<Vec<u8>, Error> {
    let first = offset / SECTOR as u64;
    let last = (offset + len.max(1) - 1) / SECTOR as u64;
    let sectors = (last - first + 1) as usize;
    let mut buf = vec![0u8; sectors * SECTOR];

    let mut blk = BLK.lock();
    let d = blk.get_mut(disk).ok_or(Error::Io)?;
    if last >= d.sectors {
        return Err(Error::Corrupt("leitura além do fim do disco"));
    }
    d.dev
        .read_blocks(first as usize, &mut buf)
        .map_err(|_| Error::Io)?;
    drop(blk);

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

/// Procura um disco com `sysimg`, verifica o índice e monta.
/// Retorna o número de arquivos.
pub fn mount() -> Result<usize, Error> {
    let disks = BLK.lock().len();
    for disk in 0..disks {
        let Ok(header) = read_at(disk, 0, SECTOR as u64) else {
            continue;
        };
        if &header[..8] != MAGIC {
            continue;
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
        let index = read_at(disk, index_off, index_len)?;
        if Sha256::digest(&index).as_slice() != &header[32..64] {
            return Err(Error::HashMismatch);
        }
        let entries = parse_index(&index, count)?;
        let n = entries.len();
        *SYSIMG.lock() = Some(Mounted { disk, entries });
        return Ok(n);
    }
    Err(Error::NotFound)
}

/// Lê um arquivo inteiro, verificando o SHA-256.
pub fn read(path: &str) -> Result<Vec<u8>, Error> {
    let (disk, entry) = {
        let guard = SYSIMG.lock();
        let m = guard.as_ref().ok_or(Error::NotMounted)?;
        let e = m
            .entries
            .iter()
            .find(|e| e.path == path)
            .ok_or(Error::NotFound)?;
        (m.disk, e.clone())
    };
    let data = read_at(disk, entry.offset, entry.len)?;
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
