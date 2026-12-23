//! AHCI: the SATA disks of every controller on the PCI bus, as block devices `sda`, `sdb`, ...
//! in port order.
//!
//! One command at a time per disk (callers queue on a mutex; disks do not wait for each
//! other), read, written and flushed with the 48-bit DMA commands, straight to and from the
//! caller's buffer: up to 128 KiB in a scatter list. A buffer at an odd address, which the
//! list cannot describe, goes through a bounce buffer. Completions arrive by MSI-X or MSI,
//! or by the shared INTx line where the platform routes one.
//!
//! A command the disk refuses fails and the port is restarted. One that does not complete
//! takes the disk out of service; the port is stopped first (or else the whole controller's
//! bus mastering), so the device cannot write into a buffer that was given back.
//!
//! These are a machine's own disks: a blank one is not formatted unless `data=` names it
//! ([`BlockDevice::may_format`]).
//!
//! Not done: command queuing (NCQ), optical drives, port multipliers, hot-plug, power
//! management, disks without 48-bit addresses.

use alloc::boxed::Box;
use alloc::string::String;
use alloc::sync::Arc;
use alloc::vec::Vec;
use core::sync::atomic::{AtomicBool, Ordering};
use core::time::Duration;

use crate::arch::cpu;
use crate::drivers::block::{self, BlockDevice, BlockError};
use crate::drivers::pci::{self, PciDevice};
use crate::drivers::virtio::dma::DmaBuf;
use crate::mm::{PAGE_SIZE, mmio::MmioRegion};
use crate::sync::{Mutex, SpinLock, WaitQueue};
use crate::time::Instant;
use crate::{info, platform, sched, warn};

/// Mass storage, SATA, AHCI.
pub const CLASS: u32 = 0x01_06_01;
/// The BAR with the registers.
const ABAR: usize = 5;

// Controller registers.
const CAP: usize = 0x00;
const GHC: usize = 0x04;
const IS: usize = 0x08;
const PI: usize = 0x0c;
const CAP2: usize = 0x24;
const BOHC: usize = 0x28;

const CAP_SSS: u32 = 1 << 27;
const CAP_S64A: u32 = 1 << 31;
const GHC_HR: u32 = 1;
const GHC_IE: u32 = 1 << 1;
const GHC_AE: u32 = 1 << 31;
const CAP2_BOH: u32 = 1;
const BOHC_BOS: u32 = 1;
const BOHC_OOS: u32 = 1 << 1;

// Port registers, at PORTS + PORT_SIZE * n.
const PORTS: usize = 0x100;
const PORT_SIZE: usize = 0x80;
const PX_CLB: usize = 0x00;
const PX_FB: usize = 0x08;
const PX_IS: usize = 0x10;
const PX_IE: usize = 0x14;
const PX_CMD: usize = 0x18;
const PX_TFD: usize = 0x20;
const PX_SIG: usize = 0x24;
const PX_SSTS: usize = 0x28;
const PX_SCTL: usize = 0x2c;
const PX_SERR: usize = 0x30;
const PX_CI: usize = 0x38;

const CMD_ST: u32 = 1;
const CMD_SUD: u32 = 1 << 1;
const CMD_FRE: u32 = 1 << 4;
const CMD_FR: u32 = 1 << 14;
const CMD_CR: u32 = 1 << 15;
const TFD_ERR: u32 = 1;
const TFD_DRQ: u32 = 1 << 3;
const TFD_BSY: u32 = 1 << 7;
/// Device-to-host register FIS, PIO setup FIS: a command may have completed.
const IS_DONE: u32 = 1 | 1 << 1;
/// Interface, host bus and task file errors: the port has stopped.
const IS_ERROR: u32 = 0xf << 27;
const SIG_ATA: u32 = 0x0000_0101;

const ATA_READ_DMA_EXT: u8 = 0x25;
const ATA_WRITE_DMA_EXT: u8 = 0x35;
const ATA_FLUSH_EXT: u8 = 0xea;
const ATA_IDENTIFY: u8 = 0xec;

/// Bytes of one command.
const MAX_TRANSFER: usize = 128 * 1024;
/// Segments of one command: every page of a transfer that starts mid-page.
const MAX_SEGS: usize = MAX_TRANSFER / PAGE_SIZE + 1;

