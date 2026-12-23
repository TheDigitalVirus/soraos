//! NVMe: every controller on the PCI bus, one admin queue and one I/O queue each, several
//! requests in flight from different threads. Namespaces appear as block devices
//! `nvme<controller>n<namespace>`.
//!
//! A request takes a slot (its command identifier and its PRP list), so the I/O path
//! allocates nothing, but for a buffer that is not 4-byte aligned, which PRPs cannot describe
//! and which goes through a bounce buffer. Completions arrive by MSI-X, or by the shared
//! INTx line where there is none (aarch64 without an MSI frame).
//!
//! A command that does not complete stops its controller for good: bus mastering goes off
//! before the request fails, so the device cannot write into a buffer that was given back.
//!
//! These are a machine's own disks: a blank one is not formatted unless `data=` names it
//! ([`BlockDevice::may_format`]).
//!
//! Not done: more than one I/O queue, metadata formats, namespaces with blocks over 4 KiB,
//! shutdown notification, hot-plug.

use alloc::boxed::Box;
use alloc::format;
use alloc::string::String;
use alloc::sync::Arc;
use core::sync::atomic::{AtomicBool, Ordering};
use core::time::Duration;

use crate::arch::cpu;
use crate::drivers::block::{self, BlockDevice, BlockError};
use crate::drivers::pci::{self, PciDevice};
use crate::drivers::virtio::dma::DmaBuf;
use crate::mm::{PAGE_SIZE, VirtAddr, mmio::MmioRegion, vm};
use crate::sync::{Semaphore, SpinLock, WaitQueue};
use crate::time::Instant;
use crate::{info, sched, warn};

/// Mass storage, non-volatile memory, NVM Express.
const CLASS: u32 = 0x01_08_02;

// Controller registers.
const CAP: usize = 0x00;
const INTMC: usize = 0x10;
const CC: usize = 0x14;
const CSTS: usize = 0x1c;
const AQA: usize = 0x24;
const ASQ: usize = 0x28;
const ACQ: usize = 0x30;
const DOORBELLS: usize = 0x1000;

const CC_EN: u32 = 1;
/// NVM command set, 4 KiB pages, 64-byte submission and 16-byte completion entries.
const CC_CONFIG: u32 = 6 << 16 | 4 << 20;
const CSTS_RDY: u32 = 1;
const CSTS_CFS: u32 = 2;
const CAP_CSS_NVM: u64 = 1 << 37;

// Admin and I/O opcodes.
const ADMIN_CREATE_SQ: u8 = 0x01;
const ADMIN_CREATE_CQ: u8 = 0x05;
const ADMIN_IDENTIFY: u8 = 0x06;
const ADMIN_SET_FEATURES: u8 = 0x09;
const IO_FLUSH: u8 = 0x00;
const IO_WRITE: u8 = 0x01;
const IO_READ: u8 = 0x02;

/// Entries of each queue (fewer if the controller says so).
const DEPTH: u16 = 32;
/// I/O requests in flight; below the depth, so a submission queue never fills.
const SLOTS: usize = 16;
/// Bytes of one request (less if the controller says so).
const MAX_TRANSFER: usize = 128 * 1024;
/// PRP list of one slot: an entry for every page of a transfer but the first.
const LIST_BYTES: usize = (MAX_TRANSFER / PAGE_SIZE) * 8;
const _: () = assert!(PAGE_SIZE == 4096 && SLOTS * LIST_BYTES <= PAGE_SIZE);
/// Namespaces looked at on one controller.
const MAX_NAMESPACES: u32 = 32;
/// A command that takes longer is taken for lost.
const COMMAND_TIMEOUT: Duration = Duration::from_secs(30);
/// Completion status of a command still in flight (statuses have 15 bits).
const PENDING: u16 = u16::MAX;

/// A submission queue entry.
type Command = [u32; 16];

fn command(opcode: u8, nsid: u32) -> Command {
    let mut c = [0u32; 16];
    c[0] = opcode as u32;
    c[1] = nsid;
    c
}

fn set64(c: &mut Command, dword: usize, v: u64) {
    c[dword] = v as u32;
    c[dword + 1] = (v >> 32) as u32;
}

struct Ring {
    tail: u16,
    head: u16,
    phase: bool,
    /// Status of each slot's command, or [`PENDING`].
    status: [u16; SLOTS],
}

