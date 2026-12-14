//! NTFS **somente leitura** para o SORAOS (A3d).
//!
//! - `no_std` + `alloc`; roda dentro de apps WASM (`rescue`), no kernel e no host.
//! - Lê: setor de boot, MFT (inclusive fragmentada), correções de sequência de
//!   atualização ("fixups"), atributos residentes e não residentes, runlists
//!   (com buracos = arquivos esparsos), `$ATTRIBUTE_LIST` (atributos espalhados
//!   em vários registros), índices `$I30` em árvore B (`$INDEX_ROOT` +
//!   `$INDEX_ALLOCATION`), nomes Win32/POSIX (ignora os nomes DOS 8.3 duplicados)
//!   e o rótulo do volume.
//! - Recusa (`Error::Unsupported`): arquivos comprimidos e criptografados.
//! - Nomes comparados sem diferença de maiúsculas (aproximação da `$UpCase`).
//! - Não lê o `$LogFile`: um volume desligado sem desmontar pode estar atrasado.

#![no_std]
#![forbid(unsafe_code)]

extern crate alloc;
#[cfg(test)]
extern crate std;

use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;

pub const SECTOR: usize = 512;

const ROOT_RECORD: u64 = 5;
const VOLUME_RECORD: u64 = 3;
/// Registros 0–23 são do sistema (`$MFT`, `$LogFile`...): não aparecem nas listagens.
const FIRST_USER_RECORD: u64 = 24;

const AT_ATTRIBUTE_LIST: u32 = 0x20;
const AT_FILE_NAME: u32 = 0x30;
const AT_VOLUME_NAME: u32 = 0x60;
const AT_DATA: u32 = 0x80;
const AT_INDEX_ROOT: u32 = 0x90;
const AT_INDEX_ALLOCATION: u32 = 0xA0;
const AT_END: u32 = 0xFFFF_FFFF;

const ATTR_COMPRESSED: u16 = 0x0001;
const ATTR_ENCRYPTED: u16 = 0x4000;
const RECORD_IN_USE: u16 = 0x1;
const RECORD_IS_DIR: u16 = 0x2;
const NAMESPACE_DOS: u8 = 2;

