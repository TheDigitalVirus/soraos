//! `sora:app/storage` (A3a) no Core: leitura **somente** dos discos virtio e
//! SATA (C10a), NVMe (C10b) e USB (C10c-2), pela camada `drivers::block`.
//!
//! **Escrita (I5c)** só nos virtio e só em discos que o sistema não usa: `scratch` e discos sem
//! marcador (`vdN`, onde o instalador grava). Ficam protegidos o disco A/B (`sys`), a atualização
//! à espera (`upd`), os dados (`data`), os de teste e **todo** SATA, NVMe e USB (o pendrive de boot é
//! USB e ainda não há como saber qual disco é o de boot; I5d troca isso por identidade).
//!
//! Nomes pelos marcadores conhecidos no setor 0: `sys` (sysimg), `scratch`
//! (`SORASCRT`), `data` (FAT32 `SORADATA`), `conf` (disco de conformance,
//! `SORACONF`), `resc` (disco de resgate de teste, `SORARESC`), `usb` (pendrive
//! de teste, `SORAUSB0`); os demais são
//! `vdN` (virtio), `sdN` (SATA), `nvN` (NVMe) ou `ubN` (USB).

use alloc::format;
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;

use sora_host_common::storage::{DiskInfo, PROTECTED, SECTOR, check_read, check_write, no_disk};

use crate::drivers::block::{self, Bus};

/// Setores por requisição ao dispositivo (limita os bounce buffers).
const CHUNK: u32 = 64;

fn name(i: usize) -> String {
    let mut s0 = [0u8; SECTOR as usize];
    if block::read(i, 0, &mut s0).is_ok() {
        // Disco do sistema A/B (C9) e uma atualização à espera (sysimg solta).
        if &s0[..8] == sora_sysimg::boot::MAGIC {
            return "sys".into();
        }
        if &s0[..8] == crate::fs::sysimg::MAGIC {
            return "upd".into();
        }
        if &s0[..8] == b"SORASCRT" {
            return "scratch".into();
        }
        if &s0[..8] == sora_parts::CONFORMANCE_MAGIC {
            return "conf".into();
        }
        if &s0[..8] == sora_fat32::testimg::MAGIC {
            return "resc".into();
        }
        if &s0[..8] == b"SORAUSB0" {
            return "usb".into();
        }
        // vibe-fs (F1): assinatura do superbloco no setor 0.
        if &s0[..8] == b"VIBEFS\0\x01" {
            return "data".into();
        }
        // FAT32: rótulo do volume no offset 71.
        if &s0[71..79] == b"SORADATA" {
            return "data".into();
        }
    }
    match block::locate(i) {
        Some(Bus::Sata(n)) => format!("sd{n}"),
        Some(Bus::Nvme(n)) => format!("nv{n}"),
        Some(Bus::Usb(n)) => format!("ub{n}"),
        _ => format!("vd{i}"),
    }
}

/// O disco `i` aceita escrita de apps? (`vdN` e `scratch` em virtio, ver o topo do arquivo.)
pub fn writable(i: usize) -> bool {
    matches!(block::locate(i), Some(Bus::Virtio(_))) && {
        let n = name(i);
        n == "scratch" || n.starts_with("vd")
    }
}

pub fn disks() -> Vec<DiskInfo> {
    (0..block::count())
        .filter_map(|i| {
            Some(DiskInfo {
                id: i as u32,
                name: name(i),
                sectors: block::sectors(i)?,
                read_only: !writable(i),
            })
        })
        .collect()
}

pub fn read(disk: u32, lba: u64, count: u32) -> Result<Vec<u8>, String> {
    let sectors = block::sectors(disk as usize).ok_or_else(|| no_disk(disk))?;
    check_read(sectors, lba, count)?;
    let mut buf = vec![0u8; count as usize * SECTOR as usize];
    let mut done = 0u32;
    while done < count {
        let n = (count - done).min(CHUNK);
        let a = done as usize * SECTOR as usize;
        let b = a + n as usize * SECTOR as usize;
        block::read(disk as usize, lba + done as u64, &mut buf[a..b])
            .map_err(|()| format!("erro de leitura no disco {disk}"))?;
        done += n;
    }
    Ok(buf)
}

/// Grava `data` (setores inteiros) em `disk`; recusa discos protegidos antes de qualquer E/S.
pub fn write(disk: u32, lba: u64, data: &[u8]) -> Result<(), String> {
    let sectors = block::sectors(disk as usize).ok_or_else(|| no_disk(disk))?;
    check_write(sectors, lba, data.len())?;
    if !writable(disk as usize) {
        return Err(PROTECTED.into());
    }
    let step = CHUNK as usize * SECTOR as usize;
    let mut at = lba;
    for part in data.chunks(step) {
        block::write(disk as usize, at, part)
            .map_err(|()| format!("erro de escrita no disco {disk}"))?;
        at += (part.len() as u64) / SECTOR;
    }
    Ok(())
}
