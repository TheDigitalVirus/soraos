//! Dispositivos virtio sobre PCI (crate `virtio-drivers`).
//!
//! blk, net e input são inicializados; gpu é só detectada (uso na C6).
//! Desde a C5b, blk e net esperam por **interrupção** (INTx, ver `irq`),
//! com polling como reserva se a IRQ não chegar.

pub mod gpu3d;
mod hal;
pub mod irq;

use alloc::string::String;
use alloc::vec::Vec;
use core::sync::atomic::{AtomicUsize, Ordering};

use spin::{Mutex, MutexGuard};
use virtio_drivers::device::blk::{BlkReq, BlkResp, SECTOR_SIZE, VirtIOBlk};
use virtio_drivers::device::input::VirtIOInput;
use virtio_drivers::device::net::VirtIONet;
use virtio_drivers::device::rng::VirtIORng;
use virtio_drivers::transport::DeviceType;
use virtio_drivers::transport::pci::bus::{Command, DeviceFunction};
use virtio_drivers::transport::pci::{PciTransport, virtio_device_type};

pub use hal::KernelHal;

use super::pci::{self, Device};
use crate::{kprintln, sched};

pub type Blk = VirtIOBlk<KernelHal, PciTransport>;
pub type Net = VirtIONet<KernelHal, PciTransport, 16>;
pub type Input = VirtIOInput<KernelHal, PciTransport>;
pub type Entropy = VirtIORng<KernelHal, PciTransport>;

pub const SECTOR: usize = SECTOR_SIZE;
const NET_BUF_LEN: usize = 2048;
/// Prazo máximo de uma operação de disco (5 s).
const IO_TIMEOUT_TICKS: u64 = 500;

pub struct BlkDevice {
    pub dev: Blk,
    pub sectors: u64,
    /// Slot em `irq` (None = só polling).
    pub irq: Option<usize>,
}

pub static BLK: Mutex<Vec<BlkDevice>> = Mutex::new(Vec::new());
pub static NET: Mutex<Option<Net>> = Mutex::new(None);
pub static INPUT: Mutex<Vec<Input>> = Mutex::new(Vec::new());
static ENTROPY: Mutex<Option<Entropy>> = Mutex::new(None);
static NET_IRQ: AtomicUsize = AtomicUsize::new(usize::MAX);

#[derive(Default, Debug)]
pub struct Summary {
    pub blk: usize,
    pub net: usize,
    pub input: usize,
    pub gpu: usize,
    pub rng: usize,
    pub failed: usize,
    pub irq_lines: usize,
    pub mac: Option<[u8; 6]>,
    pub input_names: Vec<String>,
}

/// Slot de IRQ do virtio-net, se houver.
pub fn net_irq() -> Option<usize> {
    match NET_IRQ.load(Ordering::SeqCst) {
        usize::MAX => None,
        s => Some(s),
    }
}

/// Lock dos discos que **cede a CPU** em vez de girar: o dono pode estar
/// dormindo à espera de uma interrupção.
pub fn lock_blk() -> MutexGuard<'static, Vec<BlkDevice>> {
    loop {
        if let Some(g) = BLK.try_lock() {
            return g;
        }
        sched::yield_now();
    }
}

fn wait_used(dev: &mut Blk, token: u16, irq: Option<usize>) -> Result<(), ()> {
    for _ in 0..IO_TIMEOUT_TICKS {
        if dev.peek_used() == Some(token) {
            return Ok(());
        }
        irq::wait(irq, 1);
    }
    kprintln!("[virtio] blk: operação {token} não terminou em 5 s");
    Err(())
}

fn check_range(d: &BlkDevice, lba: u64, len: usize) -> Result<(), ()> {
    if !len.is_multiple_of(SECTOR) || lba + (len / SECTOR) as u64 > d.sectors {
        return Err(());
    }
    Ok(())
}

/// Lê setores do disco `disk` (índice em `BLK`). Dorme até a interrupção.
///
/// Se o dispositivo não responder no prazo, os bounce buffers da requisição
/// ficam vazados de propósito: o dispositivo ainda pode escrever neles.
pub fn read_sectors(disk: usize, lba: u64, buf: &mut [u8]) -> Result<(), ()> {
    let mut blk = lock_blk();
    let d = blk.get_mut(disk).ok_or(())?;
    check_range(d, lba, buf.len())?;
    let (mut req, mut resp) = (BlkReq::default(), BlkResp::default());
    // SAFETY: `req`, `resp` e `buf` vivem até `complete_read_blocks`; o driver
    // entrega ao dispositivo cópias (bounce buffers) via `KernelHal::share`.
    let token =
        unsafe { d.dev.read_blocks_nb(lba as usize, &mut req, buf, &mut resp) }.map_err(|_| ())?;
    wait_used(&mut d.dev, token, d.irq)?;
    // SAFETY: mesmos buffers da submissão; o token está na fila de usados.
    unsafe { d.dev.complete_read_blocks(token, &req, buf, &mut resp) }.map_err(|_| ())
}