/// Lê setores de 512 bytes de uma partição.
pub trait SectorReader {
    fn read(&mut self, lba: u64, buf: &mut [u8]) -> core::result::Result<(), IoError>;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct IoError;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Error {
    Io,
    NotNtfs,
    Unsupported(&'static str),
    Corrupt(&'static str),
    NotFound,
    NotADirectory,
    IsADirectory,
    TooLarge,
}

impl From<IoError> for Error {
    fn from(_: IoError) -> Self {
        Error::Io
    }
}

pub type Result<T> = core::result::Result<T, Error>;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub name: String,
    pub is_dir: bool,
    pub size: u64,
    pub record: u64,
}

/// Leitura little-endian; fora do buffer devolve 0 (C10f: um campo de disco
/// corrompido vira valor inválido, recusado adiante, e não pânico no kernel).
fn u16_at(b: &[u8], i: usize) -> u16 {
    le::<2>(b, i).map_or(0, u16::from_le_bytes)
}

fn u32_at(b: &[u8], i: usize) -> u32 {
    le::<4>(b, i).map_or(0, u32::from_le_bytes)
}

fn u64_at(b: &[u8], i: usize) -> u64 {
    le::<8>(b, i).map_or(0, u64::from_le_bytes)
}

fn le<const N: usize>(b: &[u8], i: usize) -> Option<[u8; N]> {
    b.get(i..i.checked_add(N)?)?.try_into().ok()
}

fn utf16(b: &[u8]) -> String {
    let units: Vec<u16> = b
        .chunks_exact(2)
        .map(|c| u16::from_le_bytes([c[0], c[1]]))
        .collect();
    String::from_utf16_lossy(&units)
}

fn same_name(a: &str, b: &str) -> bool {
    a.chars()
        .flat_map(char::to_lowercase)
        .eq(b.chars().flat_map(char::to_lowercase))
}

/// Trecho de uma runlist, em clusters. `lcn = None` = buraco (esparso).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Run {
    vcn: u64,
    lcn: Option<u64>,
    len: u64,
}

fn decode_runs(b: &[u8], start_vcn: u64) -> Result<Vec<Run>> {
    let mut out = Vec::new();
    let mut i = 0;
    let mut vcn = start_vcn;
    let mut lcn: i64 = 0;
    while i < b.len() && b[i] != 0 {
        let h = b[i];
        let (ln, on) = ((h & 0x0F) as usize, (h >> 4) as usize);
        if ln == 0 || ln > 8 || on > 8 || i + 1 + ln + on > b.len() {
            return Err(Error::Corrupt("runlist"));
        }
        let mut len = 0u64;
        for k in 0..ln {
            len |= (b[i + 1 + k] as u64) << (8 * k);
        }
        let run_lcn = if on == 0 {
            None
        } else {
            let mut off = 0i64;
            for k in 0..on {
                off |= (b[i + 1 + ln + k] as i64) << (8 * k);
            }
            // Extensão de sinal.
            let shift = 64 - 8 * on as u32;
            off = (off << shift) >> shift;
            lcn += off;
            if lcn < 0 {
                return Err(Error::Corrupt("runlist"));
            }
            Some(lcn as u64)
        };
        out.push(Run {
            vcn,
            lcn: run_lcn,
            len,
        });
        vcn += len;
        i += 1 + ln + on;
    }
    Ok(out)
}

/// Um atributo (já reunido, se vier espalhado por `$ATTRIBUTE_LIST`).
#[derive(Debug, Clone)]
struct Attr {
    ty: u32,
    name: String,
    flags: u16,
    id: u16,
    resident: Option<Vec<u8>>,
    start_vcn: u64,
    runs: Vec<Run>,
    data_size: u64,
    init_size: u64,
}

struct Record {
    flags: u16,
    attrs: Vec<Attr>,
}

pub struct Ntfs<D> {
    dev: D,
    sector_size: usize,
    cluster_size: u64,
    record_size: usize,
    mft_runs: Vec<Run>,
    label: String,
}

impl<D: SectorReader> Ntfs<D> {
    pub fn mount(mut dev: D) -> Result<Self> {
        let mut bs = [0u8; SECTOR];
        dev.read(0, &mut bs)?;
        if &bs[3..11] != b"NTFS    " {
            return Err(Error::NotNtfs);
        }
        let sector_size = u16_at(&bs, 11) as usize;
        let spc_raw = bs[13];
        let spc: u64 = if spc_raw > 0x80 {
            1 << (256 - spc_raw as u32)
        } else {
            spc_raw as u64
        };
        if !(256..=4096).contains(&sector_size) || !sector_size.is_power_of_two() || spc == 0 {
            return Err(Error::Corrupt("setor de boot"));
        }
        let cluster_size = spc * sector_size as u64;
        let cpr = bs[64] as i8;
        let record_size = if cpr < 0 {
            1usize << (-cpr) as u32
        } else {
            cpr as usize * cluster_size as usize
        };
        if !(512..=65536).contains(&record_size) {
            return Err(Error::Corrupt("tamanho do registro da MFT"));
        }
        let mft_lcn = u64_at(&bs, 48);
        let mut fs = Self {
            dev,
            sector_size,
            cluster_size,
            record_size,
            // Provisório: só o começo da MFT, para ler o registro 0 ($MFT).
            mft_runs: vec![Run {
                vcn: 0,
                lcn: Some(mft_lcn),
                len: 16,
            }],
            label: String::new(),
        };
        let mft = fs.record(0)?;
        let data = mft
            .attrs
            .iter()
            .find(|a| a.ty == AT_DATA && a.name.is_empty())
            .ok_or(Error::Corrupt("$MFT sem $DATA"))?;
        if data.runs.is_empty() {
            return Err(Error::Corrupt("$MFT residente"));
        }
        fs.mft_runs = data.runs.clone();
        if let Ok(vol) = fs.record(VOLUME_RECORD)
            && let Some(name) = vol.attrs.iter().find(|a| a.ty == AT_VOLUME_NAME)
            && let Some(v) = &name.resident
        {
            fs.label = utf16(v);
        }
        Ok(fs)
    }

