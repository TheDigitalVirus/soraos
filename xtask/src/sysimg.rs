//! Gerador da `sysimg` (formato v1, ver `docs/storage.md`), do disco de
//! rascunho e do disco de dados FAT32.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use sha2::{Digest, Sha256};

use crate::root;

const SECTOR: u64 = 512;
const MAGIC: &[u8; 8] = b"SORAIMG1";
const VERSION: u32 = 1;
const SCRATCH_MAGIC: &[u8; 8] = b"SORASCRT";

fn align(n: u64) -> u64 {
    n.div_ceil(SECTOR) * SECTOR
}

fn collect(dir: &Path, base: &Path, out: &mut Vec<(String, PathBuf)>) -> Result<()> {
    for entry in std::fs::read_dir(dir).with_context(|| format!("lendo {}", dir.display()))? {
        let path = entry?.path();
        if path.is_dir() {
            collect(&path, base, out)?;
        } else {
            let rel = path
                .strip_prefix(base)?
                .to_string_lossy()
                .replace('\\', "/");
            out.push((format!("/{rel}"), path));
        }
    }
    Ok(())
}

/// Empacota `core/rootfs/` + `extra` (caminho, conteúdo) em `out`.
/// Retorna o número de arquivos.
pub fn build(out: &Path, extra: Vec<(String, Vec<u8>)>) -> Result<usize> {
    let base = root().join("core/rootfs");
    let mut on_disk = Vec::new();
    collect(&base, &base, &mut on_disk)?;
    let mut entries: Vec<(String, Vec<u8>)> = on_disk
        .into_iter()
        .map(|(path, file)| Ok((path, std::fs::read(file)?)))
        .collect::<Result<_>>()?;
    for (path, data) in extra {
        if entries.iter().any(|(p, _)| *p == path) {
            bail!("caminho duplicado na sysimg: {path}");
        }
        entries.push((path, data));
    }
    entries.sort_by(|a, b| a.0.cmp(&b.0));
    let (files, contents): (Vec<(String, ())>, Vec<Vec<u8>>) =
        entries.into_iter().map(|(p, d)| ((p, ()), d)).unzip();

    // Índice: precisa dos offsets, que dependem do tamanho do índice.
    let index_len: u64 = files
        .iter()
        .map(|(p, _)| 2 + p.len() as u64 + 8 + 8 + 32)
        .sum();
    let index_off = SECTOR;
    let mut data_off = align(index_off + index_len);

    let mut index = Vec::with_capacity(index_len as usize);
    let mut offsets = Vec::new();
    for ((path, _), data) in files.iter().zip(&contents) {
        if path.len() > u16::MAX as usize {
            bail!("caminho longo demais: {path}");
        }
        index.extend_from_slice(&(path.len() as u16).to_le_bytes());
        index.extend_from_slice(path.as_bytes());
        index.extend_from_slice(&data_off.to_le_bytes());
        index.extend_from_slice(&(data.len() as u64).to_le_bytes());
        index.extend_from_slice(&Sha256::digest(data));
        offsets.push(data_off);
        data_off = align(data_off + data.len().max(1) as u64);
    }

    let mut header = vec![0u8; SECTOR as usize];
    header[..8].copy_from_slice(MAGIC);
    header[8..12].copy_from_slice(&VERSION.to_le_bytes());
    header[12..16].copy_from_slice(&(files.len() as u32).to_le_bytes());
    header[16..24].copy_from_slice(&index_off.to_le_bytes());
    header[24..32].copy_from_slice(&(index.len() as u64).to_le_bytes());
    header[32..64].copy_from_slice(&Sha256::digest(&index));

    let mut img = vec![0u8; data_off.max(SECTOR * 8) as usize];
    img[..SECTOR as usize].copy_from_slice(&header);
    img[index_off as usize..index_off as usize + index.len()].copy_from_slice(&index);
    for (off, data) in offsets.iter().zip(&contents) {
        img[*off as usize..*off as usize + data.len()].copy_from_slice(data);
    }
    std::fs::write(out, &img)?;
    Ok(files.len())
}

/// Cria (sempre do zero) o disco de rascunho de 1 MiB, marcado com `SORASCRT`.
pub fn scratch(out: &Path) -> Result<()> {
    let mut img = vec![0u8; 1024 * 1024];
    img[..8].copy_from_slice(SCRATCH_MAGIC);
    std::fs::write(out, img)?;
    Ok(())
}

