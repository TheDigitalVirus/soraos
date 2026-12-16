//! `sora:app/storage` (A3a) no Core: leitura **somente** dos discos virtio e
//! SATA (C10a), NVMe (C10b) e USB (C10c-2), pela camada `drivers::block`.
//!
//! **Escrita (I5c, I5d)** em virtio, SATA e NVMe, só em discos que o sistema não usa:
//! `scratch` e discos sem marcador (`vdN`, `sdN`, `nvN`, onde o instalador grava). Ficam
//! protegidos: o disco A/B (`sys`), a atualização à espera (`upd`), os dados (`data`), os discos
//! de teste, **todo USB** (o pendrive de boot é USB) e todo disco que já tem o layout SORAOS
//! (uma partição `SORA-*` ou `SORABOOT` na GPT: pode ser o disco do qual o sistema bootou).
//! Exceção: um disco "reivindicado" nesta execução — o primeiro `write` bem-sucedido num disco
//! sem layout o reivindica, para o instalador poder gravar a GPT e depois o conteúdo.
//! A reivindicação some ao desligar: depois do reboot o disco instalado é protegido.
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
        // sora-fs (F1): assinatura do superbloco no setor 0.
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

/// A partição de `role` na GPT do disco `i` (nome e GUID de tipo certos), se houver.
pub fn partition(i: usize, role: sora_parts::layout::Role) -> Option<sora_parts::layout::Planned> {
    use sora_parts::{Table, layout, read_table};
    let sectors = block::sectors(i)?;
    match read_table(sectors, |lba, n| read(i as u32, lba, n)).ok()? {
        Table::Gpt { partitions, .. } => layout::find_role(&partitions, role),
        _ => None,
    }
}

/// Discos reivindicados nesta execução (ver o topo do arquivo).
static CLAIMED: spin::Mutex<Vec<usize>> = spin::Mutex::new(Vec::new());

/// O disco `i` tem o layout SORAOS (partição `SORA-*` ou `SORABOOT` na GPT)?
pub fn has_sora_layout(i: usize) -> bool {
    use sora_parts::{Table, read_table};
    let Some(sectors) = block::sectors(i) else {
        return false;
    };
    match read_table(sectors, |lba, n| read(i as u32, lba, n)) {
        Ok(Table::Gpt { partitions, .. }) => partitions
            .iter()
            .any(|p| p.name.starts_with("SORA-") || p.name == "SORABOOT"),
        _ => false,
    }
}

/// Pelas regras do disco (barramento, nome), ignorando o layout e a reivindicação.
fn base_writable(i: usize) -> bool {
    match block::locate(i) {
        Some(Bus::Virtio(_)) => {
            let n = name(i);
            n == "scratch" || n.starts_with("vd")
        }
        Some(Bus::Sata(_)) | Some(Bus::Nvme(_)) => {
            let n = name(i);
            n.starts_with("sd") || n.starts_with("nv")
        }
        _ => false,
    }
}

/// O disco `i` aceita escrita de apps agora?
pub fn writable(i: usize) -> bool {
    base_writable(i) && (CLAIMED.lock().contains(&i) || !has_sora_layout(i))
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
    {
        let mut claimed = CLAIMED.lock();
        if !claimed.contains(&(disk as usize)) {
            claimed.push(disk as usize);
        }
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