    pub fn label(&self) -> &str {
        &self.label
    }

    pub fn cluster_size(&self) -> u64 {
        self.cluster_size
    }

    /// Lê `[offset, offset + len)`, em pedaços de até `CHUNK` setores (alguns
    /// dispositivos limitam o tamanho de cada pedido).
    fn read_bytes(&mut self, offset: u64, buf: &mut [u8]) -> Result<()> {
        const CHUNK: usize = 128 * SECTOR;
        let mut done = 0;
        while done < buf.len() {
            let n = (buf.len() - done).min(CHUNK);
            self.read_span(offset + done as u64, &mut buf[done..done + n])?;
            done += n;
        }
        Ok(())
    }

    fn read_span(&mut self, offset: u64, buf: &mut [u8]) -> Result<()> {
        let first = offset / SECTOR as u64;
        let skip = (offset % SECTOR as u64) as usize;
        let total = (skip + buf.len()).div_ceil(SECTOR);
        let mut tmp = vec![0u8; total * SECTOR];
        self.dev.read(first, &mut tmp)?;
        buf.copy_from_slice(&tmp[skip..skip + buf.len()]);
        Ok(())
    }

    /// Lê `[off, off + len)` de um fluxo descrito por `runs` (buracos = zero).
    fn read_runs(&mut self, runs: &[Run], off: u64, buf: &mut [u8]) -> Result<()> {
        let cs = self.cluster_size;
        let mut done = 0usize;
        while done < buf.len() {
            let pos = off + done as u64;
            let vcn = pos / cs;
            let run = runs
                .iter()
                .find(|r| vcn >= r.vcn && vcn < r.vcn + r.len)
                .ok_or(Error::Corrupt("fora da runlist"))?;
            let run_end = (run.vcn + run.len) * cs;
            let n = ((run_end - pos) as usize).min(buf.len() - done);
            match run.lcn {
                None => buf[done..done + n].fill(0),
                Some(lcn) => {
                    let phys = lcn * cs + (pos - run.vcn * cs);
                    self.read_bytes(phys, &mut buf[done..done + n])?;
                }
            }
            done += n;
        }
        Ok(())
    }

    /// Desfaz as correções de sequência de atualização de um registro/INDX.
    fn fixups(&self, buf: &mut [u8]) -> Result<()> {
        let usa = u16_at(buf, 4) as usize;
        let count = u16_at(buf, 6) as usize;
        if count == 0 || usa + count * 2 > buf.len() {
            return Err(Error::Corrupt("fixups"));
        }
        let usn = [buf[usa], buf[usa + 1]];
        for i in 1..count {
            let pos = i * self.sector_size - 2;
            if pos + 2 > buf.len() {
                break;
            }
            if buf[pos..pos + 2] != usn {
                return Err(Error::Corrupt("fixups (registro rasgado)"));
            }
            buf[pos] = buf[usa + i * 2];
            buf[pos + 1] = buf[usa + i * 2 + 1];
        }
        Ok(())
    }

    fn raw_record(&mut self, n: u64) -> Result<Vec<u8>> {
        let mut buf = vec![0u8; self.record_size];
        let runs = self.mft_runs.clone();
        self.read_runs(&runs, n * self.record_size as u64, &mut buf)?;
        if &buf[..4] != b"FILE" {
            return Err(Error::Corrupt("registro da MFT sem assinatura"));
        }
        self.fixups(&mut buf)?;
        Ok(buf)
    }

