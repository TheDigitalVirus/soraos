//! Tabelas de partição MBR e GPT (A3a): leitura e geração de imagens de teste.
//!
//! `no_std` + `alloc`: roda no kernel do Core, no `sorad`/testes e dentro dos
//! apps WASM (app `disks`). Só leitura de discos de verdade; a escrita existe
//! apenas para gerar imagens ([`conformance_image`]).

#![no_std]
#![forbid(unsafe_code)]

extern crate alloc;
#[cfg(test)]
extern crate std;

use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;
use core::fmt;

pub mod layout;

pub const SECTOR: usize = 512;

/// CRC-32 (IEEE 802.3, refletido), o usado pela GPT.
pub fn crc32(data: &[u8]) -> u32 {
    let mut crc = !0u32;
    for &b in data {
        crc ^= b as u32;
        for _ in 0..8 {
            crc = if crc & 1 != 0 {
                (crc >> 1) ^ 0xEDB8_8320
            } else {
                crc >> 1
            };
        }
    }
    !crc
}

/// GUID no formato da GPT (três primeiros campos em little-endian).
#[derive(Clone, Copy, PartialEq, Eq, Default)]
pub struct Guid(pub [u8; 16]);

impl Guid {
    /// A partir do texto canônico `XXXXXXXX-XXXX-XXXX-XXXX-XXXXXXXXXXXX`.
    pub const fn parse(s: &str) -> Guid {
        const fn hex(c: u8) -> u8 {
            match c {
                b'0'..=b'9' => c - b'0',
                b'a'..=b'f' => c - b'a' + 10,
                b'A'..=b'F' => c - b'A' + 10,
                _ => panic!("GUID inválido"),
            }
        }
        let s = s.as_bytes();
        let mut raw = [0u8; 16];
        let mut i = 0;
        let mut n = 0;
        while i < s.len() {
            if s[i] == b'-' {
                i += 1;
                continue;
            }
            raw[n] = hex(s[i]) << 4 | hex(s[i + 1]);
            n += 1;
            i += 2;
        }
        // Campos 1–3 em little-endian.
        let mut g = raw;
        g[0] = raw[3];
        g[1] = raw[2];
        g[2] = raw[1];
        g[3] = raw[0];
        g[4] = raw[5];
        g[5] = raw[4];
        g[6] = raw[7];
        g[7] = raw[6];
        Guid(g)
    }

    pub fn is_zero(&self) -> bool {
        self.0 == [0; 16]
    }
}

impl fmt::Display for Guid {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let g = &self.0;
        write!(
            f,
            "{:02X}{:02X}{:02X}{:02X}-{:02X}{:02X}-{:02X}{:02X}-{:02X}{:02X}-",
            g[3], g[2], g[1], g[0], g[5], g[4], g[7], g[6], g[8], g[9]
        )?;
        for b in &g[10..] {
            write!(f, "{b:02X}")?;
        }
        Ok(())
    }
}

impl fmt::Debug for Guid {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(self, f)
    }
}

pub const EFI_SYSTEM: Guid = Guid::parse("C12A7328-F81F-11D2-BA4B-00A0C93EC93B");
pub const MS_BASIC_DATA: Guid = Guid::parse("EBD0A0A2-B9E5-4433-87C0-68B6B72699C7");
pub const LINUX_FS: Guid = Guid::parse("0FC63DAF-8483-4772-8E79-3D69D8477DE4");
pub const LINUX_SWAP: Guid = Guid::parse("0657FD6D-A4AB-43C4-84E5-0933C84B4F4F");
pub const MS_RESERVED: Guid = Guid::parse("E3C9E316-0B5C-4DB8-817D-F92DF00215AE");
pub const WIN_RECOVERY: Guid = Guid::parse("DE94BBA4-06D1-4D40-A16A-BFD50179D6AC");

/// Nome legível de um tipo GPT conhecido.
pub fn gpt_type_name(t: &Guid) -> &'static str {
    match *t {
        EFI_SYSTEM => "EFI System",
        MS_BASIC_DATA => "Microsoft basic data",
        MS_RESERVED => "Microsoft reserved",
        WIN_RECOVERY => "Windows recovery",
        LINUX_FS => "Linux filesystem",
        LINUX_SWAP => "Linux swap",
        _ => "desconhecido",
    }
}

/// Nome legível de um tipo MBR comum.
pub fn mbr_type_name(t: u8) -> &'static str {
    match t {
        0x01 | 0x04 | 0x06 | 0x0E => "FAT12/16",
        0x07 => "NTFS/exFAT",
        0x0B | 0x0C => "FAT32",
        0x05 | 0x0F => "estendida",
        0x82 => "Linux swap",
        0x83 => "Linux",
        0xEE => "GPT protetora",
        0xEF => "EFI System",
        _ => "desconhecido",
    }
}

