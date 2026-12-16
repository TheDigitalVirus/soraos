//! Tempo do Core: relógio monotônico (TSC calibrado pelo timer) e relógio de
//! parede (RTC no boot + tempo monotônico).
//!
//! `init` precisa das interrupções ligadas (mede o TSC durante alguns ticks).
//! Sem TSC utilizável, cai para os ticks do timer (10 ms de resolução).

use core::sync::atomic::{AtomicU64, Ordering};

use crate::arch::apic;
use crate::drivers::rtc;
use crate::sched;

static TSC0: AtomicU64 = AtomicU64::new(0);
/// Ciclos de TSC por segundo (0 = usar ticks).
static TSC_HZ: AtomicU64 = AtomicU64::new(0);
/// Relógio de parede no instante `monotonic_ns() == 0`.
static BOOT_UNIX: AtomicU64 = AtomicU64::new(0);

/// Contador de ciclos bruto (para a linha do tempo do boot, `gate::report`).
pub fn rdtsc_raw() -> u64 {
    rdtsc()
}

/// Ciclos de TSC por segundo (0 antes da calibração, ou sem TSC utilizável).
pub fn tsc_hz() -> u64 {
    TSC_HZ.load(Ordering::Relaxed)
}

fn rdtsc() -> u64 {
    // SAFETY: `rdtsc` só lê o contador.
    unsafe { core::arch::x86_64::_rdtsc() }
}

/// Calibra o TSC e lê o RTC. Retorna (Hz do TSC, segundos Unix do RTC).
pub fn init() -> (u64, Option<u64>) {
    const TICKS: u64 = 10;
    // Alinha no começo de um tick para medir ticks inteiros.
    let t = apic::ticks();
    while apic::ticks() == t {
        core::hint::spin_loop();
    }
    let (c0, k0) = (rdtsc(), apic::ticks());
    sched::sleep_ticks(TICKS);
    let (c1, k1) = (rdtsc(), apic::ticks());
    let elapsed = k1.saturating_sub(k0).max(1);
    let hz = c1.saturating_sub(c0) * apic::HZ / elapsed;
    // Abaixo de 10 MHz o TSC não é confiável para isso.
    if hz >= 10_000_000 {
        TSC0.store(c0, Ordering::SeqCst);
        TSC_HZ.store(hz, Ordering::SeqCst);
    }
    let rtc = rtc::read_unix();
    if let Some(now) = rtc {
        let up = monotonic_ns() / 1_000_000_000;
        BOOT_UNIX.store(now.saturating_sub(up), Ordering::SeqCst);
    }
    (TSC_HZ.load(Ordering::SeqCst), rtc)
}

/// Nanossegundos desde a calibração (ou desde o boot, se por ticks).
pub fn monotonic_ns() -> u64 {
    match TSC_HZ.load(Ordering::Relaxed) {
        0 => apic::ticks() * (1_000_000_000 / apic::HZ),
        hz => {
            let cycles = rdtsc().saturating_sub(TSC0.load(Ordering::Relaxed));
            (cycles as u128 * 1_000_000_000 / hz as u128) as u64
        }
    }
}

/// Resolução de [`monotonic_ns`] em nanossegundos.
pub fn resolution_ns() -> u64 {
    match TSC_HZ.load(Ordering::Relaxed) {
        0 => 1_000_000_000 / apic::HZ,
        hz => (1_000_000_000 / hz).max(1),
    }
}

/// (segundos, nanossegundos) desde 1970-01-01 UTC; (0, 0) sem RTC.
pub fn wall() -> (u64, u32) {
    let boot = BOOT_UNIX.load(Ordering::Relaxed);
    if boot == 0 {
        return (0, 0);
    }
    let ns = monotonic_ns();
    (boot + ns / 1_000_000_000, (ns % 1_000_000_000) as u32)
}
