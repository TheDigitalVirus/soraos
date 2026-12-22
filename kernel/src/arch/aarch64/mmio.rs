//! Single-instruction device loads and stores (see `mm::mmio`): `ldr`/`str` with a plain base
//! register, so a hypervisor that emulates the access gets a valid syndrome (ISV=1).

use core::arch::asm;

/// # Safety
/// `a` must be a mapped device address, aligned to the access size.
#[inline(always)]
pub unsafe fn read8(a: usize) -> u8 {
    let v: u32;
    // SAFETY: the caller's contract.
    unsafe { asm!("ldrb {0:w}, [{1}]", out(reg) v, in(reg) a, options(nostack, preserves_flags)) };
    v as u8
}

/// # Safety
/// As in `read8`.
#[inline(always)]
pub unsafe fn write8(a: usize, val: u8) {
    // SAFETY: the caller's contract.
    unsafe {
        asm!("strb {0:w}, [{1}]", in(reg) val as u32, in(reg) a, options(nostack, preserves_flags))
    };
}

/// # Safety
/// `a` must be a mapped device address, aligned to the access size.
#[inline(always)]
pub unsafe fn read16(a: usize) -> u16 {
    let v: u32;
    // SAFETY: the caller's contract.
    unsafe { asm!("ldrh {0:w}, [{1}]", out(reg) v, in(reg) a, options(nostack, preserves_flags)) };
    v as u16
}

/// # Safety
/// As in `read16`.
#[inline(always)]
pub unsafe fn write16(a: usize, val: u16) {
    // SAFETY: the caller's contract.
    unsafe {
        asm!("strh {0:w}, [{1}]", in(reg) val as u32, in(reg) a, options(nostack, preserves_flags))
    };
}

/// # Safety
/// `a` must be a mapped device address, aligned to the access size.
#[inline(always)]
pub unsafe fn read32(a: usize) -> u32 {
    let v: u32;
    // SAFETY: the caller's contract.
    unsafe { asm!("ldr {0:w}, [{1}]", out(reg) v, in(reg) a, options(nostack, preserves_flags)) };
    v
}

/// # Safety
/// As in `read32`.
#[inline(always)]
pub unsafe fn write32(a: usize, val: u32) {
    // SAFETY: the caller's contract.
    unsafe { asm!("str {0:w}, [{1}]", in(reg) val, in(reg) a, options(nostack, preserves_flags)) };
}

/// # Safety
/// `a` must be a mapped device address, aligned to the access size.
#[inline(always)]
pub unsafe fn read64(a: usize) -> u64 {
    let v: u64;
    // SAFETY: the caller's contract.
    unsafe { asm!("ldr {0}, [{1}]", out(reg) v, in(reg) a, options(nostack, preserves_flags)) };
    v
}

/// # Safety
/// As in `read64`.
#[inline(always)]
pub unsafe fn write64(a: usize, val: u64) {
    // SAFETY: the caller's contract.
    unsafe { asm!("str {0}, [{1}]", in(reg) val, in(reg) a, options(nostack, preserves_flags)) };
}