/// A submission queue and its completion queue.
struct Queue {
    sq: DmaBuf,
    cq: DmaBuf,
    depth: u16,
    sq_doorbell: usize,
    cq_doorbell: usize,
    ring: SpinLock<Ring>,
    done: WaitQueue,
}

impl Queue {
    fn new(id: usize, depth: u16, stride: usize) -> Option<Queue> {
        Some(Queue {
            sq: DmaBuf::new(depth as usize * 64)?,
            cq: DmaBuf::new(depth as usize * 16)?,
            depth,
            sq_doorbell: DOORBELLS + 2 * id * stride,
            cq_doorbell: DOORBELLS + (2 * id + 1) * stride,
            ring: SpinLock::new(Ring {
                tail: 0,
                head: 0,
                phase: true,
                status: [PENDING; SLOTS],
            }),
            done: WaitQueue::new(),
        })
    }

    fn submit(&self, regs: MmioRegion, mut cmd: Command, slot: usize) {
        cmd[0] = (cmd[0] & 0xffff) | (slot as u32) << 16;
        let mut r = self.ring.lock();
        r.status[slot] = PENDING;
        let at = r.tail as usize * 64;
        for (i, dword) in cmd.iter().enumerate() {
            self.sq.write::<u32>(at + 4 * i, *dword);
        }
        r.tail = (r.tail + 1) % self.depth;
        // The entry (and a written buffer) is in memory before the device hears of it.
        cpu::io_barrier();
        regs.write32(self.sq_doorbell, r.tail as u32);
    }

    /// Takes every new completion (IRQ-safe).
    fn drain(&self, regs: MmioRegion) {
        let mut n = 0;
        {
            let mut r = self.ring.lock();
            loop {
                let dw3 = self.cq.read::<u32>(r.head as usize * 16 + 12);
                if (dw3 & 1 << 16 != 0) != r.phase {
                    break;
                }
                // What the device wrote before the entry is seen after its phase bit.
                cpu::io_barrier();
                let slot = (dw3 & 0xffff) as usize;
                match r.status.get_mut(slot) {
                    Some(s) => *s = (dw3 >> 17) as u16,
                    None => warn!("nvme: completion for unknown command {}", slot),
                }
                r.head += 1;
                if r.head == self.depth {
                    r.head = 0;
                    r.phase = !r.phase;
                }
                n += 1;
            }
            if n > 0 {
                regs.write32(self.cq_doorbell, r.head as u32);
            }
        }
        if n > 0 {
            self.done.wake_all();
        }
    }

    fn status(&self, slot: usize) -> u16 {
        self.ring.lock().status[slot]
    }
}

struct Controller {
    pci: &'static PciDevice,
    regs: MmioRegion,
    admin: Queue,
    io: Queue,
    /// PRP lists, [`LIST_BYTES`] per slot.
    lists: DmaBuf,
    free: SpinLock<u32>,
    slots: Semaphore,
    /// A command was lost: no more are sent.
    dead: AtomicBool,
}

fn interrupt(_intid: u32, ctx: usize) {
    // SAFETY: registered by `start` with a permanently leaked `Controller`.
    let c: &Controller = unsafe { &*(ctx as *const Controller) };
    // On a shared INTx line there may be nothing here: the phase bits say.
    c.admin.drain(c.regs);
    c.io.drain(c.regs);
}

impl Controller {
    /// Sends `cmd` and sleeps until it completes.
    fn run(&self, q: &Queue, cmd: Command, slot: usize) -> Result<(), BlockError> {
        if self.dead.load(Ordering::Acquire) {
            return Err(BlockError::Io);
        }
        q.submit(self.regs, cmd, slot);
        let finished = || q.status(slot) != PENDING || self.dead.load(Ordering::Acquire);
        if !q.done.wait_timeout(finished, COMMAND_TIMEOUT) {
            // Not heard of, or only the interrupt lost?
            q.drain(self.regs);
            if q.status(slot) == PENDING {
                self.stop(cmd[0] as u8);
            }
        }
        match q.status(slot) {
            0 => Ok(()),
            PENDING => Err(BlockError::Io),
            status => {
                warn!(
                    "nvme: {}: command {:#04x} failed, status {:#06x}",
                    self.pci.address, cmd[0] as u8, status
                );
                Err(BlockError::Io)
            }
        }
    }