// A port's page: command list (only slot 0 is used), received FISes, command table.
const FIS: usize = 0x400;
const TABLE: usize = 0x500;
const PRDT: usize = TABLE + 0x80;
const _: () = assert!(PRDT + MAX_SEGS * 16 <= PAGE_SIZE);

/// A command that takes longer is taken for lost (a sleeping disk spins up in under 20 s).
const COMMAND_TIMEOUT: Duration = Duration::from_secs(30);
/// Devices show on their links within this time of a reset.
const DETECT_TIMEOUT: Duration = Duration::from_millis(10);

#[derive(Clone, Copy, PartialEq, Eq)]
enum State {
    Idle,
    Pending,
    Done,
    Failed { is: u32, tfd: u32 },
}

/// One command.
struct Request {
    opcode: u8,
    lba: u64,
    sectors: u16,
    /// Kernel address and length of the data, both even.
    data: Option<(usize, usize)>,
}

struct Port {
    n: usize,
    regs: MmioRegion,
    mem: DmaBuf,
    /// Issuing a command and looking at its end are one step each for the other.
    state: SpinLock<State>,
    done: WaitQueue,
    dead: AtomicBool,
}

/// Polls `cond` until it holds, or `timeout` passes.
fn wait_for(timeout: Duration, mut cond: impl FnMut() -> bool) -> bool {
    let deadline = Instant::now() + timeout;
    loop {
        if cond() {
            return true;
        }
        if Instant::now() >= deadline {
            return false;
        }
        sched::sleep(Duration::from_millis(1));
    }
}

fn write_addr(regs: MmioRegion, off: usize, v: u64) {
    regs.write32(off, v as u32);
    regs.write32(off + 4, (v >> 32) as u32);
}

impl Port {
    fn set(&self, off: usize, bits: u32) {
        self.regs.write32(off, self.regs.read32(off) | bits);
    }

    fn clear(&self, off: usize, bits: u32) {
        self.regs.write32(off, self.regs.read32(off) & !bits);
    }

    /// Stops command processing; whether it did (no DMA for a command after that).
    fn stop_commands(&self) -> bool {
        self.clear(PX_CMD, CMD_ST);
        wait_for(Duration::from_millis(500), || {
            self.regs.read32(PX_CMD) & CMD_CR == 0
        })
    }

    /// Stops the port entirely, as the firmware may have left it running.
    fn stop(&self) -> bool {
        self.stop_commands() && {
            self.clear(PX_CMD, CMD_FRE);
            wait_for(Duration::from_millis(500), || {
                self.regs.read32(PX_CMD) & CMD_FR == 0
            })
        }
    }

    /// 0: nothing there, 1: a device without a link yet, 3: a link.
    fn detected(&self) -> u32 {
        self.regs.read32(PX_SSTS) & 0xf
    }

    fn idle(&self) -> bool {
        self.regs.read32(PX_TFD) & (TFD_BSY | TFD_DRQ) == 0
    }

    /// Gives the port its memory and waits for the device to be ready; whether it is a disk.
    fn open(&self) -> bool {
        if !self.stop() {
            warn!("ahci: port {}: did not stop", self.n);
            return false;
        }
        write_addr(self.regs, PX_CLB, self.mem.pa(0).as_u64());
        write_addr(self.regs, PX_FB, self.mem.pa(FIS).as_u64());
        self.regs.write32(PX_SERR, u32::MAX);
        self.regs.write32(PX_IS, u32::MAX);
        self.set(PX_CMD, CMD_FRE);
        if !wait_for(Duration::from_secs(1), || self.detected() == 3) {
            warn!("ahci: port {}: no link", self.n);
            return false;
        }
        // (The first FIS, with the signature, comes once the device has started.)
        if !wait_for(COMMAND_TIMEOUT, || self.idle()) {
            warn!("ahci: port {}: the device stays busy", self.n);
            return false;
        }
        if self.regs.read32(PX_SIG) != SIG_ATA {
            return false;
        }
        self.regs.write32(PX_SERR, u32::MAX);
        self.regs.write32(PX_IE, IS_DONE | IS_ERROR);
        self.set(PX_CMD, CMD_ST);
        true
    }