    fn parse_attrs(buf: &[u8]) -> Result<Vec<Attr>> {
        let mut out = Vec::new();
        let mut i = u16_at(buf, 20) as usize;
        while i + 16 <= buf.len() {
            let ty = u32_at(buf, i);
            if ty == AT_END {
                break;
            }
            let len = u32_at(buf, i + 4) as usize;
            if len < 16 || i + len > buf.len() {
                return Err(Error::Corrupt("atributo"));
            }
            let a = &buf[i..i + len];
            let nlen = a[9] as usize;
            let noff = u16_at(a, 10) as usize;
            let name = if nlen > 0 && noff + nlen * 2 <= len {
                utf16(&a[noff..noff + nlen * 2])
            } else {
                String::new()
            };
            let flags = u16_at(a, 12);
            let id = u16_at(a, 14);
            let attr = if a[8] == 0 {
                if len < 24 {
                    return Err(Error::Corrupt("atributo residente"));
                }
                let vlen = u32_at(a, 16) as usize;
                let voff = u16_at(a, 20) as usize;
                if voff + vlen > len {
                    return Err(Error::Corrupt("atributo residente"));
                }
                Attr {
                    ty,
                    name,
                    flags,
                    id,
                    resident: Some(a[voff..voff + vlen].to_vec()),
                    start_vcn: 0,
                    runs: Vec::new(),
                    data_size: vlen as u64,
                    init_size: vlen as u64,
                }
            } else {
                if len < 64 {
                    return Err(Error::Corrupt("atributo não residente"));
                }
                let start_vcn = u64_at(a, 16);
                let roff = u16_at(a, 32) as usize;
                Attr {
                    ty,
                    name,
                    flags,
                    id,
                    resident: None,
                    start_vcn,
                    runs: decode_runs(&a[roff.min(len)..], start_vcn)?,
                    data_size: u64_at(a, 48),
                    init_size: u64_at(a, 56),
                }
            };
            out.push(attr);
            i += len;
        }
        Ok(out)
    }

    /// Registro `n` com os atributos reunidos (segue `$ATTRIBUTE_LIST`).
    fn record(&mut self, n: u64) -> Result<Record> {
        let buf = self.raw_record(n)?;
        let flags = u16_at(&buf, 22);
        let mut attrs = Self::parse_attrs(&buf)?;
        if let Some(list) = attrs.iter().find(|a| a.ty == AT_ATTRIBUTE_LIST).cloned() {
            let value = self.attr_value(&list, 1 << 20)?;
            let mut extra: Vec<Attr> = Vec::new();
            let mut i = 0;
            while i + 26 <= value.len() {
                let ty = u32_at(&value, i);
                let rlen = u16_at(&value, i + 4) as usize;
                if rlen < 26 || i + rlen > value.len() {
                    break;
                }
                let rec = u64_at(&value, i + 16) & 0x0000_FFFF_FFFF_FFFF;
                let id = u16_at(&value, i + 24);
                if rec != n {
                    let other = Self::parse_attrs(&self.raw_record(rec)?)?;
                    extra.extend(other.into_iter().filter(|a| a.ty == ty && a.id == id));
                }
                i += rlen;
            }
            attrs.extend(extra);
            // Junta os pedaços não residentes do mesmo atributo, em ordem de VCN.
            attrs.sort_by_key(|a| (a.ty, a.name.clone(), a.start_vcn));
            let mut merged: Vec<Attr> = Vec::new();
            for a in attrs {
                match merged.last_mut() {
                    Some(m)
                        if m.ty == a.ty
                            && m.name == a.name
                            && m.resident.is_none()
                            && a.resident.is_none()
                            && a.start_vcn > 0 =>
                    {
                        m.runs.extend(a.runs);
                    }
                    _ => merged.push(a),
                }
            }
            attrs = merged;
        }
        Ok(Record { flags, attrs })
    }