    fn stop(&self, opcode: u8) {
        self.pci.disable_bus_master();
        self.regs.write32(CC, 0);
        if !self.dead.swap(true, Ordering::AcqRel) {
            warn!(
                "nvme: {}: command {:#04x} did not complete, controller stopped",
                self.pci.address, opcode
            );
        }
        self.admin.done.wake_all();
        self.io.done.wake_all();
    }

    /// An I/O command in a slot of its own; `build` gets the slot's PRP list offset.
    fn io_command(
        &self,
        build: impl FnOnce(usize) -> Result<Command, BlockError>,
    ) -> Result<(), BlockError> {
        self.slots.acquire();
        let slot = {
            let mut f = self.free.lock();
            let s = f.trailing_zeros() as usize;
            *f &= !(1 << s);
            s
        };
        let r = build(slot * LIST_BYTES).and_then(|cmd| self.run(&self.io, cmd, slot));
        *self.free.lock() |= 1 << slot;
        self.slots.release();
        r
    }

    /// The two PRP fields for `len` bytes (at most [`MAX_TRANSFER`]) at the 4-byte aligned
    /// kernel address `va`: physical pages need not be contiguous.
    fn prps(&self, va: usize, len: usize, list: usize) -> Result<(u64, u64), BlockError> {
        let phys = |a: usize| {
            vm::virt_to_phys(VirtAddr::new(a))
                .map(|p| p.as_u64())
                .ok_or(BlockError::Unsupported)
        };
        let first = (PAGE_SIZE - va % PAGE_SIZE).min(len);
        let prp1 = phys(va)?;
        let prp2 = match len - first {
            0 => 0,
            rest if rest <= PAGE_SIZE => phys(va + first)?,
            _ => {
                for (i, off) in (first..len).step_by(PAGE_SIZE).enumerate() {
                    self.lists.write::<u64>(list + 8 * i, phys(va + off)?);
                }
                self.lists.pa(list).as_u64()
            }
        };
        Ok((prp1, prp2))
    }
}

/// Waits for `CSTS.RDY` to be `ready`.
fn wait_ready(regs: MmioRegion, ready: bool, timeout: Duration) -> Result<(), &'static str> {
    let deadline = Instant::now() + timeout;
    loop {
        let csts = regs.read32(CSTS);
        if csts == u32::MAX {
            return Err("the controller is gone");
        }
        if ready && csts & CSTS_CFS != 0 {
            return Err("fatal status");
        }
        if (csts & CSTS_RDY != 0) == ready {
            return Ok(());
        }
        if Instant::now() >= deadline {
            return Err(if ready {
                "did not become ready"
            } else {
                "did not stop"
            });
        }
        sched::sleep(Duration::from_millis(1));
    }
}

fn map(d: &PciDevice, len: usize) -> Result<MmioRegion, &'static str> {
    d.map_bar_range(0, 0, len).map_err(|_| "BAR0 does not map")
}

/// Hooks the controller's interrupt: vector 0 of MSI-X, else its INTx line.
fn interrupts(c: &'static Controller) -> Result<&'static str, &'static str> {
    let ctx = c as *const Controller as usize;
    match c.pci.enable_msix(1) {
        Ok(first) => {
            pci::register_msi(first, interrupt, ctx).map_err(|_| "no interrupt")?;
            Ok("MSI-X")
        }
        Err(_) => {
            c.pci.disable_msix();
            let line = c.pci.intx().ok_or("no MSI-X and no INTx line")?;
            pci::register_intx(line, interrupt, ctx).map_err(|_| "no interrupt")?;
            c.regs.write32(INTMC, u32::MAX);
            Ok("INTx")
        }
    }
}

