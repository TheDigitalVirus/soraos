//! The interrupt controller: this CPU's local APIC (xAPIC or x2APIC, as the firmware left it)
//! and the I/O APICs the MADT lists. The legacy 8259s are masked.
//!
//! Interrupt ids are the kernel's, each with a fixed vector:
//!
//! | id | what | vector |
//! |---|---|---|
//! | 0..16 | inter-processor interrupts | 0xe0.. |
//! | 16 | the local APIC timer | 0x30 |
//! | 32 + n | I/O APIC input, global system interrupt n | 0x40.. |
//! | 256 + n | message-signalled interrupt n (PCI MSI-X) | 0xb0.. |
//!
//! The CPU hands the handler a vector, not a controller to ask: `interrupt` notes the id for
//! this CPU and `ack` returns it. A level-triggered input is taken as active low (PCI) and an
//! edge-triggered one as active high (ISA); the MADT's overrides are applied by whoever routes
//! a legacy line.

use core::arch::asm;
use core::arch::x86_64::__cpuid;
use core::sync::atomic::{AtomicU32, Ordering};

use super::Firmware;
use super::port::outb;
use crate::mm::{self, PAGE_SIZE};
use crate::percpu::{self, MAX_CPUS};
use crate::sync::{Once, SpinLock};

pub const TIMER_INTID: u32 = 16;
const IPIS: u32 = 16;
const GSI_INTID: u32 = 32;

const VEC_TIMER: u32 = 0x30;
const VEC_GSI: u32 = 0x40;
const VEC_MSI: u32 = 0xb0;
const VEC_IPI: u32 = 0xe0;
const VEC_SPURIOUS: u32 = 0xff;
/// Inputs that fit between the device vectors and the MSI ones.
const MAX_GSI: u32 = VEC_MSI - VEC_GSI;
/// Message-signalled interrupts: past every I/O APIC input, one vector each. The message goes
/// straight to a local APIC, so there is nothing to mask or route here.
pub(super) const MSI_INTID: u32 = 256;
pub(super) const MSI_COUNT: u32 = VEC_IPI - VEC_MSI;

const MSR_APIC_BASE: u32 = 0x1b;
const BASE_ENABLE: u64 = 1 << 11;
const BASE_X2APIC: u64 = 1 << 10;
const MSR_X2APIC: u32 = 0x800;

const REG_TPR: u32 = 0x80;
const REG_EOI: u32 = 0xb0;
const REG_SVR: u32 = 0xf0;
const REG_ICR: u32 = 0x300;
const REG_ICR_HIGH: u32 = 0x310;
pub(super) const REG_LVT_TIMER: u32 = 0x320;
const REG_LVT_LINT0: u32 = 0x350;
const REG_LVT_ERROR: u32 = 0x370;
pub(super) const REG_TIMER_INIT: u32 = 0x380;
pub(super) const REG_TIMER_CURRENT: u32 = 0x390;
pub(super) const REG_TIMER_DIVIDE: u32 = 0x3e0;
pub(super) const LVT_MASKED: u32 = 1 << 16;

/// I/O APIC redirection entry bits.
const RED_ACTIVE_LOW: u32 = 1 << 13;
const RED_LEVEL: u32 = 1 << 15;
const RED_MASKED: u32 = 1 << 16;

const MAX_IOAPICS: usize = 4;

#[derive(Clone, Copy, Default)]
struct IoApic {
    regs: usize,
    gsi_base: u32,
    inputs: u32,
}

struct Apic {
    x2: bool,
    /// The xAPIC registers (unused in x2APIC mode).
    regs: usize,
    ioapics: [IoApic; MAX_IOAPICS],
    gsis: u32,
    /// Where each ISA line arrives.
    isa: [u32; 16],
}

static APIC: Once<Apic> = Once::new();
/// The I/O APICs' index/data register pairs.
static IOAPIC_LOCK: SpinLock<()> = SpinLock::new(());
const NONE: u32 = u32::MAX;
static PENDING: [AtomicU32; MAX_CPUS] = [const { AtomicU32::new(NONE) }; MAX_CPUS];

/// An acknowledged interrupt.
pub struct Ack {
    pub intid: u32,
}

fn apic() -> &'static Apic {
    APIC.get().expect("interrupt controller not initialised")
}

fn rdmsr(msr: u32) -> u64 {
    let (lo, hi): (u32, u32);
    // SAFETY: the MSRs read here exist on any CPU with an APIC.
    unsafe {
        asm!("rdmsr", in("ecx") msr, out("eax") lo, out("edx") hi,
            options(nomem, nostack, preserves_flags))
    };
    u64::from(lo) | (u64::from(hi) << 32)
}