/// Grava setores no disco `disk`. Só use em discos autorizados
/// (ver `docs/storage.md`).
pub fn write_sectors(disk: usize, lba: u64, buf: &[u8]) -> Result<(), ()> {
    let mut blk = lock_blk();
    let d = blk.get_mut(disk).ok_or(())?;
    check_range(d, lba, buf.len())?;
    let (mut req, mut resp) = (BlkReq::default(), BlkResp::default());
    // SAFETY: idem `read_sectors`.
    let token = unsafe {
        d.dev
            .write_blocks_nb(lba as usize, &mut req, buf, &mut resp)
    }
    .map_err(|_| ())?;
    wait_used(&mut d.dev, token, d.irq)?;
    // SAFETY: idem.
    unsafe { d.dev.complete_write_blocks(token, &req, buf, &mut resp) }.map_err(|_| ())
}

/// Torna duráveis as gravações já concluídas (`VIRTIO_BLK_T_FLUSH`; sem efeito se o dispositivo
/// não negociou a feature). Bloqueia até o dispositivo responder.
pub fn flush(disk: usize) -> Result<(), ()> {
    let mut blk = lock_blk();
    let d = blk.get_mut(disk).ok_or(())?;
    d.dev.flush().map_err(|_| ())
}

pub fn disk_sectors(disk: usize) -> Option<u64> {
    lock_blk().get(disk).map(|d| d.sectors)
}

pub fn disk_count() -> usize {
    lock_blk().len()
}

/// Soma das interrupções recebidas pelos discos.
pub fn blk_irq_count() -> u64 {
    lock_blk().iter().map(|d| irq::count(d.irq)).sum()
}

/// Cria o transporte PCI e registra a IRQ do dispositivo.
fn transport(df: DeviceFunction) -> Option<(PciTransport, Option<usize>)> {
    let mut guard = pci::PCI.lock();
    let root = guard.as_mut()?;
    // Firmware atribui as BARs, mas nem sempre liga bus master.
    let (_, cmd) = root.get_status_command(df);
    root.set_command(df, cmd | Command::MEMORY_SPACE | Command::BUS_MASTER);
    match PciTransport::new::<KernelHal, _>(root, df) {
        Ok(t) => Some((t, irq::register(root, df))),
        Err(e) => {
            kprintln!("[virtio] {df}: transporte falhou: {e:?}");
            None
        }
    }
}

/// Inicializa todos os dispositivos virtio encontrados no PCI e roteia as IRQs.
pub fn probe(devices: &[Device]) -> Summary {
    let mut s = Summary::default();
    for d in devices {
        let Some(kind) = virtio_device_type(&d.info) else {
            continue;
        };
        match kind {
            DeviceType::Block => match transport(d.df).map(|(t, i)| (Blk::new(t), i)) {
                Some((Ok(mut dev), irq)) => {
                    dev.enable_interrupts();
                    let sectors = dev.capacity();
                    kprintln!(
                        "[virtio] {}: blk, {} setores ({} KiB), irq {:?}",
                        d.df,
                        sectors,
                        sectors / 2,
                        irq
                    );
                    BLK.lock().push(BlkDevice { dev, sectors, irq });
                    s.blk += 1;
                }
                _ => s.failed += 1,
            },
            DeviceType::Network => {
                match transport(d.df).map(|(t, i)| (Net::new(t, NET_BUF_LEN), i)) {
                    Some((Ok(mut dev), irq)) => {
                        dev.enable_interrupts();
                        if let Some(slot) = irq {
                            NET_IRQ.store(slot, Ordering::SeqCst);
                        }
                        let mac = dev.mac_address();
                        kprintln!(
                            "[virtio] {}: net, MAC {:02x}:{:02x}:{:02x}:{:02x}:{:02x}:{:02x}, irq {:?}",
                            d.df,
                            mac[0],
                            mac[1],
                            mac[2],
                            mac[3],
                            mac[4],
                            mac[5],
                            irq
                        );
                        s.mac = Some(mac);
                        *NET.lock() = Some(dev);
                        s.net += 1;
                    }
                    _ => s.failed += 1,
                }
            }
            DeviceType::Input => match transport(d.df).map(|(t, _)| Input::new(t)) {
                // A IRQ fica registrada (o handler desarma a linha compartilhada);
                // os eventos são lidos quando `sora:input` existir.
                Some(Ok(mut dev)) => {
                    let name = dev.name().unwrap_or_else(|_| "?".into());
                    kprintln!("[virtio] {}: input \"{name}\"", d.df);
                    s.input_names.push(name);
                    INPUT.lock().push(dev);
                    s.input += 1;
                }
                _ => s.failed += 1,
            },
            DeviceType::EntropySource => match transport(d.df).map(|(t, _)| Entropy::new(t)) {
                Some(Ok(dev)) => {
                    kprintln!("[virtio] {}: rng", d.df);
                    *ENTROPY.lock() = Some(dev);
                    s.rng += 1;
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
    s.irq_lines = irq::route_all();
    // Semeia o gerador do kernel com a entropia do virtio-rng (o `RNG virtio` confere).
    let mut seed = [0u8; 32];
    if s.rng > 0 && entropy(&mut seed) {
        crate::rng::mix(&seed);
    }
    s
}

/// Pede `buf.len()` bytes ao virtio-rng. `false` se não há dispositivo ou ele falhou.
pub fn entropy(buf: &mut [u8]) -> bool {
    let mut g = ENTROPY.lock();
    let Some(dev) = g.as_mut() else {
        return false;
    };
    let mut got = 0;
    while got < buf.len() {
        match dev.request_entropy(&mut buf[got..]) {
            Ok(n) if n > 0 => got += n,
            _ => return false,
        }
    }
    true
}
