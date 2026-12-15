//! FAT32 para o SORAOS Core: montar, ler, escrever, listar, criar diretórios,
//! remover e formatar.
//!
//! - `no_std` + `alloc`; testado no host com um disco em memória.
//! - Setores de 512 bytes. Grava nomes **8.3**; **lê** nomes longos (LFN) de
//!   outros sistemas (`DirEntry::long_name`) e aceita-os nos caminhos (A3b).
//!   `set_long_name` grava um nome longo (usado para gerar imagens de teste). Comparação sem diferença de
//!   maiúsculas/minúsculas; nomes são gravados em maiúsculas.
//! - API de arquivo inteiro (`read_file`/`write_file`). Leitura parcial e
//!   handles vêm quando a ABI (WASI filesystem) precisar.
//! - Cache de **um setor da FAT** com escrita adiada: as alterações vão para
//!   todas as cópias da FAT no fim de cada operação pública que altera o volume
//!   (ou quando outro setor da FAT é necessário). Clusters consecutivos são lidos
//!   e gravados em blocos de até `RUN_SECTORS` setores.
//! - Datas gravadas como zero; FSInfo marcado como "desconhecido".

#![no_std]
#![forbid(unsafe_code)]

extern crate alloc;
#[cfg(test)]
extern crate std;

mod dir;
mod format;
mod name;
pub mod testimg;

use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;

pub use dir::DirEntry;
use dir::RawEntry;
pub use format::format;

pub const SECTOR: usize = 512;
const EOC: u32 = 0x0FFF_FFF8; // >= isto: fim de cadeia
const EOC_WRITE: u32 = 0x0FFF_FFFF;
const BAD: u32 = 0x0FFF_FFF7;
const ATTR_DIR: u8 = 0x10;

