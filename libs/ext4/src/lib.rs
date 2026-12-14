//! ext2/ext3/ext4 **somente leitura** para o SORAOS (A3c).
//!
//! - `no_std` + `alloc`; roda dentro de apps WASM (`rescue`), no kernel e no host.
//! - Suporta: blocos de 1–64 KiB, descritores de grupo de 32 e 64 bits
//!   (`64bit`), `flex_bg`, árvore de extents (`extents`, inclusive extents não
//!   inicializados = zeros), mapas de blocos indiretos (ext2/3, até o triplo),
//!   diretórios lineares e com htree (lidos linearmente), links simbólicos.
//! - Recusa (`Error::Unsupported`): `meta_bg`, `inline_data`, `encrypt`,
//!   `compression`, `journal_dev`. Não replay do journal: se o volume precisa
//!   de recuperação, a leitura pode ver dados um pouco antigos (`needs_recovery`).
//! - Checksums (`metadata_csum`) não são conferidos.

#![no_std]
#![forbid(unsafe_code)]

extern crate alloc;
#[cfg(test)]
extern crate std;

use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;

pub const SECTOR: usize = 512;
const ROOT_INODE: u32 = 2;
const MAGIC: u16 = 0xEF53;

const INCOMPAT_COMPRESSION: u32 = 0x1;
const INCOMPAT_FILETYPE: u32 = 0x2;
const INCOMPAT_RECOVER: u32 = 0x4;
const INCOMPAT_JOURNAL_DEV: u32 = 0x8;
const INCOMPAT_META_BG: u32 = 0x10;
const INCOMPAT_64BIT: u32 = 0x80;
const INCOMPAT_INLINE_DATA: u32 = 0x8000;
const INCOMPAT_ENCRYPT: u32 = 0x10000;

const EXTENTS_FL: u32 = 0x8_0000;
const EXTENT_MAGIC: u16 = 0xF30A;

/// Lê setores de 512 bytes de uma partição.
pub trait SectorReader {
    fn read(&mut self, lba: u64, buf: &mut [u8]) -> core::result::Result<(), IoError>;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct IoError;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Error {
    Io,
    NotExt,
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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    File,
    Dir,
    Symlink,
    Other,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub name: String,
    pub kind: Kind,
    pub size: u64,
    pub inode: u32,
}

/// Leitura little-endian; fora do buffer devolve 0 (C10f: um campo de disco
/// corrompido vira valor inválido, recusado adiante, e não pânico no kernel).
fn u16_at(b: &[u8], i: usize) -> u16 {
    i.checked_add(2)
        .and_then(|end| b.get(i..end))
        .map_or(0, |s| u16::from_le_bytes([s[0], s[1]]))
}

fn u32_at(b: &[u8], i: usize) -> u32 {
    i.checked_add(4)
        .and_then(|end| b.get(i..end))
        .map_or(0, |s| u32::from_le_bytes([s[0], s[1], s[2], s[3]]))
}

/// Inode lido do disco (só o que a leitura precisa).
#[derive(Debug, Clone)]
struct Inode {
    mode: u16,
    size: u64,
    flags: u32,
    block: [u8; 60],
}

impl Inode {
    fn kind(&self) -> Kind {
        match self.mode & 0xF000 {
            0x8000 => Kind::File,
            0x4000 => Kind::Dir,
            0xA000 => Kind::Symlink,
            _ => Kind::Other,
        }
    }
}

pub struct Ext4<D> {
    dev: D,
    block_size: usize,
    inodes_per_group: u32,
    inode_size: usize,
    desc_size: usize,
    gdt_block: u64,
    groups: u32,
    filetype: bool,
    label: String,
    needs_recovery: bool,
}

impl<D: SectorReader> Ext4<D> {
    pub fn mount(mut dev: D) -> Result<Self> {
        let mut sb = [0u8; 1024];
        dev.read(2, &mut sb)?;
        if u16_at(&sb, 56) != MAGIC {
            return Err(Error::NotExt);
        }
        let log = u32_at(&sb, 24);
        if log > 6 {
            return Err(Error::Corrupt("tamanho de bloco"));
        }
        let block_size = 1024usize << log;
        let rev = u32_at(&sb, 76);
        let incompat = if rev >= 1 { u32_at(&sb, 96) } else { 0 };
        for (flag, what) in [
            (INCOMPAT_COMPRESSION, "compressão"),
            (INCOMPAT_JOURNAL_DEV, "dispositivo de journal"),
            (INCOMPAT_META_BG, "meta_bg"),
            (INCOMPAT_INLINE_DATA, "inline_data"),
            (INCOMPAT_ENCRYPT, "criptografia"),
        ] {
            if incompat & flag != 0 {
                return Err(Error::Unsupported(what));
            }
        }
        let inode_size = if rev >= 1 {
            u16_at(&sb, 88) as usize
        } else {
            128
        };
        let desc_size = if incompat & INCOMPAT_64BIT != 0 {
            (u16_at(&sb, 254) as usize).max(32)
        } else {
            32
        };
        let blocks = u32_at(&sb, 4) as u64
            | if incompat & INCOMPAT_64BIT != 0 {
                (u32_at(&sb, 336) as u64) << 32
            } else {
                0
            };
        let first_data = u32_at(&sb, 20) as u64;
        let bpg = u32_at(&sb, 32) as u64;
        let ipg = u32_at(&sb, 40);
        if bpg == 0
            || ipg == 0
            || first_data >= blocks
            || inode_size < 128
            || !inode_size.is_power_of_two()
            || inode_size > block_size
        {
            return Err(Error::Corrupt("superbloco"));
        }
        let groups = (blocks - first_data).div_ceil(bpg) as u32;
        let label_raw = &sb[120..136];
        let end = label_raw.iter().position(|&b| b == 0).unwrap_or(16);
        Ok(Self {
            dev,
            block_size,
            inodes_per_group: ipg,
            inode_size,
            desc_size,
            gdt_block: first_data + 1,
            groups,
            filetype: incompat & INCOMPAT_FILETYPE != 0,
            label: String::from_utf8_lossy(&label_raw[..end]).into_owned(),
            needs_recovery: incompat & INCOMPAT_RECOVER != 0,
        })
    }