    /// Notes the end of the command in flight, if it has ended (IRQ-safe). `is` holds the
    /// interrupt causes just seen.
    fn check(&self, is: u32) {
        let ended = {
            let mut s = self.state.lock();
            if *s != State::Pending {
                return;
            }
            let tfd = self.regs.read32(PX_TFD);
            if is & IS_ERROR != 0 {
                *s = State::Failed { is, tfd };
            } else if self.regs.read32(PX_CI) & 1 == 0 {
                *s = if tfd & TFD_ERR != 0 {
                    State::Failed { is, tfd }
                } else {
                    State::Done
                };
            }
            *s != State::Pending
        };
        if ended {
            self.done.wake_all();
        }
    }

    fn take_causes(&self) -> u32 {
        let is = self.regs.read32(PX_IS);
        self.regs.write32(PX_IS, is);
        is
    }

    fn ended(&self) -> bool {
        *self.state.lock() != State::Pending
    }

    /// Writes the command into slot 0 of the port's memory.
    fn build(&self, r: &Request) -> Result<(), BlockError> {
        let m = &self.mem;
        let mut segs = [(0u64, 0u32); MAX_SEGS];
        let n = match r.data {
            Some((va, len)) => block::segments(va, len, &mut segs)?,
            None => 0,
        };
        for (i, &(pa, len)) in segs[..n].iter().enumerate() {
            let at = PRDT + 16 * i;
            m.write::<u64>(at, pa);
            m.write::<u32>(at + 8, 0);
            m.write::<u32>(at + 12, len - 1);
        }
        // Register FIS, host to device, a command; LBA mode.
        let l = r.lba.to_le_bytes();
        let c = r.sectors.to_le_bytes();
        let device = if r.opcode == ATA_IDENTIFY { 0 } else { 0x40 };
        let fis = [
            0x27, 0x80, r.opcode, 0, l[0], l[1], l[2], device, l[3], l[4], l[5], 0, c[0], c[1], 0,
            0, 0, 0, 0, 0,
        ];
        m.write_bytes(TABLE, &fis);
        // Header: the FIS's length in dwords, the direction, the segments and the table.
        let write = u32::from(r.opcode == ATA_WRITE_DMA_EXT) << 6;
        m.write::<u32>(0, (fis.len() / 4) as u32 | write | (n as u32) << 16);
        m.write::<u32>(4, 0);
        m.write::<u64>(8, m.pa(TABLE).as_u64());
        Ok(())
    }

    /// Sends the command and sleeps until it ends. One caller at a time.
    fn run(&self, c: &Controller, r: &Request) -> Result<(), BlockError> {
        if self.dead.load(Ordering::Acquire) {
            return Err(BlockError::Io);
        }
        self.build(r)?;
        // The command (and a written buffer) is in memory before the device hears of it.
        cpu::io_barrier();
        {
            let mut s = self.state.lock();
            *s = State::Pending;
            self.regs.write32(PX_CI, 1);
        }
        // IDENTIFY sends its data by PIO, whose interrupt may come before the command ends:
        // it is also polled.
        let slice = if r.opcode == ATA_IDENTIFY {
            Duration::from_millis(5)
        } else {
            COMMAND_TIMEOUT
        };
        let deadline = Instant::now() + COMMAND_TIMEOUT;
        while !self.done.wait_timeout(|| self.ended(), slice) {
            // Still running, or only the interrupt lost?
            self.check(self.take_causes());
            if Instant::now() >= deadline {
                break;
            }
        }
        let end = core::mem::replace(&mut *self.state.lock(), State::Idle);
        match end {
            State::Done => {
                // What the device wrote is seen from here on.
                cpu::io_barrier();
                Ok(())
            }
            State::Failed { is, tfd } => {
                warn!(
                    "ahci: port {}: command {:#04x} at {} failed (tfd {:#x}, is {:#x})",
                    self.n, r.opcode, r.lba, tfd, is
                );
                if !self.restart() {
                    self.out_of_service(c);
                }
                Err(BlockError::Io)
            }
            State::Idle | State::Pending => {
                warn!(
                    "ahci: port {}: command {:#04x} at {} did not complete",
                    self.n, r.opcode, r.lba
                );
                self.out_of_service(c);
                Err(BlockError::Io)
            }
        }
    }

