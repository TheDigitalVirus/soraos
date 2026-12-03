//! Entradas de diretório (32 bytes, formato 8.3).

use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;

use crate::{ATTR_DIR, BlockDevice, Error, Fat32, Result, name, u16_at, u32_at};

const ENTRY: usize = 32;
const ATTR_LFN: u8 = 0x0F;
const ATTR_VOLUME: u8 = 0x08;
const DELETED: u8 = 0xE5;

/// Entrada como a API pública expõe.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DirEntry {
    /// Nome para exibição (minúsculas, `nome.ext`).
    pub name: String,
    pub is_dir: bool,
    pub size: u32,
}

/// Entrada bruta + onde ela está gravada.
#[derive(Debug, Clone)]
pub(crate) struct RawEntry {
    pub name: [u8; 11],
    pub attr: u8,
    cluster_hi: u16,
    cluster_lo: u16,
    pub size: u32,
    /// (cluster do diretório, índice da entrada dentro do cluster)
    loc: Option<(u32, usize)>,
}

impl RawEntry {
    pub fn new(name: [u8; 11], attr: u8, first: u32, size: u32) -> Self {
        Self {
            name,
            attr,
            cluster_hi: (first >> 16) as u16,
            cluster_lo: first as u16,
            size,
            loc: None,
        }
    }

    fn decode(b: &[u8], loc: (u32, usize)) -> Self {
        let mut name = [0u8; 11];
        name.copy_from_slice(&b[..11]);
        Self {
            name,
            attr: b[11],
            cluster_hi: u16_at(b, 20),
            cluster_lo: u16_at(b, 26),
            size: u32_at(b, 28),
            loc: Some(loc),
        }
    }

    pub fn encode(&self) -> [u8; ENTRY] {
        let mut b = [0u8; ENTRY];
        b[..11].copy_from_slice(&self.name);
        b[11] = self.attr;
        b[20..22].copy_from_slice(&self.cluster_hi.to_le_bytes());
        b[26..28].copy_from_slice(&self.cluster_lo.to_le_bytes());
        b[28..32].copy_from_slice(&self.size.to_le_bytes());
        b
    }

    pub fn is_dir(&self) -> bool {
        self.attr & ATTR_DIR != 0
    }

    pub fn is_dot(&self) -> bool {
        self.name[0] == b'.'
    }

    pub fn first_cluster(&self) -> u32 {
        (self.cluster_hi as u32) << 16 | self.cluster_lo as u32
    }

    /// Cluster inicial, tratando 0 (convenção para "raiz") como `root`.
    pub fn first_cluster_or(&self, root: u32) -> u32 {
        match self.first_cluster() {
            0 => root,
            c => c,
        }
    }

    pub fn set_first_cluster(&mut self, c: u32) {
        self.cluster_hi = (c >> 16) as u16;
        self.cluster_lo = c as u16;
    }

    pub fn public(&self) -> DirEntry {
        DirEntry {
            name: name::from_83(&self.name),
            is_dir: self.is_dir(),
            size: self.size,
        }
    }
}

impl<D: BlockDevice> Fat32<D> {
    /// Entradas válidas de um diretório (inclui `.`/`..`, exclui LFN e rótulo).
    pub(crate) fn entries(&mut self, dir: u32) -> Result<Vec<RawEntry>> {
        let mut out = Vec::new();
        let mut buf = vec![0u8; self.cluster_size()];
        for c in self.chain(dir)? {
            self.read_cluster(c, &mut buf)?;
            for (i, raw) in buf.chunks(ENTRY).enumerate() {
                match raw[0] {
                    0x00 => return Ok(out),
                    DELETED => continue,
                    _ => {}
                }
                if raw[11] == ATTR_LFN || raw[11] & ATTR_VOLUME != 0 {
                    continue;
                }
                out.push(RawEntry::decode(raw, (c, i)));
            }
        }
        Ok(out)
    }

    pub(crate) fn find_in(&mut self, dir: u32, name: &[u8; 11]) -> Result<Option<RawEntry>> {
        Ok(self.entries(dir)?.into_iter().find(|e| &e.name == name))
    }

    fn write_slot(&mut self, (c, i): (u32, usize), bytes: &[u8; ENTRY]) -> Result<()> {
        let mut buf = vec![0u8; self.cluster_size()];
        self.read_cluster(c, &mut buf)?;
        buf[i * ENTRY..(i + 1) * ENTRY].copy_from_slice(bytes);
        self.write_cluster(c, &buf)
    }

    /// Regrava uma entrada existente no mesmo lugar.
    pub(crate) fn store_entry(&mut self, e: &RawEntry) -> Result<()> {
        let loc = e.loc.ok_or(Error::Corrupt("entrada sem posição"))?;
        self.write_slot(loc, &e.encode())
    }

    pub(crate) fn delete_entry(&mut self, e: &RawEntry) -> Result<()> {
        let loc = e.loc.ok_or(Error::Corrupt("entrada sem posição"))?;
        let mut bytes = e.encode();
        bytes[0] = DELETED;
        self.write_slot(loc, &bytes)
    }

    /// Insere uma entrada nova no primeiro slot livre; estende o diretório
    /// com um cluster novo se estiver cheio.
    pub(crate) fn insert_entry(&mut self, dir: u32, e: RawEntry) -> Result<()> {
        let mut buf = vec![0u8; self.cluster_size()];
        let chain = self.chain(dir)?;
        for &c in &chain {
            self.read_cluster(c, &mut buf)?;
            if let Some(i) = buf
                .chunks(ENTRY)
                .position(|raw| raw[0] == 0x00 || raw[0] == DELETED)
            {
                return self.write_slot((c, i), &e.encode());
            }
        }
        let last = *chain
            .last()
            .ok_or(Error::Corrupt("diretório sem clusters"))?;
        let c = self.alloc_cluster()?;
        self.zero_cluster(c)?;
        self.fat_set(last, c)?;
        self.write_slot((c, 0), &e.encode())
    }
}