/// Dispositivo de blocos com setores de 512 bytes.
pub trait BlockDevice {
    fn read(&mut self, lba: u64, buf: &mut [u8]) -> core::result::Result<(), IoError>;
    fn write(&mut self, lba: u64, buf: &[u8]) -> core::result::Result<(), IoError>;
    fn sectors(&self) -> u64;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct IoError;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    Io,
    NotFat32,
    Unsupported(&'static str),
    Corrupt(&'static str),
    NotFound,
    NotADirectory,
    IsADirectory,
    AlreadyExists,
    DirectoryNotEmpty,
    InvalidName,
    NoSpace,
}

impl From<IoError> for Error {
    fn from(_: IoError) -> Self {
        Error::Io
    }
}

pub type Result<T> = core::result::Result<T, Error>;

/// Leitura little-endian; fora do buffer devolve 0 (C10f: um campo de disco
/// corrompido vira valor inválido, recusado adiante, e não pânico no kernel).
fn u16_at(b: &[u8], at: usize) -> u16 {
    at.checked_add(2)
        .and_then(|end| b.get(at..end))
        .map_or(0, |s| u16::from_le_bytes([s[0], s[1]]))
}
fn u32_at(b: &[u8], at: usize) -> u32 {
    at.checked_add(4)
        .and_then(|end| b.get(at..end))
        .map_or(0, |s| u32::from_le_bytes([s[0], s[1], s[2], s[3]]))
}

/// Um volume FAT32 montado.
pub struct Fat32<D: BlockDevice> {
    dev: D,
    spc: u32,
    fat_start: u64,
    fat_size: u64,
    num_fats: u64,
    data_start: u64,
    clusters: u32,
    root: u32,
    label: String,
    /// Onde começar a procurar cluster livre.
    hint: u32,
    /// Setor da FAT em cache (índice dentro de uma cópia), e se foi alterado.
    fat_cache: Option<(u64, [u8; SECTOR])>,
    fat_dirty: bool,
}

/// Maior bloco de setores consecutivos lido/gravado de uma vez.
const RUN_SECTORS: u64 = 64;

impl<D: BlockDevice> Fat32<D> {
    /// Lê o setor de boot e valida que é um FAT32 com setores de 512 B.
    pub fn mount(mut dev: D) -> Result<Self> {
        let mut bs = [0u8; SECTOR];
        dev.read(0, &mut bs)?;
        if bs[510] != 0x55 || bs[511] != 0xAA || &bs[82..90] != b"FAT32   " {
            return Err(Error::NotFat32);
        }
        if u16_at(&bs, 11) as usize != SECTOR {
            return Err(Error::Unsupported("setor diferente de 512 bytes"));
        }
        let spc = bs[13] as u32;
        let reserved = u16_at(&bs, 14) as u64;
        let num_fats = bs[16] as u64;
        let total = u32_at(&bs, 32) as u64;
        let fat_size = u32_at(&bs, 36) as u64;
        let root = u32_at(&bs, 44);
        if spc == 0 || !spc.is_power_of_two() || num_fats == 0 || fat_size == 0 {
            return Err(Error::Corrupt("BPB inválido"));
        }
        let data_start = reserved + num_fats * fat_size;
        if total <= data_start || total > dev.sectors() {
            return Err(Error::Corrupt("tamanho do volume inválido"));
        }
        let clusters = ((total - data_start) / spc as u64) as u32;
        if clusters == 0 {
            return Err(Error::Corrupt("volume sem clusters de dados"));
        }
        let label = String::from(core::str::from_utf8(&bs[71..82]).unwrap_or("").trim_end());
        Ok(Self {
            dev,
            spc,
            fat_start: reserved,
            fat_size,
            num_fats,
            data_start,
            clusters,
            root,
            label,
            hint: 2,
            fat_cache: None,
            fat_dirty: false,
        })
    }

    /// Rótulo do volume (BPB).
    pub fn label(&self) -> &str {
        &self.label
    }

    pub fn cluster_size(&self) -> usize {
        self.spc as usize * SECTOR
    }

    /// Devolve o dispositivo (para desmontar).
    pub fn into_inner(self) -> D {
        self.dev
    }

    // --- clusters e FAT --------------------------------------------------------

    fn valid_cluster(&self, c: u32) -> bool {
        c >= 2 && c < self.clusters + 2
    }

    fn cluster_lba(&self, c: u32) -> u64 {
        self.data_start + (c as u64 - 2) * self.spc as u64
    }

    /// Grava o setor da FAT em cache em todas as cópias, se foi alterado.
    fn flush_fat(&mut self) -> Result<()> {
        if self.fat_dirty
            && let Some((idx, s)) = self.fat_cache
        {
            for copy in 0..self.num_fats {
                self.dev
                    .write(self.fat_start + copy * self.fat_size + idx, &s)?;
            }
        }
        self.fat_dirty = false;
        Ok(())
    }

    /// Setor `idx` da FAT (primeira cópia), pelo cache.
    fn fat_sector(&mut self, idx: u64) -> Result<&mut [u8; SECTOR]> {
        if self.fat_cache.map(|(i, _)| i) != Some(idx) {
            self.flush_fat()?;
            let mut s = [0u8; SECTOR];
            self.dev.read(self.fat_start + idx, &mut s)?;
            self.fat_cache = Some((idx, s));
        }
        Ok(&mut self.fat_cache.as_mut().expect("acabou de ser preenchido").1)
    }

    fn fat_get(&mut self, c: u32) -> Result<u32> {
        let off = c as u64 * 4;
        let s = self.fat_sector(off / SECTOR as u64)?;
        Ok(u32_at(s, (off % SECTOR as u64) as usize) & 0x0FFF_FFFF)
    }

    fn fat_set(&mut self, c: u32, value: u32) -> Result<()> {
        let off = c as u64 * 4;
        let at = (off % SECTOR as u64) as usize;
        let s = self.fat_sector(off / SECTOR as u64)?;
        let old = u32_at(s, at);
        let new = (old & 0xF000_0000) | (value & 0x0FFF_FFFF);
        s[at..at + 4].copy_from_slice(&new.to_le_bytes());
        self.fat_dirty = true;
        Ok(())
    }

    /// Clusters de `chain` agrupados em trechos contíguos no disco:
    /// (primeiro cluster, quantos), cada trecho com até `RUN_SECTORS` setores.
    fn runs(&self, chain: &[u32]) -> Vec<(u32, usize)> {
        let max = (RUN_SECTORS / self.spc as u64).max(1) as usize;
        let mut out: Vec<(u32, usize)> = Vec::new();
        for &c in chain {
            match out.last_mut() {
                Some((first, n)) if *first + *n as u32 == c && *n < max => *n += 1,
                _ => out.push((c, 1)),
            }
        }
        out
    }

    /// Cadeia de clusters a partir de `first` (vazia se `first == 0`).
    fn chain(&mut self, first: u32) -> Result<Vec<u32>> {
        let mut out = Vec::new();
        let mut c = first;
        while c != 0 && c < EOC {
            if !self.valid_cluster(c) || c == BAD {
                return Err(Error::Corrupt("cadeia de clusters inválida"));
            }
            if out.len() > self.clusters as usize {
                return Err(Error::Corrupt("ciclo na cadeia de clusters"));
            }
            out.push(c);
            c = self.fat_get(c)?;
        }
        Ok(out)
    }

    fn alloc_cluster(&mut self) -> Result<u32> {
        let total = self.clusters;
        for i in 0..total {
            let c = 2 + (self.hint - 2 + i) % total;
            if self.fat_get(c)? == 0 {
                self.fat_set(c, EOC_WRITE)?;
                self.hint = c + 1;
                if self.hint >= total + 2 {
                    self.hint = 2;
                }
                return Ok(c);
            }
        }
        Err(Error::NoSpace)
    }

    /// Aloca `n` clusters encadeados. Em caso de falta de espaço, libera o
    /// que já tinha alocado.
    fn alloc_chain(&mut self, n: usize) -> Result<Vec<u32>> {
        let mut chain = Vec::with_capacity(n);
        for _ in 0..n {
            match self.alloc_cluster() {
                Ok(c) => {
                    if let Some(&prev) = chain.last() {
                        self.fat_set(prev, c)?;
                    }
                    chain.push(c);
                }
                Err(e) => {
                    if let Some(&first) = chain.first() {
                        self.free_chain(first)?;
                    }
                    return Err(e);
                }
            }
        }
        Ok(chain)
    }

    fn free_chain(&mut self, first: u32) -> Result<()> {
        for c in self.chain(first)? {
            self.fat_set(c, 0)?;
            self.hint = self.hint.min(c);
        }
        Ok(())
    }

    fn read_cluster(&mut self, c: u32, buf: &mut [u8]) -> Result<()> {
        let lba = self.cluster_lba(c);
        self.dev.read(lba, buf)?;
        Ok(())
    }

    fn write_cluster(&mut self, c: u32, buf: &[u8]) -> Result<()> {
        let lba = self.cluster_lba(c);
        self.dev.write(lba, buf)?;
        Ok(())
    }

    fn zero_cluster(&mut self, c: u32) -> Result<()> {
        let zero = vec![0u8; self.cluster_size()];
        self.write_cluster(c, &zero)
    }

    // --- caminhos ---------------------------------------------------------------

    /// Resolve um caminho até a entrada. `/` não tem entrada (é a raiz).
    fn lookup(&mut self, path: &str) -> Result<Option<RawEntry>> {
        let mut dir = self.root;
        let mut found = None;
        for comp in path.split('/').filter(|c| !c.is_empty()) {
            if let Some(e) = &found {
                let e: &RawEntry = e;
                if !e.is_dir() {
                    return Err(Error::NotADirectory);
                }
                dir = e.first_cluster_or(self.root);
            }
            // Nome 8.3 ou nome longo (sem diferença de maiúsculas).
            let short = name::to_83(comp).ok();
            let entry = self.entries(dir)?.into_iter().find(|e| {
                short.as_ref() == Some(&e.name)
                    || e.long
                        .as_deref()
                        .is_some_and(|l| l.eq_ignore_ascii_case(comp))
            });
            found = Some(entry.ok_or(Error::NotFound)?);
        }
        Ok(found)
    }

    /// Cluster do diretório em `path` (a raiz é `/`).
    fn dir_cluster(&mut self, path: &str) -> Result<u32> {
        match self.lookup(path)? {
            None => Ok(self.root),
            Some(e) if e.is_dir() => Ok(e.first_cluster_or(self.root)),
            Some(_) => Err(Error::NotADirectory),
        }
    }

    fn split_parent(path: &str) -> Result<(&str, &str)> {
        let trimmed = path.trim_end_matches('/');
        let (parent, leaf) = match trimmed.rfind('/') {
            Some(i) => (&trimmed[..i], &trimmed[i + 1..]),
            None => ("", trimmed),
        };
        if leaf.is_empty() {
            return Err(Error::InvalidName);
        }
        Ok((if parent.is_empty() { "/" } else { parent }, leaf))
    }

    // --- API pública ------------------------------------------------------------

    pub fn exists(&mut self, path: &str) -> Result<bool> {
        match self.lookup(path) {
            Ok(_) => Ok(true),
            Err(Error::NotFound) => Ok(false),
            Err(e) => Err(e),
        }
    }

    /// Lista o diretório `path` (sem `.` e `..`).
    pub fn list(&mut self, path: &str) -> Result<Vec<DirEntry>> {
        let dir = self.dir_cluster(path)?;
        Ok(self
            .entries(dir)?
            .into_iter()
            .filter(|e| !e.is_dot())
            .map(|e| e.public())
            .collect())
    }

    /// Dá um nome longo (LFN) a uma entrada existente: a entrada 8.3 é marcada
    /// como apagada e regravada no fim do diretório, precedida das entradas
    /// LFN. Usado para gerar imagens de teste (o SORAOS não cria nomes longos).
    pub fn set_long_name(&mut self, path: &str, long: &str) -> Result<()> {
        let r = self.set_long_name_inner(path, long);
        self.flush_fat()?;
        r
    }

    fn set_long_name_inner(&mut self, path: &str, long: &str) -> Result<()> {
        if long.is_empty() || long.encode_utf16().count() > 255 {
            return Err(Error::InvalidName);
        }
        let (parent, _) = Self::split_parent(path)?;
        let dir = self.dir_cluster(parent)?;
        let e = self.lookup(path)?.ok_or(Error::NotFound)?;
        let mut entries = dir::lfn_entries(long, &e.name);
        let mut short = e.clone();
        short.long = None;
        entries.push(short.encode());
        let mut dead = e.encode();
        dead[0] = 0xE5;
        self.store_raw(&e, &dead)?;
        self.append_entries(dir, &entries)
    }

    /// Como [`Fat32::write_file`], mas aceita um nome longo (VFAT) no último componente: o arquivo
    /// ganha um nome 8.3 de substituição (`KERNEL~1`) e o nome longo. Um arquivo que já existe com
    /// esse nome longo é substituído. Nomes 8.3 válidos seguem o caminho normal. (Usado pelo
    /// instalador: a ESP precisa de `kernel-x86_64`.)
    pub fn write_file_long(&mut self, path: &str, data: &[u8]) -> Result<()> {
        let (parent, leaf) = Self::split_parent(path)?;
        if name::to_83(leaf).is_ok() {
            return self.write_file(path, data);
        }
        if leaf.is_empty() || leaf.encode_utf16().count() > 255 || leaf.contains(['/', '\\']) {
            return Err(Error::InvalidName);
        }
        let join = |n: &str| {
            if parent == "/" {
                alloc::format!("/{n}")
            } else {
                alloc::format!("{parent}/{n}")
            }
        };
        match self.lookup(path) {
            Ok(Some(e)) => {
                if e.is_dir() {
                    return Err(Error::IsADirectory);
                }
                return self.write_file(&join(&name::from_83(&e.name)), data);
            }
            Ok(None) | Err(Error::NotFound) => {}
            Err(e) => return Err(e),
        }
        let taken: Vec<String> = self.list(parent)?.into_iter().map(|e| e.name).collect();
        let alias = name::from_83(&name::alias_83(leaf, &taken)?);
        let alias_path = join(&alias);
        self.write_file(&alias_path, data)?;
        self.set_long_name(&alias_path, leaf)
    }

    /// Lê um arquivo inteiro.
    pub fn read_file(&mut self, path: &str) -> Result<Vec<u8>> {
        let e = self.lookup(path)?.ok_or(Error::IsADirectory)?;
        if e.is_dir() {
            return Err(Error::IsADirectory);
        }
        let size = e.size as usize;
        let cs = self.cluster_size();
        let mut chain = self.chain(e.first_cluster())?;
        chain.truncate(size.div_ceil(cs));
        // Reserva pelo que a cadeia tem de fato, não pelo tamanho da entrada
        // (C10f: uma entrada corrompida dizia 4 GiB e virava pânico no kernel).
        let mut out = Vec::with_capacity(size.min(chain.len().saturating_mul(cs)));
        for (first, n) in self.runs(&chain) {
            let mut buf = vec![0u8; n * cs];
            self.dev.read(self.cluster_lba(first), &mut buf)?;
            let take = (size - out.len()).min(buf.len());
            out.extend_from_slice(&buf[..take]);
        }
        if out.len() != size {
            return Err(Error::Corrupt("cadeia menor que o tamanho do arquivo"));
        }
        Ok(out)
    }

    /// Cria ou substitui um arquivo com `data`. O diretório pai precisa existir.
    pub fn write_file(&mut self, path: &str, data: &[u8]) -> Result<()> {
        let r = self.write_file_inner(path, data);
        self.flush_fat()?;
        r
    }

    fn write_file_inner(&mut self, path: &str, data: &[u8]) -> Result<()> {
        let (parent, leaf) = Self::split_parent(path)?;
        let name = name::to_83(leaf)?;
        let dir = self.dir_cluster(parent)?;

        let existing = self.find_in(dir, &name)?;
        if let Some(e) = &existing
            && e.is_dir()
        {
            return Err(Error::IsADirectory);
        }

        // Grava os dados novos primeiro; só depois troca a entrada e libera a
        // cadeia antiga (uma falha no meio não perde o arquivo anterior).
        let cs = self.cluster_size();
        let chain = self.alloc_chain(data.len().div_ceil(cs))?;
        let mut done = 0usize;
        for (first, n) in self.runs(&chain) {
            let mut buf = vec![0u8; n * cs];
            let take = (data.len() - done).min(buf.len());
            buf[..take].copy_from_slice(&data[done..done + take]);
            self.dev.write(self.cluster_lba(first), &buf)?;
            done += take;
        }
        let first = chain.first().copied().unwrap_or(0);

        match existing {
            Some(mut e) => {
                let old = e.first_cluster();
                e.set_first_cluster(first);
                e.size = data.len() as u32;
                self.store_entry(&e)?;
                if old != 0 {
                    self.free_chain(old)?;
                }
            }
            None => {
                let e = RawEntry::new(name, 0x20, first, data.len() as u32);
                if let Err(err) = self.insert_entry(dir, e) {
                    if first != 0 {
                        self.free_chain(first)?;
                    }
                    return Err(err);
                }
            }
        }
        Ok(())
    }

    /// Cria um diretório. O pai precisa existir.
    pub fn mkdir(&mut self, path: &str) -> Result<()> {
        let r = self.mkdir_inner(path);
        self.flush_fat()?;
        r
    }

    fn mkdir_inner(&mut self, path: &str) -> Result<()> {
        let (parent, leaf) = Self::split_parent(path)?;
        let name = name::to_83(leaf)?;
        let pdir = self.dir_cluster(parent)?;
        if self.find_in(pdir, &name)?.is_some() {
            return Err(Error::AlreadyExists);
        }
        let c = self.alloc_cluster()?;
        self.zero_cluster(c)?;
        let dot = RawEntry::new(*b".          ", ATTR_DIR, c, 0);
        // ".." aponta para 0 quando o pai é a raiz (convenção FAT).
        let parent_ref = if pdir == self.root { 0 } else { pdir };
        let dotdot = RawEntry::new(*b"..         ", ATTR_DIR, parent_ref, 0);
        let mut buf = vec![0u8; self.cluster_size()];
        buf[..32].copy_from_slice(&dot.encode());
        buf[32..64].copy_from_slice(&dotdot.encode());
        self.write_cluster(c, &buf)?;
        if let Err(e) = self.insert_entry(pdir, RawEntry::new(name, ATTR_DIR, c, 0)) {
            self.free_chain(c)?;
            return Err(e);
        }
        Ok(())
    }

    /// Remove um arquivo ou diretório vazio.
    pub fn remove(&mut self, path: &str) -> Result<()> {
        let r = self.remove_inner(path);
        self.flush_fat()?;
        r
    }

    fn remove_inner(&mut self, path: &str) -> Result<()> {
        let e = self.lookup(path)?.ok_or(Error::InvalidName)?; // não remove a raiz
        if e.is_dir() {
            let c = e.first_cluster_or(self.root);
            if self.entries(c)?.iter().any(|x| !x.is_dot()) {
                return Err(Error::DirectoryNotEmpty);
            }
        }
        self.delete_entry(&e)?;
        if e.first_cluster() != 0 {
            self.free_chain(e.first_cluster())?;
        }
        Ok(())
    }

    /// Clusters livres (varre a FAT inteira).
    pub fn free_clusters(&mut self) -> Result<u32> {
        let mut free = 0;
        for c in 2..self.clusters + 2 {
            if self.fat_get(c)? == 0 {
                free += 1;
            }
        }
        Ok(free)
    }
}

#[cfg(test)]
mod tests;
