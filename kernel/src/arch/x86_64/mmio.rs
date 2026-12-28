//! Single-instruction device loads and stores: plain `mov`s.

use core::arch::asm;

/// # Safety
/// `a` must be a mapped device address, aligned to the access size.
#[inline(always)]
pub unsafe fn read8(a: usize) -> u8 {
    let v: u8;
    // SAFETY: the caller's contract.
    unsafe {
        asm!("mov {0}, byte ptr [{1}]", out(reg_byte) v, in(reg) a, options(nostack, preserves_flags))
    };
    v
}

/// # Safety
/// As in `read8`.
#[inline(always)]
pub unsafe fn write8(a: usize, val: u8) {
    // SAFETY: the caller's contract.
    unsafe {
        asm!("mov byte ptr [{1}], {0}", in(reg_byte) val, in(reg) a, options(nostack, preserves_flags))
    };
}

/// # Safety
/// `a` must be a mapped device address, aligned to the access size.
#[inline(always)]
pub unsafe fn read16(a: usize) -> u16 {
    let v: u16;
    // SAFETY: the caller's contract.
    unsafe {
        asm!("mov {0:x}, word ptr [{1}]", out(reg) v, in(reg) a, options(nostack, preserves_flags))
    };
    v
}

/// # Safety
/// As in `read16`.
#[inline(always)]
pub unsafe fn write16(a: usize, val: u16) {
    // SAFETY: the caller's contract.
    unsafe {
        asm!("mov word ptr [{1}], {0:x}", in(reg) val, in(reg) a, options(nostack, preserves_flags))
    };
}

/// # Safety
/// `a` must be a mapped device address, aligned to the access size.
#[inline(always)]
pub unsafe fn read32(a: usize) -> u32 {
    let v: u32;
    // SAFETY: the caller's contract.
    unsafe {
        asm!("mov {0:e}, dword ptr [{1}]", out(reg) v, in(reg) a, options(nostack, preserves_flags))
    };
    v
}

/// # Safety
/// As in `read32`.
#[inline(always)]
pub unsafe fn write32(a: usize, val: u32) {
    // SAFETY: the caller's contract.
    unsafe {
        asm!("mov dword ptr [{1}], {0:e}", in(reg) val, in(reg) a, options(nostack, preserves_flags))
    };
}

/// # Safety
/// `a` must be a mapped device address, aligned to the access size.
#[inline(always)]
pub unsafe fn read64(a: usize) -> u64 {
    let v: u64;
    // SAFETY: the caller's contract.
    unsafe {
        asm!("mov {0}, qword ptr [{1}]", out(reg) v, in(reg) a, options(nostack, preserves_flags))
    };
    v
}

/// # Safety
/// As in `read64`.
#[inline(always)]
pub unsafe fn write64(a: usize, val: u64) {
    // SAFETY: the caller's contract.
    unsafe {
        asm!("mov qword ptr [{1}], {0}", in(reg) val, in(reg) a, options(nostack, preserves_flags))
    };
}
