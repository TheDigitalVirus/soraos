//! The local APIC timer (P2.4): calibrated against the PIT, driven in TSC-deadline mode when the
//! CPU has it (KVM, real hardware) and one-shot mode otherwise (TCG). Always armed as a single
//! shot; the periodic self-test re-arms from the handler.

use core::arch::asm;
use core::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};

use crate::apic::{self, LVT_MASKED, TIMER_VECTOR};
use crate::cpu::{mfence, rdtsc, wrmsr};
use crate::{io, serial::halt};

const MSR_TSC_DEADLINE: u32 = 0x6e0;
/// PIT input clock and the count for a 10 ms gate (11932 / 1193182 Hz).
const PIT_HZ: u64 = 1_193_182;
const PIT_COUNT: u16 = 11932;
/// LAPIC divider /16 (register value 3).
const DIVIDE_16: u32 = 3;

static TSC_HZ: AtomicU64 = AtomicU64::new(0);
static LAPIC_HZ: AtomicU64 = AtomicU64::new(0);
static DEADLINE: AtomicBool = AtomicBool::new(false);

static PERIOD_NS: AtomicU64 = AtomicU64::new(0);
static LIMIT: AtomicU64 = AtomicU64::new(0);
static TICKS: AtomicU64 = AtomicU64::new(0);
const MAX_STAMPS: usize = 64;
static STAMPS: [AtomicU64; MAX_STAMPS] = [const { AtomicU64::new(0) }; MAX_STAMPS];

pub struct Calibration {
    pub tsc_hz: u64,
    /// Decrement rate of the LAPIC counter at divide-by-16.
    pub lapic_hz: u64,
    pub deadline: bool,
}

fn fatal(msg: &str) -> ! {
    say!("kernel: timer: {}", msg);
    halt()
}

/// Measures the TSC and the LAPIC counter over one 10 ms gate of PIT channel 2, sets the timer
/// mode and leaves the timer stopped.
pub fn init() -> Calibration {
    let deadline = core::arch::x86_64::__cpuid(1).ecx & (1 << 24) != 0;

    apic::write(apic::REG_TIMER_DIV, DIVIDE_16);
    apic::write(apic::REG_LVT_TIMER, LVT_MASKED | TIMER_VECTOR as u32);

    let saved = io::inb(0x61);
    io::outb(0x61, saved & !0x03); // gate off, speaker off
    io::outb(0x43, 0xb0); // channel 2, lobyte/hibyte, mode 0, binary
    io::outb(0x42, PIT_COUNT as u8);
    io::outb(0x42, (PIT_COUNT >> 8) as u8);
    apic::write(apic::REG_TIMER_INIT, u32::MAX);
    io::outb(0x61, (saved & !0x02) | 0x01); // gate on: counting starts
    let (t0, c0) = (rdtsc(), apic::read(apic::REG_TIMER_CUR));
    let mut spins = 0u32;
    while io::inb(0x61) & 0x20 == 0 {
        spins += 1;
        if spins > 50_000_000 {
            io::outb(0x61, saved);
            fatal("FAILED: the PIT gate never finished");
        }
    }
    let (t1, c1) = (rdtsc(), apic::read(apic::REG_TIMER_CUR));
    apic::write(apic::REG_TIMER_INIT, 0);
    io::outb(0x61, saved);

    let per_s =
        |delta: u64| (u128::from(delta) * u128::from(PIT_HZ) / u128::from(PIT_COUNT)) as u64;
    let tsc_hz = per_s(t1.wrapping_sub(t0));
    let lapic_hz = per_s(u64::from(c0.wrapping_sub(c1)));
    if !(100_000_000..=10_000_000_000).contains(&tsc_hz)
        || !(100_000..=10_000_000_000).contains(&lapic_hz)
    {
        say!(
            "kernel: timer: FAILED: implausible calibration (tsc {} Hz, lapic {} Hz)",
            tsc_hz,
            lapic_hz
        );
        halt()
    }
    TSC_HZ.store(tsc_hz, Relaxed);
    LAPIC_HZ.store(lapic_hz, Relaxed);
    DEADLINE.store(deadline, Relaxed);
    if deadline {
        apic::write(apic::REG_LVT_TIMER, (2 << 17) | TIMER_VECTOR as u32);
        mfence(); // the LVT write (MMIO) must land before the deadline MSR is used
    } else {
        apic::write(apic::REG_LVT_TIMER, TIMER_VECTOR as u32);
    }
    Calibration {
        tsc_hz,
        lapic_hz,
        deadline,
    }
}