/// Resets the controller, sets up its queues and registers its namespaces.
fn start(d: &'static PciDevice, index: usize) -> Result<(), &'static str> {
    d.enable().map_err(|_| "cannot be enabled")?;
    let regs = map(d, DOORBELLS)?;
    let cap = regs.read64(CAP);
    if cap == u64::MAX {
        return Err("the controller is gone");
    }
    if cap & CAP_CSS_NVM == 0 || (cap >> 48) & 0xf != 0 {
        return Err("no NVM command set with 4 KiB pages");
    }
    let depth = ((cap & 0xffff) as u32 + 1).min(DEPTH as u32) as u16;
    if (depth as usize) <= SLOTS {
        return Err("queues too short");
    }
    let stride = 4usize << ((cap >> 32) & 0xf);
    let timeout = Duration::from_millis((((cap >> 24) & 0xff) + 1) * 500);
    // Registers and the doorbells of the two queue pairs.
    let regs = map(d, DOORBELLS + 4 * stride)?;

    // The firmware may have left it running.
    regs.write32(CC, regs.read32(CC) & !CC_EN);
    wait_ready(regs, false, timeout)?;

    const NO_MEMORY: &str = "no memory";
    let c: &'static Controller = Box::leak(Box::new(Controller {
        pci: d,
        regs,
        admin: Queue::new(0, depth, stride).ok_or(NO_MEMORY)?,
        io: Queue::new(1, depth, stride).ok_or(NO_MEMORY)?,
        lists: DmaBuf::new(SLOTS * LIST_BYTES).ok_or(NO_MEMORY)?,
        free: SpinLock::new((1 << SLOTS) - 1),
        slots: Semaphore::new(SLOTS as isize),
        dead: AtomicBool::new(false),
    }));
    let sizes = (depth - 1) as u32;
    regs.write32(AQA, sizes << 16 | sizes);
    regs.write64(ASQ, c.admin.sq.pa(0).as_u64());
    regs.write64(ACQ, c.admin.cq.pa(0).as_u64());
    let interrupt = interrupts(c)?;
    regs.write32(CC, CC_CONFIG | CC_EN);
    wait_ready(regs, true, timeout)?;

    // Identify the controller.
    let page = DmaBuf::new(PAGE_SIZE).ok_or(NO_MEMORY)?;
    let identify = |cns: u32, nsid: u32| {
        let mut cmd = command(ADMIN_IDENTIFY, nsid);
        set64(&mut cmd, 6, page.pa(0).as_u64());
        cmd[10] = cns;
        c.run(&c.admin, cmd, 0).map_err(|_| "identify failed")
    };
    identify(1, 0)?;
    let text = |off: usize, len: usize| {
        let mut b = [0u8; 40];
        page.read_bytes(off, &mut b[..len]);
        let s: String = b[..len]
            .iter()
            .map(|&x| if x.is_ascii_graphic() { x as char } else { ' ' })
            .collect();
        String::from(s.trim())
    };
    let model = text(24, 40);
    // Largest transfer: 2^MDTS pages, 0 for no limit.
    let mdts = page.read::<u8>(77);
    let max_transfer = match mdts {
        0 => MAX_TRANSFER,
        n => PAGE_SIZE
            .checked_shl(n as u32)
            .map_or(MAX_TRANSFER, |b| b.min(MAX_TRANSFER)),
    };
    let namespaces = page.read::<u32>(516);
    let write_cache = page.read::<u8>(525) & 1 != 0;

    // One I/O queue pair (a controller that refuses the feature still has one).
    let mut cmd = command(ADMIN_SET_FEATURES, 0);
    cmd[10] = 0x07;
    let _ = c.run(&c.admin, cmd, 0);
    let mut cmd = command(ADMIN_CREATE_CQ, 0);
    set64(&mut cmd, 6, c.io.cq.pa(0).as_u64());
    cmd[10] = sizes << 16 | 1;
    cmd[11] = 3; // contiguous, interrupts on vector 0
    c.run(&c.admin, cmd, 0)
        .map_err(|_| "no I/O completion queue")?;
    let mut cmd = command(ADMIN_CREATE_SQ, 0);
    set64(&mut cmd, 6, c.io.sq.pa(0).as_u64());
    cmd[10] = sizes << 16 | 1;
    cmd[11] = 1 << 16 | 1; // completion queue 1, contiguous
    c.run(&c.admin, cmd, 0)
        .map_err(|_| "no I/O submission queue")?;

    info!(
        "nvme: nvme{} \"{}\" at {}, {}",
        index, model, d.address, interrupt
    );
    for nsid in 1..=namespaces.min(MAX_NAMESPACES) {
        identify(0, nsid)?;
        // Size in blocks; zero for a namespace that is not there.
        let blocks = page.read::<u64>(0);
        if blocks == 0 {
            continue;
        }
        let format = (page.read::<u8>(26) & 0xf) as usize;
        let lbaf = page.read::<u32>(128 + 4 * format);
        let (metadata, shift) = (lbaf & 0xffff, (lbaf >> 16) & 0xff);
        let name = format!("nvme{index}n{nsid}");
        if metadata != 0 || !(9..=12).contains(&shift) {
            warn!(
                "nvme: {}: unsupported format (2^{} B blocks, {} B metadata)",
                name, shift, metadata
            );
            continue;
        }
        let ns = Namespace {
            ctrl: c,
            nsid,
            name,
            block_size: 1 << shift,
            blocks,
            read_only: page.read::<u8>(99) & 1 != 0,
            write_cache,
            max_transfer,
        };
        info!(
            "nvme: {} {} MiB ({} x {} B blocks){}{}",
            ns.name,
            (blocks << shift) >> 20,
            blocks,
            ns.block_size,
            if ns.read_only { ", read-only" } else { "" },
            if write_cache { ", flush" } else { "" }
        );
        block::register(Arc::new(ns));
    }
    Ok(())
}