/// Disco em arquivo para o formatador FAT32.
struct FileDisk(std::fs::File, u64);

impl sora_fat32::BlockDevice for FileDisk {
    fn read(&mut self, lba: u64, buf: &mut [u8]) -> Result<(), sora_fat32::IoError> {
        use std::io::{Read, Seek, SeekFrom};
        self.0
            .seek(SeekFrom::Start(lba * SECTOR))
            .and_then(|_| self.0.read_exact(buf))
            .map_err(|_| sora_fat32::IoError)
    }
    fn write(&mut self, lba: u64, buf: &[u8]) -> Result<(), sora_fat32::IoError> {
        use std::io::{Seek, SeekFrom, Write};
        self.0
            .seek(SeekFrom::Start(lba * SECTOR))
            .and_then(|_| self.0.write_all(buf))
            .map_err(|_| sora_fat32::IoError)
    }
    fn sectors(&self) -> u64 {
        self.1
    }
}

pub const DATA_SIZE: u64 = 64 * 1024 * 1024;
pub const DATA_LABEL: &str = "SORADATA";

/// Cria o disco de dados FAT32 (`SORADATA`) **só se ainda não existir**:
/// o conteúdo de `/data` persiste entre boots. Retorna se criou.
pub fn data(out: &Path, reset: bool) -> Result<bool> {
    if out.exists() && !reset {
        return Ok(false);
    }
    let file = std::fs::OpenOptions::new()
        .create(true)
        .truncate(true)
        .read(true)
        .write(true)
        .open(out)?;
    file.set_len(DATA_SIZE)?;
    let mut disk = FileDisk(file, DATA_SIZE / SECTOR);
    sora_fat32::format(&mut disk, DATA_LABEL, 0x5052_0001)
        .map_err(|e| anyhow::anyhow!("formatando o disco de dados: {e:?}"))?;
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn u64_at(b: &[u8], at: usize) -> u64 {
        u64::from_le_bytes(b[at..at + 8].try_into().unwrap())
    }

    /// Relê a imagem com as mesmas regras do kernel (`fs/sysimg.rs`).
    #[test]
    fn image_roundtrip() {
        let out = std::env::temp_dir().join("soraos-sysimg-test.img");
        let extra = vec![("/apps/x/y.bin".to_string(), b"extra".to_vec())];
        let n = build(&out, extra).unwrap();
        let img = std::fs::read(&out).unwrap();

        assert_eq!(&img[..8], MAGIC);
        assert_eq!(
            u32::from_le_bytes(img[12..16].try_into().unwrap()) as usize,
            n
        );
        let (off, len) = (u64_at(&img, 16) as usize, u64_at(&img, 24) as usize);
        let index = &img[off..off + len];
        assert_eq!(Sha256::digest(index).as_slice(), &img[32..64]);

        let mut at = 0;
        let mut paths = Vec::new();
        for _ in 0..n {
            let plen = u16::from_le_bytes(index[at..at + 2].try_into().unwrap()) as usize;
            let path = std::str::from_utf8(&index[at + 2..at + 2 + plen])
                .unwrap()
                .to_string();
            at += 2 + plen;
            let (doff, dlen) = (u64_at(index, at) as usize, u64_at(index, at + 8) as usize);
            assert_eq!(doff % SECTOR as usize, 0, "dados alinhados a 512");
            assert_eq!(
                Sha256::digest(&img[doff..doff + dlen]).as_slice(),
                &index[at + 16..at + 48]
            );
            at += 48;
            paths.push(path);
        }
        assert!(paths.contains(&"/etc/motd".to_string()));
        assert!(paths.contains(&"/etc/version".to_string()));
        assert!(paths.contains(&"/apps/x/y.bin".to_string()));
    }

    #[test]
    fn data_disk_is_fat32_soradata() {
        let out = std::env::temp_dir().join("soraos-data-test.img");
        assert!(data(&out, true).unwrap());
        assert!(!data(&out, false).unwrap(), "não recria disco existente");
        let file = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(&out)
            .unwrap();
        let mut fs = sora_fat32::Fat32::mount(FileDisk(file, DATA_SIZE / SECTOR)).unwrap();
        assert_eq!(fs.label(), DATA_LABEL);
        fs.write_file("/x.txt", b"ok").unwrap();
        assert_eq!(fs.read_file("/x.txt").unwrap(), b"ok");
    }
}
