//! Local APIC, I/O APIC and the legacy 8259 PIC (P2.4).
//!
//! The 8259s are remapped out of the exception range and masked; every I/O APIC input starts
//! masked (routing comes with the drivers that need it); the local APIC is enabled with a
//! spurious vector and its local interrupts masked. It runs in whichever mode the firmware left
//! it in: xAPIC (MMIO, mapped uncached by `paging::map_mmio`) or x2APIC (MSRs).

use core::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};

use crate::cpu::{rdmsr, wrmsr};
use crate::serial::halt;
use crate::{io, paging};

pub const TIMER_VECTOR: u64 = 0x40;
pub const SPURIOUS_VECTOR: u64 = 0xff;

const MSR_APIC_BASE: u32 = 0x1b;
const BASE_ENABLE: u64 = 1 << 11;
const BASE_X2APIC: u64 = 1 << 10;
const MSR_X2APIC: u32 = 0x800;

pub const REG_ID: u32 = 0x20;
pub const REG_EOI: u32 = 0xb0;
pub const REG_SVR: u32 = 0xf0;
pub const REG_ESR: u32 = 0x280;
pub const REG_LVT_TIMER: u32 = 0x320;
pub const REG_LVT_LINT0: u32 = 0x350;
pub const REG_LVT_ERROR: u32 = 0x370;
pub const REG_TIMER_INIT: u32 = 0x380;
pub const REG_TIMER_CUR: u32 = 0x390;
pub const REG_TIMER_DIV: u32 = 0x3e0;
pub const LVT_MASKED: u32 = 1 << 16;

static BASE: AtomicU64 = AtomicU64::new(0);
static X2APIC: AtomicBool = AtomicBool::new(false);

fn fatal(msg: &str) -> ! {
    say!("kernel: apic: {}", msg);
    halt()
}

pub fn read(reg: u32) -> u32 {
    if X2APIC.load(Relaxed) {
        rdmsr(MSR_X2APIC + (reg >> 4)) as u32
    } else {
        // SAFETY: the register page is mapped uncached by `init`; 32-bit aligned access.
        unsafe { ((BASE.load(Relaxed) + u64::from(reg)) as *const u32).read_volatile() }
    }
}

pub fn write(reg: u32, v: u32) {
    if X2APIC.load(Relaxed) {
        wrmsr(MSR_X2APIC + (reg >> 4), u64::from(v));
    } else {
        // SAFETY: as `read`.
        unsafe { ((BASE.load(Relaxed) + u64::from(reg)) as *mut u32).write_volatile(v) }
    }
}

/// End of interrupt for the one in service.
pub fn eoi() {
    write(REG_EOI, 0);
}

/// Remaps the two 8259s to vectors 0x20..0x2f (away from the exceptions) and masks every line.
fn pic_mask() {
    io::outb(0x20, 0x11);
    io::wait();
    io::outb(0xa0, 0x11);
    io::wait();
    io::outb(0x21, 0x20);
    io::wait();
    io::outb(0xa1, 0x28);
    io::wait();
    io::outb(0x21, 4);
    io::wait();
    io::outb(0xa1, 2);
    io::wait();
    io::outb(0x21, 1);
    io::wait();
    io::outb(0xa1, 1);
    io::wait();
    io::outb(0x21, 0xff);
    io::outb(0xa1, 0xff);
}

pub struct Info {
    pub x2apic: bool,
    pub apic_id: u32,
    pub ioapic_version: u32,
    pub ioapic_inputs: u32,
}

fn ioapic_read(base: u64, reg: u32) -> u32 {
    // SAFETY: the I/O APIC page is mapped uncached by `init`: IOREGSEL at +0, IOWIN at +0x10.
    unsafe {
        (base as *mut u32).write_volatile(reg);
        ((base + 0x10) as *const u32).read_volatile()
    }
}

fn ioapic_write(base: u64, reg: u32, v: u32) {
    // SAFETY: as `ioapic_read`.
    unsafe {
        (base as *mut u32).write_volatile(reg);
        ((base + 0x10) as *mut u32).write_volatile(v);
    }
}

/// This CPU's local APIC id.
pub fn id() -> u32 {
    let v = read(REG_ID);
    if X2APIC.load(Relaxed) { v } else { v >> 24 }
}

/// Enables this CPU's local APIC (spurious vector, local interrupts masked). The boot CPU calls
/// it from `init`, every other CPU when it comes up (after `INIT` its APIC may be back in xAPIC
/// mode, so x2APIC is switched on again first).
pub fn init_local() {
    let b = rdmsr(MSR_APIC_BASE);
    let want = if X2APIC.load(Relaxed) {
        b | BASE_ENABLE | BASE_X2APIC
    } else {
        b | BASE_ENABLE
    };
    if want != b {
        wrmsr(MSR_APIC_BASE, want);
    }
    write(REG_SVR, 0x100 | SPURIOUS_VECTOR as u32);
    write(REG_LVT_LINT0, LVT_MASKED);
    write(REG_LVT_ERROR, LVT_MASKED);
    write(REG_LVT_TIMER, LVT_MASKED | TIMER_VECTOR as u32);
    write(REG_ESR, 0);
}

pub const ICR_INIT: u32 = 0x4500;
pub const ICR_STARTUP: u32 = 0x4600;
/// Fixed delivery, level "assert": OR the vector into it.
pub const ICR_FIXED: u32 = 0x4000;

/// Sends an inter-processor interrupt to the CPU with APIC id `dest`; `low` is the low ICR word.
pub fn send_ipi(dest: u32, low: u32) {
    if X2APIC.load(Relaxed) {
        wrmsr(0x830, (u64::from(dest) << 32) | u64::from(low));
        return;
    }
    let idle = || {
        for _ in 0..1_000_000 {
            if read(0x300) & (1 << 12) == 0 {
                return;
            }
            core::hint::spin_loop();
        }
        fatal("the ICR never became idle");
    };
    idle();
    write(0x310, dest << 24);
    write(0x300, low);
    idle();
}

/// Brings the interrupt controllers to a known quiet state. `lapic` and `ioapic` are the
/// physical addresses the MADT gave.
pub fn init(lapic: u64, ioapic: u64) -> Info {
    pic_mask();

    let b = rdmsr(MSR_APIC_BASE);
    let x2 = b & BASE_X2APIC != 0;
    if b & BASE_ENABLE == 0 {
        wrmsr(MSR_APIC_BASE, b | BASE_ENABLE);
    }
    if !x2 {
        let msr_base = b & 0xffff_ffff_ffff_f000;
        if msr_base != lapic {
            say!(
                "kernel: apic: MADT says the local APIC is at {:#x}, the CPU says {:#x}",
                lapic,
                msr_base
            );
            halt()
        }
        paging::map_mmio(lapic, 0x1000);
    }
    BASE.store(lapic, Relaxed);
    X2APIC.store(x2, Relaxed);
    init_local();
    let apic_id = id();

    if ioapic == 0 {
        fatal("no I/O APIC in the MADT");
    }
    paging::map_mmio(ioapic, 0x1000);
    let ver = ioapic_read(ioapic, 1);
    let inputs = ((ver >> 16) & 0xff) + 1;
    if ver & 0xff == 0 || ver == u32::MAX {
        fatal("the I/O APIC does not answer");
    }
    for i in 0..inputs {
        ioapic_write(ioapic, 0x10 + 2 * i, LVT_MASKED);
    }
    Info {
        x2apic: x2,
        apic_id,
        ioapic_version: ver & 0xff,
        ioapic_inputs: inputs,
    }
}