struct Namespace {
    ctrl: &'static Controller,
    nsid: u32,
    name: String,
    block_size: usize,
    blocks: u64,
    read_only: bool,
    write_cache: bool,
    max_transfer: usize,
}

impl Namespace {
    /// One command for `len` bytes (at most the maximum transfer) at the aligned address
    /// `va`.
    fn request(&self, opcode: u8, lba: u64, va: usize, len: usize) -> Result<(), BlockError> {
        self.ctrl.io_command(|list| {
            let mut cmd = command(opcode, self.nsid);
            let (prp1, prp2) = self.ctrl.prps(va, len, list)?;
            set64(&mut cmd, 6, prp1);
            set64(&mut cmd, 8, prp2);
            set64(&mut cmd, 10, lba);
            cmd[12] = (len / self.block_size) as u32 - 1;
            Ok(cmd)
        })
    }

    /// Splits a transfer into commands.
    fn transfer(&self, opcode: u8, lba: u64, va: usize, len: usize) -> Result<(), BlockError> {
        for off in (0..len).step_by(self.max_transfer) {
            let n = self.max_transfer.min(len - off);
            let at = lba + (off / self.block_size) as u64;
            if (va + off).is_multiple_of(4) {
                self.request(opcode, at, va + off, n)?;
                continue;
            }
            let bounce = DmaBuf::new(n).ok_or(BlockError::NoMemory)?;
            if opcode == IO_WRITE {
                // SAFETY: `transfer` is called with a live buffer of `len` bytes at `va`.
                let src = unsafe { core::slice::from_raw_parts((va + off) as *const u8, n) };
                bounce.write_bytes(0, src);
                self.request(opcode, at, bounce.va(0), n)?;
            } else {
                self.request(opcode, at, bounce.va(0), n)?;
                // SAFETY: as above, and a read's buffer is borrowed mutably.
                let dst = unsafe { core::slice::from_raw_parts_mut((va + off) as *mut u8, n) };
                bounce.read_bytes(0, dst);
            }
        }
        Ok(())
    }
}

impl BlockDevice for Namespace {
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
        self.read_only
    }

    fn may_format(&self) -> bool {
        false
    }

    fn read_blocks(&self, lba: u64, buf: &mut [u8]) -> Result<(), BlockError> {
        block::check_range(self, lba, buf.len())?;
        self.transfer(IO_READ, lba, buf.as_mut_ptr() as usize, buf.len())
    }

    fn write_blocks(&self, lba: u64, buf: &[u8]) -> Result<(), BlockError> {
        if self.read_only {
            return Err(BlockError::ReadOnly);
        }
        block::check_range(self, lba, buf.len())?;
        self.transfer(IO_WRITE, lba, buf.as_ptr() as usize, buf.len())
    }

    fn flush(&self) -> Result<(), BlockError> {
        if !self.write_cache {
            return Ok(());
        }
        self.ctrl.io_command(|_| Ok(command(IO_FLUSH, self.nsid)))
    }
}

/// Late-init stage `nvme`: starts every NVMe controller.
pub fn init() {
    let mut index = 0;
    for d in pci::devices().iter().filter(|d| d.class.0 == CLASS) {
        if d.claim("nvme").is_err() {
            continue;
        }
        match start(d, index) {
            Ok(()) => index += 1,
            Err(e) => {
                d.disable_bus_master();
                warn!("nvme: {}: {}", d.address, e);
            }
        }
    }
}

#[cfg(feature = "selftest")]
mod tests {
    use alloc::vec;
    use alloc::vec::Vec;

    use super::*;
    use crate::kprint;

