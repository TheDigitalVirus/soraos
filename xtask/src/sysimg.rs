//! Gerador da `sysimg` (formato v1, ver `docs/storage.md`) e do disco de rascunho.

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
            let rel = path.strip_prefix(base)?.to_string_lossy().replace('\\', "/");
            out.push((format!("/{rel}"), path));
        }
    }
    Ok(())
}

/// Empacota `core/rootfs/` em `out`. Retorna o número de arquivos.
pub fn build(out: &Path) -> Result<usize> {
    let base = root().join("core/rootfs");
    let mut files = Vec::new();
    collect(&base, &base, &mut files)?;
    files.sort();

    let contents: Vec<Vec<u8>> = files
        .iter()
        .map(|(_, p)| std::fs::read(p))
        .collect::<std::io::Result<_>>()?;

    // Índice: precisa dos offsets, que dependem do tamanho do índice.
    let index_len: u64 = files.iter().map(|(p, _)| 2 + p.len() as u64 + 8 + 8 + 32).sum();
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
        let n = build(&out).unwrap();
        let img = std::fs::read(&out).unwrap();

        assert_eq!(&img[..8], MAGIC);
        assert_eq!(u32::from_le_bytes(img[12..16].try_into().unwrap()) as usize, n);
        let (off, len) = (u64_at(&img, 16) as usize, u64_at(&img, 24) as usize);
        let index = &img[off..off + len];
        assert_eq!(Sha256::digest(index).as_slice(), &img[32..64]);

        let mut at = 0;
        let mut paths = Vec::new();
        for _ in 0..n {
            let plen = u16::from_le_bytes(index[at..at + 2].try_into().unwrap()) as usize;
            let path = std::str::from_utf8(&index[at + 2..at + 2 + plen]).unwrap().to_string();
            at += 2 + plen;
            let (doff, dlen) = (u64_at(index, at) as usize, u64_at(index, at + 8) as usize);
            assert_eq!(doff % SECTOR as usize, 0, "dados alinhados a 512");
            assert_eq!(Sha256::digest(&img[doff..doff + dlen]).as_slice(), &index[at + 16..at + 48]);
            at += 48;
            paths.push(path);
        }
        assert!(paths.contains(&"/etc/motd".to_string()));
        assert!(paths.contains(&"/etc/version".to_string()));
    }
}
