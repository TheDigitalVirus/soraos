//! The one-shot timer and the monotonic counter. Calibration and the APIC timer are still only
//! in `kernel-x64`.

use core::arch::x86_64::{_mm_lfence, _rdtsc};

use super::Firmware;
use crate::dtb::IrqSpec;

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

pub fn frequency() -> u64 {
    missing!("TSC calibration")
}

pub fn set_deadline(_ticks: u64) {
    missing!("one-shot timer")
}

pub fn disarm() {
    missing!("one-shot timer")
}

pub fn deny_el0_access() {
    missing!("per-CPU timer setup")
}

pub fn interrupt(_firmware: &Firmware) -> IrqSpec {
    missing!("timer interrupt")
}
