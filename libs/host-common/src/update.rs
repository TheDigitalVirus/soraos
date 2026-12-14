//! `sora:app/update` (C9b): estado do boot A/B e instalação de uma
//! atualização baixada por `http://`. Só existe no Core; a Linux Edition
//! responde com [`not_available`].
//!
//! Formato no fio (kernel → runtime de ring 3), little-endian:
//! - estado: `u8 slot (0 = A, 1 = B, 255 = ramdisk), u64 geração, u8 caiu
//!   para o reserva, u64 geração à espera (0 = nenhuma)` — 18 bytes;
//! - instalada: `u8 slot, u64 geração, u32 arquivos` — 13 bytes.

use alloc::string::String;
use alloc::vec::Vec;

/// `slot` de um sistema que subiu do ramdisk (sem disco A/B).
pub const RAMDISK: u8 = 255;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BootStatus {
    pub slot: u8,
    pub generation: u64,
    pub fell_back: bool,
    /// Geração gravada à espera do próximo boot (0 = nenhuma).
    pub staged: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Installed {
    pub slot: u8,
    pub generation: u64,
    pub files: u32,
}

/// Nome do slot na interface: `"A"`, `"B"` ou `"ramdisk"`.
pub fn slot_name(slot: u8) -> &'static str {
    match slot {
        0 => "A",
        1 => "B",
        _ => "ramdisk",
    }
}

pub fn not_available() -> String {
    "atualização do sistema só existe no SORAOS Core".into()
}

pub fn encode_status(s: &BootStatus) -> Vec<u8> {
    let mut b = Vec::with_capacity(18);
    b.push(s.slot);
    b.extend_from_slice(&s.generation.to_le_bytes());
    b.push(u8::from(s.fell_back));
    b.extend_from_slice(&s.staged.to_le_bytes());
    b
}

pub fn decode_status(b: &[u8]) -> Option<BootStatus> {
    if b.len() != 18 {
        return None;
    }
    Some(BootStatus {
        slot: b[0],
        generation: u64::from_le_bytes(b[1..9].try_into().ok()?),
        fell_back: b[9] != 0,
        staged: u64::from_le_bytes(b[10..18].try_into().ok()?),
    })
}

pub fn encode_installed(i: &Installed) -> Vec<u8> {
    let mut b = Vec::with_capacity(13);
    b.push(i.slot);
    b.extend_from_slice(&i.generation.to_le_bytes());
    b.extend_from_slice(&i.files.to_le_bytes());
    b
}

pub fn decode_installed(b: &[u8]) -> Option<Installed> {
    if b.len() != 13 {
        return None;
    }
    Some(Installed {
        slot: b[0],
        generation: u64::from_le_bytes(b[1..9].try_into().ok()?),
        files: u32::from_le_bytes(b[9..13].try_into().ok()?),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wire() {
        let s = BootStatus {
            slot: 1,
            generation: 7,
            fell_back: true,
            staged: 9,
        };
        assert_eq!(decode_status(&encode_status(&s)), Some(s));
        assert_eq!(decode_status(&[0; 17]), None);
        let i = Installed {
            slot: 0,
            generation: 4,
            files: 61,
        };
        assert_eq!(decode_installed(&encode_installed(&i)), Some(i));
        assert_eq!(decode_installed(&[]), None);
        assert_eq!(slot_name(0), "A");
        assert_eq!(slot_name(RAMDISK), "ramdisk");
    }
}
