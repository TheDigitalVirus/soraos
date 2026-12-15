//! Camada de blocos (C10a): uma numeração única para todos os discos.
//!
//! Índices `0..n` são os discos virtio (na ordem de `virtio::BLK`, como antes);
//! depois vêm os discos SATA (AHCI, C10a), os namespaces NVMe (C10b) e os
//! pendrives USB (C10c-2). Escrita existe em virtio, SATA e NVMe (I5d); o USB segue somente
//! leitura. Quem pode escrever em qual disco é decidido em `storage.rs`, não aqui.

use super::{ahci, nvme, virtio, xhci};

/// De que barramento é o disco.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Bus {
    Virtio(usize),
    Sata(usize),
    Nvme(usize),
    Usb(usize),
}

pub fn locate(disk: usize) -> Option<Bus> {
    let (v, s, n) = (virtio::disk_count(), ahci::disk_count(), nvme::disk_count());
    if disk < v {
        Some(Bus::Virtio(disk))
    } else if disk - v < s {
        Some(Bus::Sata(disk - v))
    } else if disk - v - s < n {
        Some(Bus::Nvme(disk - v - s))
    } else if disk - v - s - n < xhci::disk_count() {
        Some(Bus::Usb(disk - v - s - n))
    } else {
        None
    }
}

pub fn count() -> usize {
    virtio::disk_count() + ahci::disk_count() + nvme::disk_count() + xhci::disk_count()
}

pub fn sectors(disk: usize) -> Option<u64> {
    match locate(disk)? {
        Bus::Virtio(i) => virtio::disk_sectors(i),
        Bus::Sata(i) => ahci::disk_sectors(i),
        Bus::Nvme(i) => nvme::disk_sectors(i),
        Bus::Usb(i) => xhci::disk_sectors(i),
    }
}

pub fn read(disk: usize, lba: u64, buf: &mut [u8]) -> Result<(), ()> {
    match locate(disk).ok_or(())? {
        Bus::Virtio(i) => virtio::read_sectors(i, lba, buf),
        Bus::Sata(i) => ahci::read_sectors(i, lba, buf),
        Bus::Nvme(i) => nvme::read_sectors(i, lba, buf),
        Bus::Usb(i) => xhci::read_sectors(i, lba, buf),
    }
}

/// Grava setores e só volta com o dado durável (flush). Virtio, SATA e NVMe; USB não.
pub fn write(disk: usize, lba: u64, buf: &[u8]) -> Result<(), ()> {
    match locate(disk).ok_or(())? {
        Bus::Virtio(i) => {
            virtio::write_sectors(i, lba, buf)?;
            virtio::flush(i)
        }
        Bus::Sata(i) => ahci::write_sectors(i, lba, buf),
        Bus::Nvme(i) => nvme::write_sectors(i, lba, buf),
        Bus::Usb(_) => Err(()),
    }
}