    fn attr_value(&mut self, a: &Attr, max: u64) -> Result<Vec<u8>> {
        if let Some(v) = &a.resident {
            return Ok(v.clone());
        }
        if a.flags & ATTR_COMPRESSED != 0 {
            return Err(Error::Unsupported("arquivo comprimido"));
        }
        if a.flags & ATTR_ENCRYPTED != 0 {
            return Err(Error::Unsupported("arquivo criptografado"));
        }
        if a.data_size > max {
            return Err(Error::TooLarge);
        }
        let mut out = vec![0u8; a.data_size as usize];
        let init = a.init_size.min(a.data_size) as usize;
        let runs = a.runs.clone();
        self.read_runs(&runs, 0, &mut out[..init])?;
        Ok(out)
    }

    /// Entradas de um nó de índice (bytes a partir do cabeçalho do nó).
    fn index_node(
        &mut self,
        node: &[u8],
        alloc: Option<&Attr>,
        block_size: u64,
        index_size: usize,
        out: &mut Vec<(String, u64)>,
        depth: u32,
    ) -> Result<()> {
        if depth > 32 {
            return Err(Error::Corrupt("índice profundo demais"));
        }
        let mut i = u32_at(node, 0) as usize;
        let end = (u32_at(node, 4) as usize).min(node.len());
        while i + 16 <= end {
            let elen = u16_at(node, i + 8) as usize;
            let klen = u16_at(node, i + 10) as usize;
            let eflags = u32_at(node, i + 12);
            if elen < 16 || i + elen > node.len() {
                return Err(Error::Corrupt("entrada de índice"));
            }
            if eflags & 1 != 0 {
                let vcn = u64_at(node, i + elen - 8);
                let alloc = alloc.ok_or(Error::Corrupt("índice sem $INDEX_ALLOCATION"))?;
                let mut blk = vec![0u8; index_size];
                let runs = alloc.runs.clone();
                let at = vcn
                    .checked_mul(block_size)
                    .ok_or(Error::Corrupt("VCN do índice"))?;
                self.read_runs(&runs, at, &mut blk)?;
                if blk.get(..4) != Some(b"INDX") {
                    return Err(Error::Corrupt("bloco INDX"));
                }
                self.fixups(&mut blk)?;
                self.index_node(
                    &blk[24..],
                    Some(alloc),
                    block_size,
                    index_size,
                    out,
                    depth + 1,
                )?;
            }
            if eflags & 2 != 0 {
                break;
            }
            if klen >= 66 {
                // A chave tem de caber na entrada (C10f: achado do fuzzer).
                if 16 + klen > elen {
                    return Err(Error::Corrupt("chave de índice maior que a entrada"));
                }
                let key = &node[i + 16..i + 16 + klen];
                let nlen = key[64] as usize;
                let ns = key[65];
                if ns != NAMESPACE_DOS && 66 + nlen * 2 <= key.len() {
                    let rec = u64_at(node, i) & 0x0000_FFFF_FFFF_FFFF;
                    out.push((utf16(&key[66..66 + nlen * 2]), rec));
                }
            }
            i += elen;
        }
        Ok(())
    }

    /// (nome, registro) dos filhos de uma pasta.
    fn children(&mut self, dir: &Record) -> Result<Vec<(String, u64)>> {
        if dir.flags & RECORD_IS_DIR == 0 {
            return Err(Error::NotADirectory);
        }
        let root = dir
            .attrs
            .iter()
            .find(|a| a.ty == AT_INDEX_ROOT && a.name == "$I30")
            .and_then(|a| a.resident.clone())
            .ok_or(Error::Corrupt("pasta sem $INDEX_ROOT"))?;
        if root.len() < 32 {
            return Err(Error::Corrupt("$INDEX_ROOT"));
        }
        let index_size = u32_at(&root, 8) as usize;
        // Blocos INDX válidos: potência de 2 de 512 B a 64 KiB (C10f: o
        // tamanho vem do disco e virava uma alocação de até 4 GiB).
        if !index_size.is_power_of_two() || !(SECTOR..=64 * 1024).contains(&index_size) {
            return Err(Error::Corrupt("tamanho de bloco de índice"));
        }
        let block_size = if index_size as u64 >= self.cluster_size {
            self.cluster_size
        } else {
            SECTOR as u64
        };
        let alloc = dir
            .attrs
            .iter()
            .find(|a| a.ty == AT_INDEX_ALLOCATION && a.name == "$I30")
            .cloned();
        let mut out = Vec::new();
        self.index_node(
            &root[16..],
            alloc.as_ref(),
            block_size,
            index_size,
            &mut out,
            0,
        )?;
        Ok(out)
    }