    /// After an error: stops, clears and starts the port again, with a link reset if the
    /// device is still in the middle of something.
    fn restart(&self) -> bool {
        if !self.stop_commands() {
            return false;
        }
        if !self.idle() {
            const DET: u32 = 0xf;
            self.clear(PX_SCTL, DET);
            self.set(PX_SCTL, 1);
            sched::sleep(Duration::from_millis(2));
            self.clear(PX_SCTL, DET);
            if !wait_for(Duration::from_secs(1), || self.detected() == 3) {
                return false;
            }
        }
        self.regs.write32(PX_SERR, u32::MAX);
        self.regs.write32(PX_IS, u32::MAX);
        if !wait_for(COMMAND_TIMEOUT, || self.idle()) {
            return false;
        }
        self.set(PX_CMD, CMD_ST);
        true
    }

    /// No more commands; and none still running when this returns.
    fn out_of_service(&self, c: &Controller) {
        warn!("ahci: port {}: out of service", self.n);
        self.dead.store(true, Ordering::Release);
        self.regs.write32(PX_IE, 0);
        if !self.stop_commands() {
            warn!("ahci: {}: controller stopped", c.pci.address);
            c.pci.disable_bus_master();
            for p in &c.ports {
                p.dead.store(true, Ordering::Release);
            }
        }
    }
}

struct Controller {
    pci: &'static PciDevice,
    regs: MmioRegion,
    /// The ports with a device.
    ports: Vec<Port>,
}

fn interrupt(_intid: u32, ctx: usize) {
    // SAFETY: registered by `start` with a permanently leaked `Controller`.
    let c: &Controller = unsafe { &*(ctx as *const Controller) };
    // On a shared INTx line there may be nothing here. A cause that comes while the others
    // are served sets its bit again (and is a new message).
    let is = c.regs.read32(IS);
    if is == 0 {
        return;
    }
    for p in c.ports.iter().filter(|p| is & 1 << p.n != 0) {
        let causes = p.take_causes();
        p.check(causes);
    }
    c.regs.write32(IS, is);
}

