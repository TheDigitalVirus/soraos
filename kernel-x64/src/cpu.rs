//! CPU instructions the kernel uses in several places.

use core::arch::asm;

pub fn rdmsr(msr: u32) -> u64 {
    let (lo, hi): (u32, u32);
    // SAFETY: callers read architectural MSRs the CPU reports (NX, APIC) and nothing else.
    unsafe {
        asm!("rdmsr", in("ecx") msr, out("eax") lo, out("edx") hi, options(nomem, nostack, preserves_flags))
    };
    (u64::from(hi) << 32) | u64::from(lo)
}

pub fn wrmsr(msr: u32, v: u64) {
    // SAFETY: callers write only EFER.NXE, the APIC base/x2APIC registers and the TSC deadline,
    // after checking the CPU has them.
    unsafe {
        asm!("wrmsr", in("ecx") msr, in("eax") v as u32, in("edx") (v >> 32) as u32, options(nomem, nostack, preserves_flags))
    };
}

/// Time-stamp counter, ordered after earlier instructions.
pub fn rdtsc() -> u64 {
    let (lo, hi): (u32, u32);
    // SAFETY: `lfence; rdtsc` only reads the counter.
    unsafe {
        asm!("lfence", "rdtsc", out("eax") lo, out("edx") hi, options(nomem, nostack, preserves_flags))
    };
    (u64::from(hi) << 32) | u64::from(lo)
}

pub fn mfence() {
    // SAFETY: a fence.
    unsafe { asm!("mfence", options(nostack, preserves_flags)) };
}

/// Which of SMEP (the kernel never executes user pages) and SMAP (it never touches them without
/// `stac`) this CPU has.
pub fn user_protections() -> (bool, bool) {
    use core::arch::x86_64::{__cpuid, __cpuid_count};
    if __cpuid(0).eax < 7 {
        return (false, false);
    }
    let b = __cpuid_count(7, 0).ebx;
    (b & (1 << 7) != 0, b & (1 << 20) != 0)
}

/// Turns on whatever `user_protections` reports, on the calling CPU; returns the same pair.
pub fn enable_user_protections() -> (bool, bool) {
    let (smep, smap) = user_protections();
    let mut cr4: u64;
    // SAFETY: reading CR4 has no side effects.
    unsafe { asm!("mov {}, cr4", out(reg) cr4, options(nomem, nostack, preserves_flags)) };
    if smep {
        cr4 |= 1 << 20;
    }
    if smap {
        cr4 |= 1 << 21;
    }
    // SAFETY: only bits the CPU reported as supported are set; they restrict ring 0, never widen it.
    unsafe { asm!("mov cr4, {}", in(reg) cr4, options(nomem, nostack, preserves_flags)) };
    (smep, smap)
}