/// # Safety
/// `v` is a valid value of `msr`.
pub(super) unsafe fn wrmsr(msr: u32, v: u64) {
    // SAFETY: the caller's contract.
    unsafe {
        asm!("wrmsr", in("ecx") msr, in("eax") v as u32, in("edx") (v >> 32) as u32,
            options(nostack, preserves_flags))
    };
}

/// Reads a local APIC register of this CPU.
pub(super) fn read(reg: u32) -> u32 {
    let a = apic();
    if a.x2 {
        rdmsr(MSR_X2APIC + (reg >> 4)) as u32
    } else {
        // SAFETY: the register page, mapped as device memory; aligned 32-bit access.
        unsafe { ((a.regs + reg as usize) as *const u32).read_volatile() }
    }
}

/// Writes a local APIC register of this CPU.
pub(super) fn write(reg: u32, v: u32) {
    let a = apic();
    if a.x2 {
        // SAFETY: the x2APIC form of the same register.
        unsafe { wrmsr(MSR_X2APIC + (reg >> 4), u64::from(v)) };
    } else {
        // SAFETY: as in `read`.
        unsafe { ((a.regs + reg as usize) as *mut u32).write_volatile(v) }
    }
}

fn io_read(io: &IoApic, reg: u32) -> u32 {
    // SAFETY: IOREGSEL at +0 and IOWIN at +0x10 of the mapped page, under `IOAPIC_LOCK` (or
    // at boot).
    unsafe {
        (io.regs as *mut u32).write_volatile(reg);
        ((io.regs + 0x10) as *const u32).read_volatile()
    }
}

fn io_write(io: &IoApic, reg: u32, v: u32) {
    // SAFETY: as in `io_read`.
    unsafe {
        (io.regs as *mut u32).write_volatile(reg);
        ((io.regs + 0x10) as *mut u32).write_volatile(v);
    }
}

/// Remaps the two 8259s away from the exception vectors and masks every line.
fn mask_pic() {
    let init = [
        (0x20, 0x11),
        (0xa0, 0x11),
        (0x21, 0x20),
        (0xa1, 0x28),
        (0x21, 4),
        (0xa1, 2),
        (0x21, 1),
        (0xa1, 1),
        (0x21, 0xff),
        (0xa1, 0xff),
    ];
    for (port, v) in init {
        // SAFETY: programming the interrupt controllers, interrupts off.
        unsafe {
            outb(port, v);
            outb(0x80, 0); // a short delay for old controllers
        }
    }
}

/// Finds the controllers in the MADT, maps them, masks everything and enables the boot CPU's
/// local APIC.
pub fn init(firmware: &Firmware) -> Result<(), &'static str> {
    mask_pic();
    let madt = super::acpi::madt(firmware.rsdp).map_err(|_| "no usable ACPI MADT")?;
    let base = rdmsr(MSR_APIC_BASE);
    let x2 = base & BASE_X2APIC != 0;
    let map = |pa: u64| {
        mm::ioremap(pa as usize, PAGE_SIZE)
            .map(|r| r.base().as_usize())
            .map_err(|_| "cannot map an APIC")
    };
    let regs = if x2 { 0 } else { map(madt.lapic_addr)? };

    let mut ioapics = [IoApic::default(); MAX_IOAPICS];
    let mut gsis = 0;
    if madt.ioapics.is_empty() {
        return Err("no I/O APIC in the MADT");
    }
    for (slot, found) in ioapics.iter_mut().zip(madt.ioapics.iter()) {
        let mut io = IoApic {
            regs: map(u64::from(found.addr))?,
            gsi_base: found.gsi_base,
            inputs: 0,
        };
        let version = io_read(&io, 1);
        if version == u32::MAX || version & 0xff == 0 {
            return Err("an I/O APIC does not answer");
        }
        io.inputs = ((version >> 16) & 0xff) + 1;
        for pin in 0..io.inputs {
            io_write(&io, 0x10 + 2 * pin, RED_MASKED);
        }
        gsis = gsis.max(io.gsi_base + io.inputs).min(MAX_GSI);
        *slot = io;
    }
    let mut isa: [u32; 16] = core::array::from_fn(|i| i as u32);
    for o in madt.overrides.iter() {
        if o.bus == 0 && usize::from(o.source) < isa.len() {
            isa[usize::from(o.source)] = o.gsi;
        }
    }
    APIC.call_once(|| Apic {
        x2,
        regs,
        ioapics,
        gsis,
        isa,
    });
    init_cpu();
    Ok(())
}