    pub fn label(&self) -> &str {
        &self.label
    }

    pub fn block_size(&self) -> usize {
        self.block_size
    }

    /// O volume foi desmontado sem limpar o journal (dados podem estar atrasados).
    pub fn needs_recovery(&self) -> bool {
        self.needs_recovery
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

    fn read_block(&mut self, block: u64, buf: &mut [u8]) -> Result<()> {
        self.read_bytes(block * self.block_size as u64, buf)
    }

    fn inode(&mut self, ino: u32) -> Result<Inode> {
        if ino == 0 {
            return Err(Error::Corrupt("inode 0"));
        }
        let group = (ino - 1) / self.inodes_per_group;
        let index = (ino - 1) % self.inodes_per_group;
        if group >= self.groups {
            return Err(Error::Corrupt("inode fora dos grupos"));
        }
        let mut desc = vec![0u8; self.desc_size];
        let off = self.gdt_block * self.block_size as u64 + group as u64 * self.desc_size as u64;
        self.read_bytes(off, &mut desc)?;
        let table = u32_at(&desc, 8) as u64
            | if self.desc_size >= 64 {
                (u32_at(&desc, 0x28) as u64) << 32
            } else {
                0
            };
        let mut raw = vec![0u8; 128];
        let at = table * self.block_size as u64 + index as u64 * self.inode_size as u64;
        self.read_bytes(at, &mut raw)?;
        let mut block = [0u8; 60];
        block.copy_from_slice(&raw[40..100]);
        Ok(Inode {
            mode: u16_at(&raw, 0),
            size: u32_at(&raw, 4) as u64 | (u32_at(&raw, 108) as u64) << 32,
            flags: u32_at(&raw, 32),
            block,
        })
    }

    /// Mapa (bloco lógico → bloco físico, 0 = buraco) de um inode com extents.
    fn extents(
        &mut self,
        node: &[u8],
        out: &mut Vec<(u64, u64, u32, bool)>,
        depth_left: u32,
    ) -> Result<()> {
        if u16_at(node, 0) != EXTENT_MAGIC || depth_left == 0 {
            return Err(Error::Corrupt("árvore de extents"));
        }
        let entries = u16_at(node, 2) as usize;
        let depth = u16_at(node, 6);
        if 12 + entries * 12 > node.len() {
            return Err(Error::Corrupt("árvore de extents"));
        }
        for i in 0..entries {
            let e = &node[12 + i * 12..24 + i * 12];
            if depth == 0 {
                let logical = u32_at(e, 0) as u64;
                let raw_len = u16_at(e, 4) as u32;
                let (len, uninit) = if raw_len > 32768 {
                    (raw_len - 32768, true)
                } else {
                    (raw_len, false)
                };
                let phys = (u16_at(e, 6) as u64) << 32 | u32_at(e, 8) as u64;
                out.push((logical, phys, len, uninit));
            } else {
                let leaf = (u16_at(e, 8) as u64) << 32 | u32_at(e, 4) as u64;
                let mut child = vec![0u8; self.block_size];
                self.read_block(leaf, &mut child)?;
                self.extents(&child, out, depth_left - 1)?;
            }
        }
        Ok(())
    }

    /// Blocos físicos de um mapa indireto (ext2/3), em ordem lógica.
    fn indirect(&mut self, block: u64, level: u32, out: &mut Vec<u64>, need: u64) -> Result<()> {
        if out.len() as u64 >= need {
            return Ok(());
        }
        let per = (self.block_size / 4) as u64;
        if block == 0 {
            // Buraco: todos os blocos cobertos por este ponteiro são zero.
            let span = per.pow(level);
            for _ in 0..span.min(need - out.len() as u64) {
                out.push(0);
            }
            return Ok(());
        }
        let mut buf = vec![0u8; self.block_size];
        self.read_block(block, &mut buf)?;
        for i in 0..per as usize {
            if out.len() as u64 >= need {
                break;
            }
            let b = u32_at(&buf, i * 4) as u64;
            if level == 1 {
                out.push(b);
            } else {
                self.indirect(b, level - 1, out, need)?;
            }
        }
        Ok(())
    }

    /// Conteúdo de um inode (até `max` bytes; mais que isso = `TooLarge`).
    fn data(&mut self, inode: &Inode, max: u64) -> Result<Vec<u8>> {
        if inode.size > max {
            return Err(Error::TooLarge);
        }
        let size = inode.size as usize;
        let bs = self.block_size;
        let nblocks = size.div_ceil(bs) as u64;
        let mut out = vec![0u8; size];
        let mut place = |this: &mut Self, logical: u64, phys: u64| -> Result<()> {
            let a = logical as usize * bs;
            if phys == 0 || a >= size {
                return Ok(());
            }
            let b = (a + bs).min(size);
            let mut blk = vec![0u8; bs];
            this.read_block(phys, &mut blk)?;
            out[a..b].copy_from_slice(&blk[..b - a]);
            Ok(())
        };
        if inode.flags & EXTENTS_FL != 0 {
            let mut ext = Vec::new();
            self.extents(&inode.block, &mut ext, 8)?;
            for (logical, phys, len, uninit) in ext {
                if uninit {
                    continue; // não inicializado = zeros
                }
                for k in 0..len as u64 {
                    if logical + k >= nblocks {
                        break;
                    }
                    place(self, logical + k, phys + k)?;
                }
            }
        } else {
            let mut blocks: Vec<u64> = (0..12)
                .map(|i| u32_at(&inode.block, i * 4) as u64)
                .collect();
            blocks.truncate(nblocks.min(12) as usize);
            for (level, slot) in [(1u32, 12usize), (2, 13), (3, 14)] {
                if (blocks.len() as u64) < nblocks {
                    let b = u32_at(&inode.block, slot * 4) as u64;
                    self.indirect(b, level, &mut blocks, nblocks)?;
                }
            }
            for (logical, phys) in blocks.into_iter().enumerate() {
                place(self, logical as u64, phys)?;
            }
        }
        Ok(out)
    }

    fn dir_entries(&mut self, inode: &Inode) -> Result<Vec<(String, u32, u8)>> {
        let data = self.data(inode, 64 * 1024 * 1024)?;
        let mut out = Vec::new();
        for block in data.chunks(self.block_size) {
            let mut i = 0;
            while i + 8 <= block.len() {
                let ino = u32_at(block, i);
                let rec_len = u16_at(block, i + 4) as usize;
                if rec_len < 8 || i + rec_len > block.len() {
                    break;
                }
                let (name_len, ftype) = if self.filetype {
                    (block[i + 6] as usize, block[i + 7])
                } else {
                    (u16_at(block, i + 6) as usize, 0)
                };
                if ino != 0 && name_len > 0 && i + 8 + name_len <= block.len() {
                    let name =
                        String::from_utf8_lossy(&block[i + 8..i + 8 + name_len]).into_owned();
                    if name != "." && name != ".." {
                        out.push((name, ino, ftype));
                    }
                }
                i += rec_len;
            }
        }
        Ok(out)
    }

    fn lookup(&mut self, path: &str) -> Result<(u32, Inode)> {
        let mut ino = ROOT_INODE;
        let mut node = self.inode(ino)?;
        for comp in path.split('/').filter(|c| !c.is_empty()) {
            if node.kind() != Kind::Dir {
                return Err(Error::NotADirectory);
            }
            let found = self
                .dir_entries(&node)?
                .into_iter()
                .find(|(n, _, _)| n == comp)
                .ok_or(Error::NotFound)?;
            ino = found.1;
            node = self.inode(ino)?;
        }
        Ok((ino, node))
    }

    /// Conteúdo de uma pasta (sem `.`/`..`), em ordem alfabética.
    pub fn list(&mut self, path: &str) -> Result<Vec<Entry>> {
        let (_, dir) = self.lookup(path)?;
        if dir.kind() != Kind::Dir {
            return Err(Error::NotADirectory);
        }
        let mut out = Vec::new();
        for (name, ino, _) in self.dir_entries(&dir)? {
            let node = self.inode(ino)?;
            out.push(Entry {
                name,
                kind: node.kind(),
                size: if node.kind() == Kind::Dir {
                    0
                } else {
                    node.size
                },
                inode: ino,
            });
        }
        out.sort_by(|a, b| a.name.cmp(&b.name));
        Ok(out)
    }

    /// Lê um arquivo inteiro (até `max` bytes).
    pub fn read_file(&mut self, path: &str, max: u64) -> Result<Vec<u8>> {
        let (_, node) = self.lookup(path)?;
        match node.kind() {
            Kind::Dir => Err(Error::IsADirectory),
            _ => self.data(&node, max),
        }
    }

    /// Destino de um link simbólico.
    pub fn read_link(&mut self, path: &str) -> Result<String> {
        let (_, node) = self.lookup(path)?;
        if node.kind() != Kind::Symlink {
            return Err(Error::NotFound);
        }
        // Link "rápido": destino guardado no próprio inode.
        let bytes = if node.size < 60 && node.flags & EXTENTS_FL == 0 {
            node.block[..node.size as usize].to_vec()
        } else {
            self.data(&node, 4096)?
        };
        Ok(String::from_utf8_lossy(&bytes).into_owned())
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

    fn fixture(gz: &[u8]) -> Img {
        let mut out = Vec::new();
        flate2::read::GzDecoder::new(gz)
            .read_to_end(&mut out)
            .unwrap();
        Img(out)
    }

    fn big() -> Vec<u8> {
        (0..300_000).map(|i| (i % 251) as u8).collect()
    }

    #[test]
    fn ext4_modern_fixture() {
        let mut fs = Ext4::mount(fixture(include_bytes!("../fixtures/ext4.img.gz"))).unwrap();
        assert_eq!(fs.label(), "SORAEXT4");
        assert_eq!(fs.block_size(), 4096);
        let root: Vec<_> = fs
            .list("/")
            .unwrap()
            .into_iter()
            .map(|e| (e.name, e.kind))
            .collect();
        for want in [
            ("Documentos Importantes".into(), Kind::Dir),
            ("dados".into(), Kind::Dir),
            ("leiame.txt".into(), Kind::File),
            ("link".into(), Kind::Symlink),
            ("muitos".into(), Kind::Dir),
        ] {
            assert!(root.contains(&want), "{want:?} em {root:?}");
        }
        assert_eq!(
            fs.read_file("/leiame.txt", 1 << 20).unwrap(),
            b"disco ext4 de teste do SORAOS\n"
        );
        assert_eq!(
            fs.read_file("/Documentos Importantes/nota.txt", 1 << 20)
                .unwrap(),
            b"ola do ext4\n"
        );
        assert_eq!(fs.read_file("/dados/grande.bin", 1 << 20).unwrap(), big());
        let many = fs.list("/muitos").unwrap();
        assert_eq!(many.len(), 300);
        assert_eq!(many[123].name, "arq123.txt");
        assert_eq!(
            fs.read_file("/muitos/arq299.txt", 100).unwrap(),
            b"arquivo 299\n"
        );
        assert_eq!(fs.read_link("/link").unwrap(), "leiame.txt");
        assert_eq!(fs.read_file("/nada", 10), Err(Error::NotFound));
        assert_eq!(fs.read_file("/dados", 10), Err(Error::IsADirectory));
        assert_eq!(
            fs.read_file("/dados/grande.bin", 1000),
            Err(Error::TooLarge)
        );
    }

    #[test]
    fn ext2_indirect_blocks() {
        let mut fs = Ext4::mount(fixture(include_bytes!("../fixtures/ext2.img.gz"))).unwrap();
        assert_eq!((fs.label(), fs.block_size()), ("SORAEXT2", 1024));
        // 300000 B em blocos de 1 KiB = 293 blocos: direto + indireto simples + duplo.
        assert_eq!(fs.read_file("/grande.bin", 1 << 20).unwrap(), big());
        assert_eq!(
            fs.read_file("/leiame.txt", 100).unwrap(),
            b"disco ext2 de teste do SORAOS\n"
        );
    }

    #[test]
    fn rejects_non_ext() {
        assert_eq!(Ext4::mount(Img(vec![0u8; 4096])).err(), Some(Error::NotExt));
    }
}