fn ns_to_ticks(ns: u64, hz: u64) -> u64 {
    (u128::from(ns) * u128::from(hz) / 1_000_000_000) as u64
}

/// Fires the timer interrupt once, `ns` from now.
pub fn arm_ns(ns: u64) {
    if DEADLINE.load(Relaxed) {
        wrmsr(
            MSR_TSC_DEADLINE,
            rdtsc() + ns_to_ticks(ns, TSC_HZ.load(Relaxed)).max(1),
        );
    } else {
        let n = ns_to_ticks(ns, LAPIC_HZ.load(Relaxed)).clamp(1, u64::from(u32::MAX));
        apic::write(apic::REG_TIMER_INIT, n as u32);
    }
}

pub fn stop() {
    apic::write(apic::REG_LVT_TIMER, LVT_MASKED | TIMER_VECTOR as u32);
    if DEADLINE.load(Relaxed) {
        wrmsr(MSR_TSC_DEADLINE, 0);
    } else {
        apic::write(apic::REG_TIMER_INIT, 0);
    }
}

/// Called from the interrupt path for `TIMER_VECTOR`.
pub fn irq() {
    let i = TICKS.fetch_add(1, Relaxed) as usize;
    if i < MAX_STAMPS {
        STAMPS[i].store(rdtsc(), Relaxed);
    }
    apic::eoi();
    let period = PERIOD_NS.load(Relaxed);
    if period != 0 && (i as u64 + 1) < LIMIT.load(Relaxed) {
        arm_ns(period);
    }
}

/// Runs `count` ticks of `period_ns` with interrupts on and checks them against the TSC: no tick
/// may come early (that would mean a wrong calibration); the mean may be late (the emulator can
/// stall) but not absurdly so. Returns (min, mean) interval in microseconds.
pub fn selftest(period_ns: u64, count: usize) -> (u64, u64) {
    assert!((2..=MAX_STAMPS).contains(&count));
    TICKS.store(0, Relaxed);
    PERIOD_NS.store(period_ns, Relaxed);
    LIMIT.store(count as u64, Relaxed);
    let start = rdtsc();
    arm_ns(period_ns);
    while TICKS.load(Relaxed) < count as u64 {
        // SAFETY: `sti; hlt` sleeps until an interrupt (the timer); the handler is installed and
        // returns here. Interrupts go off again below.
        unsafe { asm!("sti", "hlt") };
    }
    // SAFETY: back to the kernel's normal state, interrupts off.
    unsafe { asm!("cli") };
    stop();
    PERIOD_NS.store(0, Relaxed);

    let tsc_hz = TSC_HZ.load(Relaxed);
    let us = |d: u64| (u128::from(d) * 1_000_000 / u128::from(tsc_hz)) as u64;
    let mut prev = start;
    let (mut min, mut total) = (u64::MAX, 0u64);
    for s in STAMPS.iter().take(count) {
        let t = s.load(Relaxed);
        let d = us(t.wrapping_sub(prev));
        min = min.min(d);
        total += d;
        prev = t;
    }
    let mean = total / count as u64;
    let want = period_ns / 1000;
    if min < want * 9 / 10 || mean > want * 4 {
        say!(
            "kernel: timer: FAILED: {} ticks of {} us came at min {} us, mean {} us",
            count,
            want,
            min,
            mean
        );
        halt()
    }
    (min, mean)
}