    fn lookup(&mut self, path: &str) -> Result<(u64, Record)> {
        let mut n = ROOT_RECORD;
        let mut rec = self.record(n)?;
        for comp in path.split('/').filter(|c| !c.is_empty()) {
            let kids = self.children(&rec)?;
            n = kids
                .into_iter()
                .find(|(name, _)| same_name(name, comp))
                .ok_or(Error::NotFound)?
                .1;
            rec = self.record(n)?;
        }
        Ok((n, rec))
    }

    fn data_size(rec: &Record) -> u64 {
        rec.attrs
            .iter()
            .find(|a| a.ty == AT_DATA && a.name.is_empty() && a.start_vcn == 0)
            .map_or(0, |a| a.data_size)
    }

    /// Conteúdo de uma pasta, em ordem alfabética (sem arquivos do sistema).
    pub fn list(&mut self, path: &str) -> Result<Vec<Entry>> {
        let (_, dir) = self.lookup(path)?;
        let mut kids = self.children(&dir)?;
        kids.retain(|(_, r)| *r >= FIRST_USER_RECORD);
        kids.sort_by(|a, b| a.0.cmp(&b.0));
        // Hard links são nomes distintos do mesmo registro: só remove repetidos exatos.
        kids.dedup();
        let mut out = Vec::with_capacity(kids.len());
        for (name, record) in kids {
            let rec = self.record(record)?;
            if rec.flags & RECORD_IN_USE == 0 {
                continue;
            }
            let is_dir = rec.flags & RECORD_IS_DIR != 0;
            out.push(Entry {
                name,
                is_dir,
                size: if is_dir { 0 } else { Self::data_size(&rec) },
                record,
            });
        }
        Ok(out)
    }

    /// Lê um arquivo inteiro (até `max` bytes).
    pub fn read_file(&mut self, path: &str, max: u64) -> Result<Vec<u8>> {
        let (_, rec) = self.lookup(path)?;
        if rec.flags & RECORD_IS_DIR != 0 {
            return Err(Error::IsADirectory);
        }
        let data = rec
            .attrs
            .iter()
            .find(|a| a.ty == AT_DATA && a.name.is_empty() && a.start_vcn == 0)
            .cloned()
            .ok_or(Error::Corrupt("arquivo sem $DATA"))?;
        self.attr_value(&data, max)
    }

