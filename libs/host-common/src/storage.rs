//! Regras de `sora:app/storage` (A3a), iguais nas duas edições.
//!
//! Setores de 512 bytes, no máximo 256 por chamada. Leitura com a capability `storage`;
//! escrita (I5c) também exige `disk-write` e só vale em discos não protegidos.
//! Core: os discos virtio; Linux: imagens passadas com `--disk` (leitura) ou `--disk-rw`.

use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

pub const SECTOR: u64 = 512;
pub const MAX_READ: u32 = 256;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiskInfo {
    pub id: u32,
    pub name: String,
    pub sectors: u64,
    pub read_only: bool,
}

pub fn no_disk(id: u32) -> String {
    format!("disco não existe: {id}")
}

/// Confere um pedido de leitura.
pub fn check_read(sectors: u64, lba: u64, count: u32) -> Result<(), String> {
    if count == 0 || count > MAX_READ {
        return Err(format!("quantidade inválida: {count}"));
    }
    if lba
        .checked_add(count as u64)
        .is_none_or(|end| end > sectors)
    {
        return Err(format!("fora do disco: lba {lba}"));
    }
    Ok(())
}

/// Erro de uma escrita em disco que o sistema protege (de boot, em uso, sem driver de escrita).
pub const PROTECTED: &str = "disco protegido contra escrita";

/// Confere um pedido de escrita de `len` bytes a partir de `lba`.
pub fn check_write(sectors: u64, lba: u64, len: usize) -> Result<(), String> {
    if len == 0 || !len.is_multiple_of(SECTOR as usize) {
        return Err(format!("tamanho inválido: {len}"));
    }
    let count = len as u64 / SECTOR;
    if count > MAX_READ as u64 {
        return Err(format!("quantidade inválida: {count}"));
    }
    check_read(sectors, lba, count as u32)
}

/// Lista no fio (kernel ↔ runtime): `u32 id, u64 setores, u8 ro, u16 len, nome`.
pub fn encode_disks(disks: &[DiskInfo]) -> Vec<u8> {
    let mut out = Vec::new();
    for d in disks {
        out.extend_from_slice(&d.id.to_le_bytes());
        out.extend_from_slice(&d.sectors.to_le_bytes());
        out.push(u8::from(d.read_only));
        out.extend_from_slice(&(d.name.len() as u16).to_le_bytes());
        out.extend_from_slice(d.name.as_bytes());
    }
    out
}

pub fn decode_disks(mut b: &[u8]) -> Option<Vec<DiskInfo>> {
    let mut out = Vec::new();
    while !b.is_empty() {
        let id = u32::from_le_bytes(b.get(..4)?.try_into().ok()?);
        let sectors = u64::from_le_bytes(b.get(4..12)?.try_into().ok()?);
        let read_only = *b.get(12)? != 0;
        let n = u16::from_le_bytes(b.get(13..15)?.try_into().ok()?) as usize;
        let name = String::from(core::str::from_utf8(b.get(15..15 + n)?).ok()?);
        out.push(DiskInfo {
            id,
            name,
            sectors,
            read_only,
        });
        b = &b[15 + n..];
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::vec;

    #[test]
    fn read_checks_and_wire() {
        assert_eq!(check_read(100, 99, 1), Ok(()));
        assert_eq!(
            check_read(100, 100, 1).unwrap_err(),
            "fora do disco: lba 100"
        );
        assert_eq!(check_read(100, 0, 0).unwrap_err(), "quantidade inválida: 0");
        assert_eq!(
            check_read(1000, 0, 257).unwrap_err(),
            "quantidade inválida: 257"
        );
        let d = vec![DiskInfo {
            id: 3,
            name: "conf".into(),
            sectors: 8192,
            read_only: true,
        }];
        assert_eq!(decode_disks(&encode_disks(&d)).unwrap(), d);
    }
}

#[cfg(test)]
mod write_tests {
    use super::*;

    #[test]
    fn write_checks() {
        assert_eq!(check_write(100, 0, 512), Ok(()));
        assert_eq!(check_write(100, 98, 1024), Ok(()));
        assert_eq!(check_write(100, 99, 1024), Err("fora do disco: lba 99".into()));
        assert_eq!(check_write(100, 0, 0), Err("tamanho inválido: 0".into()));
        assert_eq!(check_write(100, 0, 100), Err("tamanho inválido: 100".into()));
        assert_eq!(check_write(100_000, 0, 257 * 512), Err("quantidade inválida: 257".into()));
        assert_eq!(check_write(u64::MAX, u64::MAX, 512), Err(format!("fora do disco: lba {}", u64::MAX)));
    }
}
