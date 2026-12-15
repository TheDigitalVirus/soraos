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
    /// Nome 8.3 para exibição (minúsculas, `nome.ext`).
    pub name: String,
    /// Nome longo (VFAT/LFN), se o diretório tiver um válido para esta entrada.
    pub long_name: Option<String>,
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
    /// Nome longo lido das entradas LFN anteriores (só leitura).
    pub long: Option<String>,
}

/// Soma de verificação do nome 8.3 usada pelas entradas LFN.
pub(crate) fn lfn_checksum(name: &[u8; 11]) -> u8 {
    name.iter()
        .fold(0u8, |s, &b| (s >> 1 | (s & 1) << 7).wrapping_add(b))
}

/// Posições dos 13 caracteres UCS-2 numa entrada LFN.
const LFN_OFFSETS: [usize; 13] = [1, 3, 5, 7, 9, 14, 16, 18, 20, 22, 24, 28, 30];

/// Entradas LFN (na ordem do disco: a última parte primeiro) para `long`.
pub(crate) fn lfn_entries(long: &str, short: &[u8; 11]) -> Vec<[u8; ENTRY]> {
    let units: Vec<u16> = long.encode_utf16().collect();
    let parts = units.len().div_ceil(13).max(1);
    let chk = lfn_checksum(short);
    let mut out = Vec::with_capacity(parts);
    for seq in (1..=parts).rev() {
        let mut e = [0u8; ENTRY];
        e[0] = seq as u8 | if seq == parts { 0x40 } else { 0 };
        e[11] = ATTR_LFN;
        e[13] = chk;
        for (k, off) in LFN_OFFSETS.iter().enumerate() {
            let idx = (seq - 1) * 13 + k;
            let u = match idx.cmp(&units.len()) {
                core::cmp::Ordering::Less => units[idx],
                core::cmp::Ordering::Equal => 0x0000,
                core::cmp::Ordering::Greater => 0xFFFF,
            };
            e[*off..*off + 2].copy_from_slice(&u.to_le_bytes());
        }
        out.push(e);
    }
    out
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
            long: None,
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
            long: None,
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
            long_name: self.long.clone(),
            is_dir: self.is_dir(),
            size: self.size,
        }
    }
}

impl<D: BlockDevice> Fat32<D> {
    /// Entradas válidas de um diretório (inclui `.`/`..`, exclui rótulo). Nomes
    /// longos (LFN) válidos ficam em `RawEntry::long`.
    pub(crate) fn entries(&mut self, dir: u32) -> Result<Vec<RawEntry>> {
        let mut out = Vec::new();
        let mut buf = vec![0u8; self.cluster_size()];
        // Partes LFN pendentes: (sequência, 13 unidades UCS-2), e a soma.
        let mut lfn: Vec<(u8, [u16; 13])> = Vec::new();
        let mut lfn_chk = 0u8;
        for c in self.chain(dir)? {
            self.read_cluster(c, &mut buf)?;
            for (i, raw) in buf.chunks(ENTRY).enumerate() {
                match raw[0] {
                    0x00 => return Ok(out),
                    DELETED => {
                        lfn.clear();
                        continue;
                    }
                    _ => {}
                }
                if raw[11] == ATTR_LFN {
                    if raw[0] & 0x40 != 0 {
                        lfn.clear();
                        lfn_chk = raw[13];
                    }
                    if raw[13] == lfn_chk {
                        let mut units = [0u16; 13];
                        for (k, off) in LFN_OFFSETS.iter().enumerate() {
                            units[k] = u16_at(raw, *off);
                        }
                        lfn.push((raw[0] & 0x1F, units));
                    } else {
                        lfn.clear();
                    }
                    continue;
                }
                if raw[11] & ATTR_VOLUME != 0 {
                    lfn.clear();
                    continue;
                }
                let mut e = RawEntry::decode(raw, (c, i));
                if !lfn.is_empty() && lfn_chk == lfn_checksum(&e.name) {
                    lfn.sort_by_key(|(seq, _)| *seq);
                    let contiguous = lfn
                        .iter()
                        .enumerate()
                        .all(|(k, (seq, _))| *seq as usize == k + 1);
                    if contiguous {
                        let units: Vec<u16> = lfn
                            .iter()
                            .flat_map(|(_, u)| u.iter().copied())
                            .take_while(|&u| u != 0x0000 && u != 0xFFFF)
                            .collect();
                        e.long = Some(String::from_utf16_lossy(&units));
                    }
                }
                lfn.clear();
                out.push(e);
            }
        }
        Ok(out)
    }

    /// Acrescenta entradas consecutivas no fim do diretório (depois da última
    /// usada), alocando um cluster novo se não couberem no último.
    pub(crate) fn append_entries(&mut self, dir: u32, entries: &[[u8; ENTRY]]) -> Result<()> {
        let per = self.cluster_size() / ENTRY;
        if entries.len() > per {
            return Err(Error::InvalidName);
        }
        let chain = self.chain(dir)?;
        let last = *chain
            .last()
            .ok_or(Error::Corrupt("diretório sem clusters"))?;
        let mut buf = vec![0u8; self.cluster_size()];
        self.read_cluster(last, &mut buf)?;
        let end = buf.chunks(ENTRY).position(|raw| raw[0] == 0x00);
        let (c, start) = match end {
            Some(i) if i + entries.len() <= per => (last, i),
            _ => {
                let c = self.alloc_cluster()?;
                self.zero_cluster(c)?;
                self.fat_set(last, c)?;
                // Os slots 0x00 que sobram no cluster antigo marcariam o fim do diretório e
                // esconderiam o cluster novo: viram "apagados".
                if let Some(i) = end {
                    for raw in buf.chunks_mut(ENTRY).skip(i) {
                        raw[0] = DELETED;
                    }
                    self.write_cluster(last, &buf)?;
                }
                (c, 0)
            }
        };
        for (k, e) in entries.iter().enumerate() {
            self.write_slot((c, start + k), e)?;
        }
        Ok(())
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

    /// Grava bytes crus no lugar de uma entrada existente.
    pub(crate) fn store_raw(&mut self, e: &RawEntry, bytes: &[u8; ENTRY]) -> Result<()> {
        let loc = e.loc.ok_or(Error::Corrupt("entrada sem posição"))?;
        self.write_slot(loc, bytes)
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