/// Resets the controller and registers its disks.
fn start(d: &'static PciDevice, disks: &mut usize) -> Result<(), &'static str> {
    d.enable().map_err(|_| "cannot be enabled")?;
    let regs = d.map_bar(ABAR).map_err(|_| "BAR5 does not map")?;
    if regs.len() < PORTS + PORT_SIZE {
        return Err("BAR5 is too short");
    }
    if regs.read32(CAP) == u32::MAX {
        return Err("the controller is gone");
    }
    // Take it from the firmware, if that shares it.
    if regs.read32(CAP2) & CAP2_BOH != 0 {
        regs.write32(BOHC, regs.read32(BOHC) | BOHC_OOS);
        if !wait_for(Duration::from_secs(2), || regs.read32(BOHC) & BOHC_BOS == 0) {
            warn!("ahci: {}: the firmware does not let go", d.address);
        }
    }
    // A reset may clear the port map the firmware set.
    let implemented = regs.read32(PI);
    regs.write32(GHC, regs.read32(GHC) | GHC_AE);
    regs.write32(GHC, regs.read32(GHC) | GHC_HR);
    if !wait_for(Duration::from_secs(1), || regs.read32(GHC) & GHC_HR == 0) {
        return Err("did not reset");
    }
    regs.write32(GHC, GHC_AE);
    if regs.read32(PI) == 0 {
        regs.write32(PI, implemented);
    }
    let cap = regs.read32(CAP);
    if cap & CAP_S64A == 0 && platform::get().ram.iter().any(|r| r.end() > 1 << 32) {
        return Err("32-bit addresses only, and there is memory above 4 GiB");
    }

    let implemented = regs.read32(PI);
    let fit = (regs.len() - PORTS) / PORT_SIZE;
    let mut ports = Vec::new();
    for n in (0..fit.min(32)).filter(|n| implemented & 1 << n != 0) {
        let p = Port {
            n,
            regs: regs.subregion(PORTS + PORT_SIZE * n, PORT_SIZE),
            mem: DmaBuf::new(PAGE_SIZE).ok_or("no memory")?,
            state: SpinLock::new(State::Idle),
            done: WaitQueue::new(),
            dead: AtomicBool::new(false),
        };
        if cap & CAP_SSS != 0 {
            p.set(PX_CMD, CMD_SUD);
        }
        ports.push(p);
    }
    wait_for(DETECT_TIMEOUT, || ports.iter().all(|p| p.detected() != 0));
    ports.retain(|p| p.detected() != 0);

    let c: &'static Controller = Box::leak(Box::new(Controller {
        pci: d,
        regs,
        ports,
    }));
    let ctx = c as *const Controller as usize;
    let kind = d
        .hook_interrupt(interrupt, ctx)
        .map_err(|_| "no interrupt it can use")?;
    regs.write32(IS, u32::MAX);
    regs.write32(GHC, GHC_AE | GHC_IE);
    info!(
        "ahci: {} device(s) at {}, {}",
        c.ports.len(),
        d.address,
        kind
    );
    for p in &c.ports {
        if !p.open() {
            // An optical drive, or nothing that answers. Its memory stays with the port.
            p.stop();
            continue;
        }
        match Disk::identify(c, p) {
            Ok(mut disk) => {
                disk.name = block::letters("sd", *disks);
                *disks += 1;
                info!(
                    "ahci: {} \"{}\" {} MiB ({} x {} B blocks) on port {}",
                    disk.name,
                    disk.model,
                    (disk.blocks * disk.block_size as u64) >> 20,
                    disk.blocks,
                    disk.block_size,
                    p.n
                );
                block::register(Arc::new(disk));
            }
            Err(e) => warn!("ahci: {} port {}: {}", d.address, p.n, e),
        }
    }
    Ok(())
}

/// What IDENTIFY DEVICE says of a disk.
#[derive(Debug, PartialEq, Eq)]
struct Identity {
    model: String,
    serial: String,
    block_size: usize,
    blocks: u64,
}

fn parse_identity(w: &[u16; 256]) -> Result<Identity, &'static str> {
    // Two characters a word, the first in the high byte.
    let text = |words: core::ops::Range<usize>| {
        let s: String = w[words]
            .iter()
            .flat_map(|x| x.to_be_bytes())
            .map(|b| if b.is_ascii_graphic() { b as char } else { ' ' })
            .collect();
        String::from(s.trim())
    };
    // Words 83 and 106 are valid with 01 in the top bits. Bits 10 and 13: 48-bit addresses,
    // FLUSH CACHE EXT.
    const LBA48: u16 = 1 << 10 | 1 << 13;
    if w[83] >> 14 != 1 || w[83] & LBA48 != LBA48 {
        return Err("no 48-bit addresses");
    }
    let block_size = if w[106] >> 14 == 1 && w[106] & 1 << 12 != 0 {
        2 * (w[117] as usize | (w[118] as usize) << 16)
    } else {
        512
    };
    if !block_size.is_power_of_two() || !(512..=4096).contains(&block_size) {
        return Err("unsupported sector size");
    }
    let blocks = (0..4).map(|i| (w[100 + i] as u64) << (16 * i)).sum();
    if blocks == 0 || blocks > 1 << 48 {
        return Err("bad capacity");
    }
    Ok(Identity {
        model: text(27..47),
        serial: text(10..20),
        block_size,
        blocks,
    })
}

struct Disk {
    ctrl: &'static Controller,
    port: &'static Port,
    /// Held over a command.
    turn: Mutex<()>,
    name: String,
    model: String,
    serial: String,
    block_size: usize,
    blocks: u64,
}

