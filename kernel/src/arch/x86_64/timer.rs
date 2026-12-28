//! The monotonic counter (the TSC, taken to be invariant) and the one-shot timer of the local
//! APIC: TSC-deadline mode where the CPU has it, one-shot count otherwise (TCG). Both rates are
//! measured against the PIT.

use core::arch::asm;
use core::arch::x86_64::{__cpuid, _mm_lfence, _rdtsc};
use core::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use super::Firmware;
use super::irqchip::{self, LVT_MASKED};
use super::port::{inb, outb};
use crate::dtb::{IrqSpec, Trigger};

const MSR_TSC_DEADLINE: u32 = 0x6e0;
const PIT_HZ: u64 = 1_193_182;
/// 10 ms of the PIT.
const PIT_GATE: u16 = 11932;
/// The APIC timer counts the bus clock divided by 16.
const DIVIDE_16: u32 = 3;
const CR4_TSD: u64 = 1 << 2;

static TSC_HZ: AtomicU64 = AtomicU64::new(0);
static APIC_HZ: AtomicU64 = AtomicU64::new(0);
static DEADLINE: AtomicBool = AtomicBool::new(false);

/// The time-stamp counter, ordered after earlier loads.
#[inline(always)]
pub fn counter() -> u64 {
    // SAFETY: LFENCE and RDTSC have no side effects.
    unsafe {
        _mm_lfence();
        _rdtsc()
    }
}

#[cfg(feature = "selftest")]
#[inline(always)]
pub fn counter_unordered() -> u64 {
    // SAFETY: as in `counter`.
    unsafe { _rdtsc() }
}

/// Runs `start`, waits one gate of PIT channel 2, runs `end`.
fn pit_gate<A, B>(start: impl FnOnce() -> A, end: impl FnOnce() -> B) -> (A, B) {
    // SAFETY: channel 2 drives only the speaker, which stays off.
    unsafe {
        let saved = inb(0x61);
        outb(0x61, saved & !0x03);
        outb(0x43, 0xb0); // channel 2, low/high byte, mode 0
        outb(0x42, PIT_GATE as u8);
        outb(0x42, (PIT_GATE >> 8) as u8);
        outb(0x61, (saved & !0x02) | 0x01); // gate on: counting starts
        let a = start();
        let mut spins = 0u32;
        while inb(0x61) & 0x20 == 0 {
            spins += 1;
            assert!(spins < 50_000_000, "timer: the PIT gate never finished");
        }
        let b = end();
        outb(0x61, saved);
        (a, b)
    }
}

/// The median of three gates: a stall of the emulator or an SMI around one of the reads
/// stretches or shrinks that measurement only.
fn median(mut gate: impl FnMut() -> u64) -> u64 {
    let mut d = [gate(), gate(), gate()];
    d.sort_unstable();
    d[1]
}

fn per_second(delta: u64) -> u64 {
    (u128::from(delta) * u128::from(PIT_HZ) / u128::from(PIT_GATE)) as u64
}

/// Measures the TSC (boot CPU, first thing: the clock and the log stamps use it).
pub fn calibrate() {
    let hz = per_second(median(|| {
        let (t0, t1) = pit_gate(counter, counter);
        t1.wrapping_sub(t0)
    }));
    assert!(
        (100_000_000..=10_000_000_000).contains(&hz),
        "timer: implausible TSC rate {hz} Hz"
    );
    TSC_HZ.store(hz, Ordering::Relaxed);
    // CPUID leaf 1, ECX bit 24.
    DEADLINE.store(__cpuid(1).ecx & (1 << 24) != 0, Ordering::Relaxed);
}

/// Counter frequency in Hz (0 before `calibrate`).
pub fn frequency() -> u64 {
    TSC_HZ.load(Ordering::Relaxed)
}

/// The APIC timer's rate and mode, for the boot log.
#[cfg(feature = "selftest")]
pub(super) fn apic_clock() -> (u64, &'static str) {
    let mode = if DEADLINE.load(Ordering::Relaxed) {
        "tsc-deadline"
    } else {
        "one-shot"
    };
    (APIC_HZ.load(Ordering::Relaxed), mode)
}

/// Arms the timer to fire when the counter reaches `ticks` (absolute).
#[inline]
pub fn set_deadline(ticks: u64) {
    if DEADLINE.load(Ordering::Relaxed) {
        // SAFETY: the deadline MSR, which the CPUID bit announced; 0 would disarm.
        unsafe { irqchip::wrmsr(MSR_TSC_DEADLINE, ticks.max(1)) };
    } else {
        // Rounded up so as not to fire early; a longer wait than the counter holds fires
        // early, and the generic layer arms it again.
        let delta = u128::from(ticks.saturating_sub(counter()));
        let count = (delta * u128::from(APIC_HZ.load(Ordering::Relaxed)))
            .div_ceil(u128::from(TSC_HZ.load(Ordering::Relaxed).max(1)));
        let count = count.clamp(1, u128::from(u32::MAX)) as u32;
        irqchip::write(irqchip::REG_TIMER_INIT, count);
    }
}

/// Stops the timer.
#[inline]
pub fn disarm() {
    if DEADLINE.load(Ordering::Relaxed) {
        // SAFETY: as in `set_deadline`.
        unsafe { irqchip::wrmsr(MSR_TSC_DEADLINE, 0) };
    } else {
        irqchip::write(irqchip::REG_TIMER_INIT, 0);
    }
}

/// Per-CPU setup, after the local APIC is on: the timer's mode (left masked), and no TSC for
/// user space (`CR4.TSD`; it reads time through `CLOCK_GET`).
pub fn deny_el0_access() {
    let vector = irqchip::timer_vector();
    irqchip::write(irqchip::REG_TIMER_DIVIDE, DIVIDE_16);
    if APIC_HZ.load(Ordering::Relaxed) == 0 {
        // The boot CPU measures the APIC's rate, the same on all CPUs.
        irqchip::write(irqchip::REG_LVT_TIMER, LVT_MASKED | vector);
        let hz = per_second(median(|| {
            let (c0, c1) = pit_gate(
                || {
                    irqchip::write(irqchip::REG_TIMER_INIT, u32::MAX);
                    irqchip::read(irqchip::REG_TIMER_CURRENT)
                },
                || irqchip::read(irqchip::REG_TIMER_CURRENT),
            );
            irqchip::write(irqchip::REG_TIMER_INIT, 0);
            u64::from(c0.wrapping_sub(c1))
        }));
        assert!(
            (100_000..=10_000_000_000).contains(&hz),
            "timer: implausible APIC timer rate {hz} Hz"
        );
        APIC_HZ.store(hz, Ordering::Relaxed);
    }
    let mode = if DEADLINE.load(Ordering::Relaxed) {
        2 << 17
    } else {
        0
    };
    irqchip::write(irqchip::REG_LVT_TIMER, LVT_MASKED | mode | vector);
    // SAFETY: CR4.TSD only takes RDTSC away from ring 3; the fence orders the LVT store
    // before the first write of the deadline MSR.
    unsafe {
        asm!("mfence", "mov {t}, cr4", "or {t}, {tsd}", "mov cr4, {t}",
            t = out(reg) _, tsd = in(reg) CR4_TSD, options(nostack));
    }
}

/// The interrupt of the one-shot timer.
pub fn interrupt(_firmware: &Firmware) -> IrqSpec {
    IrqSpec {
        intid: irqchip::TIMER_INTID,
        trigger: Trigger::Edge,
    }
}