pub fn is_ready() -> bool {
    APIC.get().is_some()
}

/// Enables this CPU's local APIC, its local interrupts masked and every priority let through.
pub fn init_cpu() {
    let a = apic();
    let base = rdmsr(MSR_APIC_BASE);
    let want = base | BASE_ENABLE | if a.x2 { BASE_X2APIC } else { 0 };
    if want != base {
        // SAFETY: enabling the APIC in the boot CPU's mode.
        unsafe { wrmsr(MSR_APIC_BASE, want) };
    }
    write(REG_TPR, 0);
    write(REG_SVR, 0x100 | VEC_SPURIOUS);
    write(REG_LVT_LINT0, LVT_MASKED);
    write(REG_LVT_ERROR, LVT_MASKED);
    write(REG_LVT_TIMER, LVT_MASKED | VEC_TIMER);
}

/// The timer's vector, for its LVT entry.
pub(super) fn timer_vector() -> u32 {
    VEC_TIMER
}

pub fn name() -> &'static str {
    if apic().x2 { "x2APIC" } else { "xAPIC" }
}

/// One past the highest interrupt id.
pub fn num_irqs() -> u32 {
    GSI_INTID + apic().gsis
}

/// The interrupt id of ISA line `irq` (0..16), after the MADT's overrides.
pub(super) fn isa_intid(irq: usize) -> u32 {
    GSI_INTID + apic().isa[irq]
}

fn vector_of(intid: u32) -> u32 {
    match intid {
        0..IPIS => VEC_IPI + intid,
        TIMER_INTID => VEC_TIMER,
        _ if (GSI_INTID..num_irqs()).contains(&intid) => VEC_GSI + (intid - GSI_INTID),
        _ if (MSI_INTID..MSI_INTID + MSI_COUNT).contains(&intid) => msi_vector(intid),
        _ => panic!("no vector for interrupt {intid}"),
    }
}

fn intid_of(vector: u32) -> Option<u32> {
    match vector {
        VEC_TIMER => Some(TIMER_INTID),
        v if (VEC_IPI..VEC_IPI + IPIS).contains(&v) => Some(v - VEC_IPI),
        v if (VEC_GSI..VEC_GSI + apic().gsis).contains(&v) => Some(GSI_INTID + v - VEC_GSI),
        v if (VEC_MSI..VEC_IPI).contains(&v) => Some(MSI_INTID + v - VEC_MSI),
        _ => None,
    }
}

/// The vector of message-signalled interrupt `intid`: the data of its message.
pub(super) fn msi_vector(intid: u32) -> u32 {
    VEC_MSI + (intid - MSI_INTID)
}

/// The address a device writes to interrupt the CPU with APIC id `dest` (physical, fixed
/// delivery, edge).
pub(super) fn msi_address(dest: u32) -> u64 {
    0xfee0_0000 | u64::from(dest & 0xff) << 12
}

/// Called by the IDT for a vector above the exceptions, interrupts masked.
pub(super) fn interrupt(vector: u32) {
    // Neither the APIC's spurious vector nor a masked 8259's gets an end-of-interrupt.
    if vector == VEC_SPURIOUS || (0x20..0x30).contains(&vector) {
        return;
    }
    let Some(intid) = intid_of(vector) else {
        crate::warn!("irq: unexpected vector {vector:#x}");
        write(REG_EOI, 0);
        return;
    };
    PENDING[percpu::id()].store(intid, Ordering::Relaxed);
    crate::irq::dispatch();
}

pub fn ack() -> Option<Ack> {
    let intid = PENDING[percpu::id()].swap(NONE, Ordering::Relaxed);
    (intid != NONE).then_some(Ack { intid })
}

pub fn eoi(_ack: Ack) {
    write(REG_EOI, 0);
}

/// Changes the low word of the redirection entry of `intid`, if it is an I/O APIC input, and
/// (with `dest`) its destination.
fn redirect(intid: u32, dest: Option<u32>, change: impl FnOnce(u32) -> u32) {
    let Some(gsi) = intid.checked_sub(GSI_INTID) else {
        return;
    };
    if intid >= MSI_INTID {
        return;
    }
    let io = apic()
        .ioapics
        .iter()
        .find(|io| (io.gsi_base..io.gsi_base + io.inputs).contains(&gsi))
        .unwrap_or_else(|| panic!("no I/O APIC input for interrupt {intid}"));
    let reg = 0x10 + 2 * (gsi - io.gsi_base);
    let _lock = IOAPIC_LOCK.lock();
    let low = (io_read(io, reg) & !0xff) | vector_of(intid);
    if let Some(d) = dest {
        io_write(io, reg + 1, d << 24);
    }
    io_write(io, reg, change(low));
}