    /// The disks the gates give QEMU (512-byte and 4 KiB blocks).
    const DISKS: [&str; 2] = ["nvme0n1", "nvme1n1"];

    fn byte(at: usize, salt: u8) -> u8 {
        (at as u8).wrapping_mul(31) ^ (at >> 8) as u8 ^ (at >> 16) as u8 ^ salt
    }

    fn fill(buf: &mut [u8], at: usize, salt: u8) {
        for (i, x) in buf.iter_mut().enumerate() {
            *x = byte(at + i, salt);
        }
    }

    fn check(buf: &[u8], at: usize, salt: u8) {
        for (i, x) in buf.iter().enumerate() {
            assert_eq!(*x, byte(at + i, salt), "byte {} of the disk", at + i);
        }
    }

    /// Several threads, each on its own 1 MiB, in requests of many sizes, some above the
    /// largest transfer; then buffers that start anywhere. At the end, a mark in the last
    /// 4 KiB, which `xtask` looks for in the image file.
    fn write_read_verify(dev: Arc<dyn BlockDevice>) {
        let bs = dev.block_size();
        // A machine's own disk: never formatted behind the user's back.
        assert!(!dev.may_format());
        assert!(
            dev.num_blocks() as usize * bs >= 8 << 20,
            "test disk too small"
        );
        const REGION: usize = 1 << 20;
        let handles: Vec<_> = (0..4usize)
            .map(|t| {
                let dev = dev.clone();
                sched::spawn("nvme-test", move || {
                    let (base, salt) = (t * REGION, t as u8 * 41);
                    let sizes = [1, 3, 8, 9, 16, 63, 256, 300, 2];
                    let mut at = 0;
                    for n in sizes.iter().cycle() {
                        if at == REGION {
                            break;
                        }
                        let len = (n * bs).min(REGION - at);
                        let mut buf = vec![0u8; len];
                        fill(&mut buf, base + at, salt);
                        let lba = ((base + at) / bs) as u64;
                        dev.write_blocks(lba, &buf).expect("write");
                        at += len;
                    }
                    let mut all = vec![0u8; REGION];
                    dev.read_blocks((base / bs) as u64, &mut all).expect("read");
                    check(&all, base, salt);
                })
                .expect("spawn")
            })
            .collect();
        for h in handles {
            assert_eq!(h.join(), 0);
        }
        // Buffers at an odd address (bounced) and at a dword within a page (a PRP list that
        // starts mid-page), of one page, two and many.
        let mut heap = vec![0u8; 256 * 1024 + PAGE_SIZE];
        for off in [1, 3, 4, 512, 4092] {
            for len in [bs, 2 * PAGE_SIZE, 200 * 1024] {
                let at = 5 * REGION + off / 4 * bs;
                let buf = &mut heap[off..off + len];
                fill(buf, at, off as u8);
                dev.write_blocks((at / bs) as u64, buf).expect("write");
                buf.fill(0);
                dev.read_blocks((at / bs) as u64, buf).expect("read");
                check(buf, at, off as u8);
            }
        }
        let mut mark = vec![0u8; 4096];
        for (i, x) in mark.iter_mut().enumerate() {
            *x = MARK[i % MARK.len()];
        }
        let last = dev.num_blocks() - (4096 / bs) as u64;
        dev.write_blocks(last, &mark).expect("write the mark");
        dev.flush().expect("flush");
        let n = dev.num_blocks();
        assert_eq!(
            dev.read_blocks(n, &mut mark[..bs]),
            Err(BlockError::OutOfRange)
        );
        assert_eq!(
            dev.write_blocks(last + 1, &mark),
            Err(BlockError::OutOfRange)
        );
        assert_eq!(
            dev.read_blocks(0, &mut mark[..bs - 1]),
            Err(BlockError::Unaligned)
        );
    }

    /// Also in `xtask` (`disk::NVME_MARK`).
    const MARK: &[u8] = b"sora-nvme-mark\n\0";

    crate::ktest!(
        fn nvme_write_read_verify() {
            for name in DISKS {
                let Some(dev) = block::find(name) else {
                    kprint!("  no {}, skipped\n", name);
                    continue;
                };
                let t = Instant::now();
                write_read_verify(dev.clone());
                kprint!(
                    "  {} ({} B blocks): ok in {} ms\n",
                    name,
                    dev.block_size(),
                    t.elapsed().as_millis()
                );
            }
        }
    );
}
