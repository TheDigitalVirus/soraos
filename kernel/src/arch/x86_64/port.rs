//! x86 I/O ports, for the legacy devices: the 8259s and the PIT.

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