    /// Nomes ignorados no que já foi lido (para testes de `$FILE_NAME`).
    #[doc(hidden)]
    pub fn file_names(&mut self, path: &str) -> Result<Vec<String>> {
        let (_, rec) = self.lookup(path)?;
        Ok(rec
            .attrs
            .iter()
            .filter(|a| a.ty == AT_FILE_NAME)
            .filter_map(|a| a.resident.as_ref())
            .filter(|v| v.len() >= 66)
            .map(|v| utf16(&v[66..(66 + v[64] as usize * 2).min(v.len())]))
            .collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Read;

    struct Img(Vec<u8>);

    impl SectorReader for Img {
        fn read(&mut self, lba: u64, buf: &mut [u8]) -> core::result::Result<(), IoError> {
            let a = lba as usize * SECTOR;
            buf.copy_from_slice(self.0.get(a..a + buf.len()).ok_or(IoError)?);
            Ok(())
        }
    }

    fn fs() -> Ntfs<Img> {
        let mut out = Vec::new();
        flate2::read::GzDecoder::new(&include_bytes!("../fixtures/ntfs.img.gz")[..])
            .read_to_end(&mut out)
            .unwrap();
        Ntfs::mount(Img(out)).unwrap()
    }

    #[test]
    fn runlist_decoding() {
        // 0x21: 1 byte de tamanho, 2 de deslocamento; depois um buraco (0x01).
        let runs = decode_runs(
            &[0x21, 0x10, 0x00, 0x01, 0x01, 0x05, 0x11, 0x02, 0xFE, 0x00],
            0,
        )
        .unwrap();
        assert_eq!(
            runs,
            [
                Run {
                    vcn: 0,
                    lcn: Some(0x100),
                    len: 0x10
                },
                Run {
                    vcn: 0x10,
                    lcn: None,
                    len: 5
                },
                Run {
                    vcn: 0x15,
                    lcn: Some(0xFE),
                    len: 2
                },
            ]
        );
    }

    #[test]
    fn ntfs_fixture() {
        let mut fs = fs();
        assert_eq!(fs.label(), "SORANTFS");
        assert_eq!(fs.cluster_size(), 4096);
        let root: Vec<_> = fs
            .list("/")
            .unwrap()
            .into_iter()
            .map(|e| (e.name, e.is_dir))
            .collect();
        assert_eq!(
            root,
            [
                ("Documentos Importantes".into(), true),
                ("dados".into(), true),
                ("leiame.txt".into(), false),
                ("links".into(), true),
                ("muitos".into(), true),
            ]
        );
        assert_eq!(
            fs.read_file("/leiame.txt", 1 << 20).unwrap(),
            b"disco NTFS de teste do SORAOS\n"
        );
        // Sem diferença de maiúsculas, e com acento no nome.
        assert_eq!(
            fs.read_file("/documentos importantes/NOTA.TXT", 100)
                .unwrap(),
            b"ola do NTFS\n"
        );
        assert_eq!(
            fs.read_file("/Documentos Importantes/relatório.txt", 100)
                .unwrap(),
            "acentuação: ção\n".as_bytes()
        );
        let big: Vec<u8> = (0..300_000).map(|i| (i % 251) as u8).collect();
        assert_eq!(fs.read_file("/dados/grande.bin", 1 << 20).unwrap(), big);
        let sparse = fs.read_file("/dados/esparso.bin", 2 << 20).unwrap();
        assert_eq!(sparse.len(), 1_048_582);
        assert!(sparse[..1_048_576].iter().all(|&b| b == 0));
        assert_eq!(&sparse[1_048_576..], b"fim!\n\n");
        let many = fs.list("/muitos").unwrap();
        assert_eq!(many.len(), 300);
        assert_eq!(
            (many[123].name.as_str(), many[123].size),
            ("arq123.txt", 12)
        );
        assert_eq!(
            fs.read_file("/muitos/arq299.txt", 100).unwrap(),
            b"arquivo 299\n"
        );
        assert_eq!(fs.read_file("/nada", 10), Err(Error::NotFound));
        assert_eq!(fs.read_file("/dados", 10), Err(Error::IsADirectory));
        assert_eq!(fs.read_file("/dados/grande.bin", 10), Err(Error::TooLarge));
        assert!(
            fs.file_names("/leiame.txt")
                .unwrap()
                .contains(&"leiame.txt".into())
        );
    }

    #[test]
    fn attribute_list_and_hard_links() {
        let mut fs = fs();
        // 31 nomes do mesmo arquivo, espalhados em registros de extensão.
        assert_eq!(fs.file_names("/links/original.txt").unwrap().len(), 31);
        let links = fs.list("/links").unwrap();
        assert_eq!(links.len(), 31);
        assert!(
            links
                .iter()
                .all(|e| e.record == links[0].record && e.size == 13)
        );
        assert_eq!(
            fs.read_file(
                "/links/um nome bem comprido numero 17 para encher o registro.txt",
                100
            )
            .unwrap(),
            b"muitos nomes\n"
        );
    }

    #[test]
    fn rejects_non_ntfs() {
        assert_eq!(
            Ntfs::mount(Img(vec![0u8; 4096])).err(),
            Some(Error::NotNtfs)
        );
    }
}