impl Disk {
    fn identify(ctrl: &'static Controller, port: &'static Port) -> Result<Disk, &'static str> {
        let page = DmaBuf::new(512).ok_or("no memory")?;
        let r = Request {
            opcode: ATA_IDENTIFY,
            lba: 0,
            sectors: 0,
            data: Some((page.va(0), 512)),
        };
        port.run(ctrl, &r).map_err(|_| "identify failed")?;
        let words = core::array::from_fn(|i| u16::from_le(page.read::<u16>(2 * i)));
        let id = parse_identity(&words)?;
        Ok(Disk {
            ctrl,
            port,
            turn: Mutex::new(()),
            name: String::new(),
            model: id.model,
            serial: id.serial,
            block_size: id.block_size,
            blocks: id.blocks,
        })
    }

    fn command(&self, r: &Request) -> Result<(), BlockError> {
        let _turn = self.turn.lock();
        self.port.run(self.ctrl, r)
    }

    /// Splits a transfer into commands.
    fn transfer(&self, opcode: u8, lba: u64, va: usize, len: usize) -> Result<(), BlockError> {
        block::split_transfer(
            opcode == ATA_WRITE_DMA_EXT,
            va,
            len,
            MAX_TRANSFER,
            2,
            |off, va, n| {
                self.command(&Request {
                    opcode,
                    lba: lba + (off / self.block_size) as u64,
                    sectors: (n / self.block_size) as u16,
                    data: Some((va, n)),
                })
            },
        )
    }
}

impl BlockDevice for Disk {
    fn name(&self) -> &str {
        &self.name
    }

    fn block_size(&self) -> usize {
        self.block_size
    }

    fn num_blocks(&self) -> u64 {
        self.blocks
    }

    fn read_only(&self) -> bool {
        false
    }

    fn may_format(&self) -> bool {
        false
    }

    fn serial(&self) -> &str {
        &self.serial
    }

    fn read_blocks(&self, lba: u64, buf: &mut [u8]) -> Result<(), BlockError> {
        block::check_range(self, lba, buf.len())?;
        self.transfer(ATA_READ_DMA_EXT, lba, buf.as_mut_ptr() as usize, buf.len())
    }

    fn write_blocks(&self, lba: u64, buf: &[u8]) -> Result<(), BlockError> {
        block::check_range(self, lba, buf.len())?;
        self.transfer(ATA_WRITE_DMA_EXT, lba, buf.as_ptr() as usize, buf.len())
    }

    fn flush(&self) -> Result<(), BlockError> {
        self.command(&Request {
            opcode: ATA_FLUSH_EXT,
            lba: 0,
            sectors: 0,
            data: None,
        })
    }
}

/// Late-init stage `ahci`: starts every AHCI controller.
pub fn init() {
    let mut disks = 0;
    for d in pci::devices().iter().filter(|d| d.class.0 == CLASS) {
        if d.claim("ahci").is_err() {
            continue;
        }
        if let Err(e) = start(d, &mut disks) {
            d.disable_bus_master();
            warn!("ahci: {}: {}", d.address, e);
        }
    }
}

#[cfg(feature = "selftest")]
mod tests {
    use super::*;

    crate::ktest!(
        fn ahci_identify_data() {
            let mut w = [0u16; 256];
            assert_eq!(parse_identity(&w), Err("no 48-bit addresses"));
            for (i, c) in b"SN 42   ".as_chunks::<2>().0.iter().enumerate() {
                w[10 + i] = u16::from_be_bytes(*c);
            }
            for (i, c) in b"A DISK".as_chunks::<2>().0.iter().enumerate() {
                w[27 + i] = u16::from_be_bytes(*c);
            }
            w[83] = 0x4000 | 1 << 10 | 1 << 13;
            assert_eq!(parse_identity(&w), Err("bad capacity"));
            (w[100], w[101], w[102]) = (0x5678, 0x1234, 1);
            let id = parse_identity(&w).expect("a disk");
            assert_eq!((id.model.as_str(), id.serial.as_str()), ("A DISK", "SN 42"));
            assert_eq!((id.block_size, id.blocks), (512, 0x1_1234_5678));
            // 4 KiB logical sectors (2048 words); then a size that makes no sense.
            w[106] = 0x4000 | 1 << 12;
            w[117] = 2048;
            assert_eq!(parse_identity(&w).map(|i| i.block_size), Ok(4096));
            w[117] = 100;
            assert_eq!(parse_identity(&w), Err("unsupported sector size"));
        }
    );
}