/// This CPU's APIC id.
fn my_apic_id() -> u32 {
    __cpuid(1).ebx >> 24
}

fn set_masked(intid: u32, masked: bool) {
    if intid == TIMER_INTID {
        let lvt = read(REG_LVT_TIMER) & !LVT_MASKED;
        write(REG_LVT_TIMER, if masked { lvt | LVT_MASKED } else { lvt });
        // The deadline MSR must not be written before this store lands.
        // SAFETY: a barrier only.
        unsafe { asm!("mfence", options(nostack, preserves_flags)) };
        return;
    }
    redirect(intid, None, |low| {
        if masked {
            low | RED_MASKED
        } else {
            low & !RED_MASKED
        }
    });
}

/// Unmasks `intid` (IPIs are always on; the timer: on the calling CPU).
pub fn enable(intid: u32) {
    set_masked(intid, false);
}

pub fn disable(intid: u32) {
    set_masked(intid, true);
}

/// Edge (true) or level (false) triggered. Routes the input to the calling CPU.
pub fn set_trigger(intid: u32, edge: bool) {
    redirect(intid, Some(my_apic_id()), |low| {
        let low = low & !(RED_LEVEL | RED_ACTIVE_LOW);
        if edge {
            low
        } else {
            low | RED_LEVEL | RED_ACTIVE_LOW
        }
    });
}

/// Routes a device interrupt to CPU `cpu` (kernel CPU index).
pub fn set_target(intid: u32, cpu: usize) {
    redirect(intid, Some(percpu::get(cpu).hw_id() as u32), |low| low);
}

/// ICR low word: level "assert", and the delivery modes used.
const ICR_ASSERT: u32 = 0x4000;
const ICR_NMI: u32 = 0x400;
const ICR_INIT: u32 = 0x500;
const ICR_STARTUP: u32 = 0x600;

/// Sends a fixed interrupt with `vector` to the CPU with APIC id `dest`.
fn send(dest: u32, vector: u32) {
    command(dest, vector);
}

/// Sends a non-maskable interrupt to CPU `cpu` (kernel CPU index).
pub(super) fn send_nmi(cpu: usize) {
    command(percpu::get(cpu).hw_id() as u32, ICR_NMI);
}

/// The INIT that resets the CPU with APIC id `dest` into wait-for-SIPI.
pub(super) fn send_init(dest: u32) {
    command(dest, ICR_INIT);
}

/// The startup IPI: the CPU begins in real mode at physical `page << 12`.
pub(super) fn send_startup(dest: u32, page: u8) {
    command(dest, ICR_STARTUP | u32::from(page));
}

/// Writes the interrupt command register: physical destination `dest`, delivery as `what`.
fn command(dest: u32, what: u32) {
    let low = ICR_ASSERT | what;
    let saved = super::cpu::irq_save();
    if apic().x2 {
        // SAFETY: the x2APIC ICR; the fences make earlier stores visible to the target first.
        unsafe {
            asm!("mfence", "lfence", options(nostack, preserves_flags));
            wrmsr(
                MSR_X2APIC + (REG_ICR >> 4),
                (u64::from(dest) << 32) | u64::from(low),
            );
        }
    } else {
        while read(REG_ICR) & (1 << 12) != 0 {
            core::hint::spin_loop();
        }
        write(REG_ICR_HIGH, dest << 24);
        write(REG_ICR, low);
    }
    super::cpu::irq_restore(saved);
}

/// Raises a device interrupt by software (tests): its vector, sent to the CPU the input is
/// routed to.
#[cfg(feature = "selftest")]
pub fn set_pending(intid: u32) {
    let gsi = intid - GSI_INTID;
    let io = apic()
        .ioapics
        .iter()
        .find(|io| (io.gsi_base..io.gsi_base + io.inputs).contains(&gsi))
        .unwrap_or_else(|| panic!("no I/O APIC input for interrupt {intid}"));
    let dest = {
        let _lock = IOAPIC_LOCK.lock();
        io_read(io, 0x11 + 2 * (gsi - io.gsi_base)) >> 24
    };
    send(dest, vector_of(intid));
}

/// Sends the inter-processor interrupt `intid` to CPU `cpu` (kernel CPU index).
pub fn send_ipi(intid: u32, cpu: usize) {
    send(percpu::get(cpu).hw_id() as u32, vector_of(intid));
}
