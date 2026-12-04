//! Camada de blocos (C10a): uma numeração única para todos os discos.
//!
//! Índices `0..n` são os discos virtio (na ordem de `virtio::BLK`, como antes);
//! depois vêm os discos SATA (AHCI). Escrita só existe nos virtio — os SATA
//! são somente leitura por construção (o driver AHCI não tem escrita).

use super::{ahci, virtio};

/// De que barramento é o disco.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Bus {
    Virtio(usize),
    Sata(usize),
}

pub fn locate(disk: usize) -> Option<Bus> {
    let v = virtio::disk_count();
    if disk < v {
        Some(Bus::Virtio(disk))
    } else if disk - v < ahci::disk_count() {
        Some(Bus::Sata(disk - v))
    } else {
        None
    }
}

pub fn count() -> usize {
    virtio::disk_count() + ahci::disk_count()
}

pub fn sectors(disk: usize) -> Option<u64> {
    match locate(disk)? {
        Bus::Virtio(i) => virtio::disk_sectors(i),
        Bus::Sata(i) => ahci::disk_sectors(i),
    }
}

pub fn read(disk: usize, lba: u64, buf: &mut [u8]) -> Result<(), ()> {
    match locate(disk).ok_or(())? {
        Bus::Virtio(i) => virtio::read_sectors(i, lba, buf),
        Bus::Sata(i) => ahci::read_sectors(i, lba, buf),
    }
}
