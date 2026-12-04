//! Camada de blocos (C10a): uma numeração única para todos os discos.
//!
//! Índices `0..n` são os discos virtio (na ordem de `virtio::BLK`, como antes);
//! depois vêm os discos SATA (AHCI, C10a) e os namespaces NVMe (C10b). Escrita
//! só existe nos virtio — SATA e NVMe são somente leitura por construção (os
//! drivers não têm comando de escrita).

use super::{ahci, nvme, virtio};

/// De que barramento é o disco.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Bus {
    Virtio(usize),
    Sata(usize),
    Nvme(usize),
}

pub fn locate(disk: usize) -> Option<Bus> {
    let (v, s) = (virtio::disk_count(), ahci::disk_count());
    if disk < v {
        Some(Bus::Virtio(disk))
    } else if disk - v < s {
        Some(Bus::Sata(disk - v))
    } else if disk - v - s < nvme::disk_count() {
        Some(Bus::Nvme(disk - v - s))
    } else {
        None
    }
}

pub fn count() -> usize {
    virtio::disk_count() + ahci::disk_count() + nvme::disk_count()
}

pub fn sectors(disk: usize) -> Option<u64> {
    match locate(disk)? {
        Bus::Virtio(i) => virtio::disk_sectors(i),
        Bus::Sata(i) => ahci::disk_sectors(i),
        Bus::Nvme(i) => nvme::disk_sectors(i),
    }
}

pub fn read(disk: usize, lba: u64, buf: &mut [u8]) -> Result<(), ()> {
    match locate(disk).ok_or(())? {
        Bus::Virtio(i) => virtio::read_sectors(i, lba, buf),
        Bus::Sata(i) => ahci::read_sectors(i, lba, buf),
        Bus::Nvme(i) => nvme::read_sectors(i, lba, buf),
    }
}
