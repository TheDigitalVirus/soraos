//! x86 I/O ports: the legacy devices (the 8259s, the PIT) and power management.

use core::arch::asm;

/// # Safety
/// Writing `v` to `port` must be harmless to memory safety.
pub unsafe fn outb(port: u16, v: u8) {
    // SAFETY: the caller's contract.
    unsafe { asm!("out dx, al", in("dx") port, in("al") v, options(nostack, preserves_flags)) };
}

/// # Safety
/// Reading `port` must be harmless to memory safety.
pub unsafe fn inb(port: u16) -> u8 {
    let v: u8;
    // SAFETY: the caller's contract.
    unsafe { asm!("in al, dx", out("al") v, in("dx") port, options(nostack, preserves_flags)) };
    v
}

/// # Safety
/// Writing `v` to `port` must be harmless to memory safety.
pub unsafe fn outw(port: u16, v: u16) {
    // SAFETY: the caller's contract.
    unsafe { asm!("out dx, ax", in("dx") port, in("ax") v, options(nostack, preserves_flags)) };
}

/// # Safety
/// Reading `port` must be harmless to memory safety.
pub unsafe fn inw(port: u16) -> u16 {
    let v: u16;
    // SAFETY: the caller's contract.
    unsafe { asm!("in ax, dx", out("ax") v, in("dx") port, options(nostack, preserves_flags)) };
    v
}
