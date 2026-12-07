//! Gerador da `sysimg` (formato v2 assinado e disco A/B, C9; ver
//! `docs/storage.md`), do disco de rascunho e do disco de dados FAT32.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};

use crate::root;

const SECTOR: u64 = 512;
const SCRATCH_MAGIC: &[u8; 8] = b"SORASCRT";
/// Tamanho mínimo de cada slot do disco A/B.
const MIN_SLOT: u64 = 16 * 1024 * 1024;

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

/// Arquivos da imagem: `core/rootfs/` + `extra` (caminho, conteúdo),
/// ordenados por caminho.
pub fn files(extra: Vec<(String, Vec<u8>)>) -> Result<Vec<(String, Vec<u8>)>> {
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
        if path.len() > u16::MAX as usize {
            bail!("caminho longo demais: {path}");
        }
        entries.push((path, data));
    }
    entries.sort_by(|a, b| a.0.cmp(&b.0));
    Ok(entries)
}

fn parse_seed(hex: &str) -> Result<[u8; 32]> {
    let hex = hex.trim();
    if hex.len() != 64 {
        bail!("semente ed25519 precisa ter 64 dígitos hexadecimais");
    }
    let mut seed = [0u8; 32];
    for (i, b) in seed.iter_mut().enumerate() {
        *b = u8::from_str_radix(&hex[2 * i..2 * i + 2], 16).context("semente não é hexadecimal")?;
    }
    Ok(seed)
}

/// Semente que assina as imagens: `SORA_SYSIMG_SEED` (caminho de um arquivo
/// com 64 dígitos hex) ou a chave de teste do repositório (`core/keys`).
pub fn seed() -> Result<[u8; 32]> {
    let path = std::env::var_os("SORA_SYSIMG_SEED")
        .map(PathBuf::from)
        .unwrap_or_else(|| root().join("core/keys/test-sysimg.seed"));
    seed_from(&path)
}

/// Lê uma semente ed25519 (64 dígitos hex) de um arquivo.
pub fn seed_from(path: &Path) -> Result<[u8; 32]> {
    parse_seed(&std::fs::read_to_string(path).with_context(|| format!("lendo {}", path.display()))?)
}

/// Monta a imagem assinada da geração `generation` (com `/etc/generation`).
pub fn image(files: &[(String, Vec<u8>)], generation: u64, seed: &[u8; 32]) -> Vec<u8> {
    let tag = format!("{generation}\n").into_bytes();
    let mut list: Vec<(&str, &[u8])> = files
        .iter()
        .map(|(p, d)| (p.as_str(), d.as_slice()))
        .collect();
    list.push(("/etc/generation", &tag));
    list.sort_by(|a, b| a.0.cmp(b.0));
    sora_sysimg::build_image(&list, generation, seed)
}

/// Disco do sistema A/B: bloco de controle + slot A com `img` (confirmado)
/// + slot B vazio. Os slots têm pelo menos 16 MiB e o dobro da imagem.
pub fn ab_disk(out: &Path, img: &[u8], generation: u64) -> Result<()> {
    let slot_bytes = (img.len() as u64 * 2).max(MIN_SLOT).div_ceil(1024 * 1024) * 1024 * 1024;
    let slot = slot_bytes / SECTOR;
    let control = sora_sysimg::boot::Control::new(slot, generation);
    let total = (sora_sysimg::boot::FIRST_SLOT + 2 * slot) * SECTOR;
    let mut disk = vec![0u8; total as usize];
    disk[..512].copy_from_slice(&control.encode());
    let a = (control.slots[0].offset * SECTOR) as usize;
    disk[a..a + img.len()].copy_from_slice(img);
    std::fs::write(out, disk)?;
    Ok(())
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

    /// A imagem gerada passa na verificação do kernel (`sora-sysimg`) com a
    /// chave de teste, e o disco A/B sobe pelo slot A.
    #[test]
    fn image_and_ab_disk() {
        let files = files(vec![("/apps/x/y.bin".to_string(), b"extra".to_vec())]).unwrap();
        let seed = seed().unwrap();
        let img = image(&files, 7, &seed);
        let key: [u8; 32] = std::fs::read(root().join("core/keys/test-sysimg.pub"))
            .unwrap()
            .try_into()
            .unwrap();
        assert_eq!(
            sora_sysimg::public_key(&seed),
            key,
            "test-sysimg.pub bate com a semente"
        );
        let (h, entries) = sora_sysimg::verify_image(&img, &[key]).unwrap();
        assert_eq!(h.generation, 7);
        let paths: Vec<&str> = entries.iter().map(|e| e.path.as_str()).collect();
        for p in [
            "/etc/motd",
            "/etc/version",
            "/etc/generation",
            "/apps/x/y.bin",
        ] {
            assert!(paths.contains(&p), "{p}");
        }
        let out = std::env::temp_dir().join("soraos-ab-test.img");
        ab_disk(&out, &img, 7).unwrap();
        let disk = std::fs::read(&out).unwrap();
        let c = sora_sysimg::boot::Control::parse(&disk[..512])
            .unwrap()
            .unwrap();
        assert_eq!(c.choose(), Some(0));
        let a = (c.slots[0].offset * 512) as usize;
        assert!(sora_sysimg::verify_image(&disk[a..], &[key]).is_ok());
        assert!(c.slots[1].offset * 512 + c.slots[1].size * 512 == disk.len() as u64);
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
