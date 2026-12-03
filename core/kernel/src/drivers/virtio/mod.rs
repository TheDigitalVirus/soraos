//! Dispositivos virtio sobre PCI (crate `virtio-drivers`).
//!
//! Fase C3a: modo **polling** (sem interrupções). blk, net e input são
//! inicializados; gpu é só detectada (o uso vem com o compositor, C6).

mod hal;

use alloc::string::String;
use alloc::vec::Vec;

use spin::Mutex;
use virtio_drivers::device::blk::{SECTOR_SIZE, VirtIOBlk};
use virtio_drivers::device::input::VirtIOInput;
use virtio_drivers::device::net::VirtIONet;
use virtio_drivers::transport::DeviceType;
use virtio_drivers::transport::pci::bus::{Command, DeviceFunction};
use virtio_drivers::transport::pci::{PciTransport, virtio_device_type};

pub use hal::KernelHal;

use super::pci::{self, Device};
use crate::kprintln;

pub type Blk = VirtIOBlk<KernelHal, PciTransport>;
pub type Net = VirtIONet<KernelHal, PciTransport, 16>;
pub type Input = VirtIOInput<KernelHal, PciTransport>;

pub const SECTOR: usize = SECTOR_SIZE;
const NET_BUF_LEN: usize = 2048;

pub struct BlkDevice {
    pub df: DeviceFunction,
    pub dev: Blk,
    pub sectors: u64,
}

pub static BLK: Mutex<Vec<BlkDevice>> = Mutex::new(Vec::new());
pub static NET: Mutex<Option<Net>> = Mutex::new(None);
pub static INPUT: Mutex<Vec<Input>> = Mutex::new(Vec::new());

#[derive(Default, Debug)]
pub struct Summary {
    pub blk: usize,
    pub net: usize,
    pub input: usize,
    pub gpu: usize,
    pub failed: usize,
    pub mac: Option<[u8; 6]>,
    pub input_names: Vec<String>,
}

/// Lê setores do disco `disk` (índice em `BLK`).
pub fn read_sectors(disk: usize, lba: u64, buf: &mut [u8]) -> Result<(), ()> {
    let mut blk = BLK.lock();
    let d = blk.get_mut(disk).ok_or(())?;
    if lba + (buf.len() / SECTOR) as u64 > d.sectors {
        return Err(());
    }
    d.dev.read_blocks(lba as usize, buf).map_err(|_| ())
}

/// Grava setores no disco `disk`. Só use em discos autorizados
/// (ver `docs/storage.md`).
pub fn write_sectors(disk: usize, lba: u64, buf: &[u8]) -> Result<(), ()> {
    let mut blk = BLK.lock();
    let d = blk.get_mut(disk).ok_or(())?;
    if lba + (buf.len() / SECTOR) as u64 > d.sectors {
        return Err(());
    }
    d.dev.write_blocks(lba as usize, buf).map_err(|_| ())
}

pub fn disk_sectors(disk: usize) -> Option<u64> {
    BLK.lock().get(disk).map(|d| d.sectors)
}

fn transport(df: DeviceFunction) -> Option<PciTransport> {
    let mut guard = pci::PCI.lock();
    let root = guard.as_mut()?;
    // Firmware atribui as BARs, mas nem sempre liga bus master.
    let (_, cmd) = root.get_status_command(df);
    root.set_command(df, cmd | Command::MEMORY_SPACE | Command::BUS_MASTER);
    match PciTransport::new::<KernelHal, _>(root, df) {
        Ok(t) => Some(t),
        Err(e) => {
            kprintln!("[virtio] {df}: transporte falhou: {e:?}");
            None
        }
    }
}

/// Inicializa todos os dispositivos virtio encontrados no PCI.
pub fn probe(devices: &[Device]) -> Summary {
    let mut s = Summary::default();
    for d in devices {
        let Some(kind) = virtio_device_type(&d.info) else {
            continue;
        };
        match kind {
            DeviceType::Block => match transport(d.df).map(Blk::new) {
                Some(Ok(dev)) => {
                    let sectors = dev.capacity();
                    kprintln!(
                        "[virtio] {}: blk, {} setores ({} KiB)",
                        d.df,
                        sectors,
                        sectors / 2
                    );
                    BLK.lock().push(BlkDevice {
                        df: d.df,
                        dev,
                        sectors,
                    });
                    s.blk += 1;
                }
                _ => s.failed += 1,
            },
            DeviceType::Network => match transport(d.df).map(|t| Net::new(t, NET_BUF_LEN)) {
                Some(Ok(dev)) => {
                    let mac = dev.mac_address();
                    kprintln!(
                        "[virtio] {}: net, MAC {:02x}:{:02x}:{:02x}:{:02x}:{:02x}:{:02x}",
                        d.df,
                        mac[0],
                        mac[1],
                        mac[2],
                        mac[3],
                        mac[4],
                        mac[5]
                    );
                    s.mac = Some(mac);
                    *NET.lock() = Some(dev);
                    s.net += 1;
                }
                _ => s.failed += 1,
            },
            DeviceType::Input => match transport(d.df).map(Input::new) {
                Some(Ok(mut dev)) => {
                    let name = dev.name().unwrap_or_else(|_| "?".into());
                    kprintln!("[virtio] {}: input \"{name}\"", d.df);
                    s.input_names.push(name);
                    INPUT.lock().push(dev);
                    s.input += 1;
                }
                _ => s.failed += 1,
            },
            DeviceType::GPU => {
                kprintln!("[virtio] {}: gpu (detectada; uso na fase C6)", d.df);
                s.gpu += 1;
            }
            other => kprintln!("[virtio] {}: {other:?} (sem driver)", d.df),
        }
    }
    s
}