/// Uma partição, em setores de 512 bytes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Partition {
    pub index: u32,
    pub first_lba: u64,
    /// Inclusivo.
    pub last_lba: u64,
    pub kind: Kind,
    /// Nome (só GPT).
    pub name: String,
}

impl Partition {
    pub fn sectors(&self) -> u64 {
        self.last_lba - self.first_lba + 1
    }

    pub fn type_name(&self) -> &'static str {
        match &self.kind {
            Kind::Gpt(g) => gpt_type_name(g),
            Kind::Mbr(t) => mbr_type_name(*t),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Kind {
    Gpt(Guid),
    Mbr(u8),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Table {
    /// Sem assinatura 0x55AA no setor 0.
    None,
    Mbr(Vec<Partition>),
    Gpt {
        disk: Guid,
        partitions: Vec<Partition>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Error {
    /// O leitor de setores falhou.
    Read(String),
    /// Cabeçalho GPT com assinatura mas inválido.
    BadGpt(&'static str),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::Read(e) => write!(f, "erro de leitura: {e}"),
            Error::BadGpt(e) => write!(f, "GPT inválida: {e}"),
        }
    }
}

fn u32le(b: &[u8], i: usize) -> u32 {
    u32::from_le_bytes([b[i], b[i + 1], b[i + 2], b[i + 3]])
}

fn u64le(b: &[u8], i: usize) -> u64 {
    u64::from_le_bytes(b[i..i + 8].try_into().unwrap())
}

/// Lê a tabela de partições. `read(lba, n)` devolve `n` setores a partir de
/// `lba`; `sectors` é o tamanho do disco.
pub fn read_table(
    sectors: u64,
    mut read: impl FnMut(u64, u32) -> Result<Vec<u8>, String>,
) -> Result<Table, Error> {
    let mbr = read(0, 1).map_err(Error::Read)?;
    if mbr.len() < SECTOR || mbr[510] != 0x55 || mbr[511] != 0xAA {
        return Ok(Table::None);
    }
    let entries: Vec<(u8, u64, u64)> = (0..4)
        .map(|i| {
            let e = &mbr[446 + i * 16..446 + (i + 1) * 16];
            (e[4], u32le(e, 8) as u64, u32le(e, 12) as u64)
        })
        .collect();
    if entries.iter().any(|(t, _, _)| *t == 0xEE) && sectors > 2 {
        return read_gpt(sectors, &mut read);
    }
    let partitions = entries
        .iter()
        .enumerate()
        .filter(|(_, (t, _, n))| *t != 0 && *n != 0)
        .map(|(i, &(t, start, n))| Partition {
            index: i as u32 + 1,
            first_lba: start,
            last_lba: start + n - 1,
            kind: Kind::Mbr(t),
            name: String::new(),
        })
        .collect();
    Ok(Table::Mbr(partitions))
}

fn read_gpt(
    sectors: u64,
    read: &mut impl FnMut(u64, u32) -> Result<Vec<u8>, String>,
) -> Result<Table, Error> {
    let hdr = read(1, 1).map_err(Error::Read)?;
    if &hdr[..8] != b"EFI PART" {
        return Err(Error::BadGpt("sem assinatura no LBA 1"));
    }
    let size = u32le(&hdr, 12) as usize;
    if !(92..=SECTOR).contains(&size) {
        return Err(Error::BadGpt("tamanho do cabeçalho"));
    }
    let mut copy = hdr[..size].to_vec();
    copy[16..20].fill(0);
    if crc32(&copy) != u32le(&hdr, 16) {
        return Err(Error::BadGpt("CRC do cabeçalho"));
    }
    let mut disk = [0u8; 16];
    disk.copy_from_slice(&hdr[56..72]);
    let entries_lba = u64le(&hdr, 72);
    let count = u32le(&hdr, 80) as usize;
    let esize = u32le(&hdr, 84) as usize;
    if esize < 128 || count > 1024 || entries_lba >= sectors {
        return Err(Error::BadGpt("tabela de entradas"));
    }
    let bytes = count * esize;
    let n = bytes.div_ceil(SECTOR) as u32;
    let table = read(entries_lba, n).map_err(Error::Read)?;
    if table.len() < bytes || crc32(&table[..bytes]) != u32le(&hdr, 88) {
        return Err(Error::BadGpt("CRC das entradas"));
    }
    let mut partitions = Vec::new();
    for i in 0..count {
        let e = &table[i * esize..i * esize + 128];
        let mut t = [0u8; 16];
        t.copy_from_slice(&e[..16]);
        let kind = Guid(t);
        if kind.is_zero() {
            continue;
        }
        let units: Vec<u16> = e[56..128]
            .chunks_exact(2)
            .map(|c| u16::from_le_bytes([c[0], c[1]]))
            .take_while(|&u| u != 0)
            .collect();
        partitions.push(Partition {
            index: i as u32 + 1,
            first_lba: u64le(e, 32),
            last_lba: u64le(e, 40),
            kind: Kind::Gpt(kind),
            name: String::from_utf16_lossy(&units),
        });
    }
    Ok(Table::Gpt {
        disk: Guid(disk),
        partitions,
    })
}

/// Partição para [`build_gpt`].
pub struct NewPartition<'a> {
    pub kind: Guid,
    pub first_lba: u64,
    pub last_lba: u64,
    pub name: &'a str,
}

/// Blocos de uma GPT para gravar num disco de `sectors` setores sem montar o disco inteiro na memória.
pub struct GptBlocks {
    /// Setor 0: MBR protetora.
    pub mbr: [u8; SECTOR],
    /// Setores 1..=33: cabeçalho primário (1 setor) + 32 setores de entradas.
    pub primary: Vec<u8>,
    /// LBA onde começa o bloco reserva (entradas + cabeçalho, 33 setores, até o último setor).
    pub backup_lba: u64,
    /// Entradas (32 setores) + cabeçalho reserva (1 setor).
    pub backup: Vec<u8>,
}

/// Setores das entradas da GPT (128 entradas de 128 bytes).
const ENTRY_SECTORS: u64 = 32;
/// Primeiro setor utilizável de qualquer GPT (MBR + cabeçalho + entradas).
pub const GPT_FIRST_USABLE: u64 = 2 + ENTRY_SECTORS;

/// Monta MBR protetora + GPT primária e reserva para um disco de `sectors` setores. `parts` tem de
/// caber (`first_lba >= GPT_FIRST_USABLE`, `last_lba < sectors - 33`) e não se sobrepor; quem monta
/// é o planejador ([`layout::plan`]).
pub fn gpt_blocks(sectors: u64, disk: Guid, parts: &[NewPartition]) -> GptBlocks {
    let mut mbr = [0u8; SECTOR];
    let e = &mut mbr[446..462];
    e[4] = 0xEE;
    e[8..12].copy_from_slice(&1u32.to_le_bytes());
    e[12..16].copy_from_slice(&((sectors - 1).min(u32::MAX as u64) as u32).to_le_bytes());
    mbr[510] = 0x55;
    mbr[511] = 0xAA;

    let mut entries = vec![0u8; 128 * 128];
    for (i, p) in parts.iter().enumerate() {
        let e = &mut entries[i * 128..(i + 1) * 128];
        e[..16].copy_from_slice(&p.kind.0);
        let mut unique = disk.0;
        unique[15] = unique[15].wrapping_add(i as u8 + 1);
        e[16..32].copy_from_slice(&unique);
        e[32..40].copy_from_slice(&p.first_lba.to_le_bytes());
        e[40..48].copy_from_slice(&p.last_lba.to_le_bytes());
        for (j, u) in p.name.encode_utf16().take(36).enumerate() {
            e[56 + j * 2..58 + j * 2].copy_from_slice(&u.to_le_bytes());
        }
    }
    let entries_crc = crc32(&entries);
    let last = sectors - 1;

    let header = |current: u64, backup: u64, entries_lba: u64| {
        let mut h = vec![0u8; SECTOR];
        h[..8].copy_from_slice(b"EFI PART");
        h[8..12].copy_from_slice(&0x0001_0000u32.to_le_bytes());
        h[12..16].copy_from_slice(&92u32.to_le_bytes());
        h[24..32].copy_from_slice(&current.to_le_bytes());
        h[32..40].copy_from_slice(&backup.to_le_bytes());
        h[40..48].copy_from_slice(&GPT_FIRST_USABLE.to_le_bytes());
        h[48..56].copy_from_slice(&(sectors - 2 - ENTRY_SECTORS).to_le_bytes());
        h[56..72].copy_from_slice(&disk.0);
        h[72..80].copy_from_slice(&entries_lba.to_le_bytes());
        h[80..84].copy_from_slice(&128u32.to_le_bytes());
        h[84..88].copy_from_slice(&128u32.to_le_bytes());
        h[88..92].copy_from_slice(&entries_crc.to_le_bytes());
        let crc = crc32(&h[..92]);
        h[16..20].copy_from_slice(&crc.to_le_bytes());
        h
    };
    let mut primary = header(1, last, 2);
    primary.extend_from_slice(&entries);
    let backup_entries = last - ENTRY_SECTORS;
    let mut backup = entries;
    backup.extend_from_slice(&header(last, 1, backup_entries));
    GptBlocks { mbr, primary, backup_lba: backup_entries, backup }
}

/// Escreve MBR protetora + GPT (primária e reserva) em `img`
/// (`img.len()` múltiplo de 512). Usado para imagens de teste.
pub fn build_gpt(img: &mut [u8], disk: Guid, parts: &[NewPartition]) {
    let sectors = (img.len() / SECTOR) as u64;
    let g = gpt_blocks(sectors, disk, parts);
    // Só a tabela e a assinatura da MBR protetora: os 446 bytes de código ficam (a imagem de
    // conformance guarda ali o marcador `SORACONF`).
    img[446..SECTOR].copy_from_slice(&g.mbr[446..]);
    img[SECTOR..SECTOR + g.primary.len()].copy_from_slice(&g.primary);
    let at = g.backup_lba as usize * SECTOR;
    img[at..at + g.backup.len()].copy_from_slice(&g.backup);
}

pub const CONFORMANCE_MAGIC: &[u8; 8] = b"SORACONF";
/// Tamanho do disco de conformance: 8192 setores (4 MiB).
pub const CONFORMANCE_SECTORS: u64 = 8192;

/// Disco de conformance da A3, igual nas duas edições: `SORACONF` + GPT com
/// `SORA-EFI` (EFI System, LBA 2048–4095) e `SORA-DADOS` (Linux filesystem,
/// LBA 4096–8158). O resto é zero.
pub fn conformance_image() -> Vec<u8> {
    let mut img = vec![0u8; CONFORMANCE_SECTORS as usize * SECTOR];
    img[..8].copy_from_slice(CONFORMANCE_MAGIC);
    let disk = Guid::parse("50524153-4F43-4E4F-4600-000000000001");
    build_gpt(
        &mut img,
        disk,
        &[
            NewPartition {
                kind: EFI_SYSTEM,
                first_lba: 2048,
                last_lba: 4095,
                name: "SORA-EFI",
            },
            NewPartition {
                kind: LINUX_FS,
                first_lba: 4096,
                last_lba: CONFORMANCE_SECTORS - 34,
                name: "SORA-DADOS",
            },
        ],
    );
    img
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::string::ToString;

    fn reader(img: &[u8]) -> impl FnMut(u64, u32) -> Result<Vec<u8>, String> + '_ {
        move |lba, n| {
            let a = lba as usize * SECTOR;
            img.get(a..a + n as usize * SECTOR)
                .map(<[u8]>::to_vec)
                .ok_or_else(|| "fora".to_string())
        }
    }

    #[test]
    fn crc_known_value() {
        assert_eq!(crc32(b"123456789"), 0xCBF4_3926);
    }

    #[test]
    fn guid_roundtrip() {
        assert_eq!(
            EFI_SYSTEM.to_string(),
            "C12A7328-F81F-11D2-BA4B-00A0C93EC93B"
        );
        assert_eq!(EFI_SYSTEM.0[0], 0x28);
    }

    #[test]
    fn conformance_disk_has_two_gpt_partitions() {
        let img = conformance_image();
        let Table::Gpt { partitions, .. } = read_table(CONFORMANCE_SECTORS, reader(&img)).unwrap()
        else {
            panic!("esperava GPT");
        };
        assert_eq!(partitions.len(), 2);
        assert_eq!(partitions[0].name, "SORA-EFI");
        assert_eq!(partitions[0].type_name(), "EFI System");
        assert_eq!(
            (partitions[0].first_lba, partitions[0].sectors()),
            (2048, 2048)
        );
        assert_eq!(partitions[1].name, "SORA-DADOS");
        assert_eq!(partitions[1].last_lba, 8158);
    }

    #[test]
    fn corrupted_gpt_is_reported() {
        let mut img = conformance_image();
        img[SECTOR + 60] ^= 0xFF; // dentro do GUID do disco no cabeçalho
        assert_eq!(
            read_table(CONFORMANCE_SECTORS, reader(&img)),
            Err(Error::BadGpt("CRC do cabeçalho"))
        );
    }

    #[test]
    fn plain_mbr_and_empty_disk() {
        let mut img = vec![0u8; 64 * SECTOR];
        assert_eq!(read_table(64, reader(&img)).unwrap(), Table::None);
        img[446 + 4] = 0x0C;
        img[446 + 8..446 + 12].copy_from_slice(&8u32.to_le_bytes());
        img[446 + 12..446 + 16].copy_from_slice(&40u32.to_le_bytes());
        img[510] = 0x55;
        img[511] = 0xAA;
        let Table::Mbr(p) = read_table(64, reader(&img)).unwrap() else {
            panic!()
        };
        assert_eq!(
            (p[0].first_lba, p[0].last_lba, p[0].type_name()),
            (8, 47, "FAT32")
        );
    }

    #[test]
    fn build_gpt_keeps_the_mbr_boot_code_area() {
        let img = conformance_image();
        assert_eq!(&img[..8], CONFORMANCE_MAGIC);
        assert_eq!((img[510], img[511]), (0x55, 0xAA));
        assert_eq!(img[446 + 4], 0xEE);
    }
}
