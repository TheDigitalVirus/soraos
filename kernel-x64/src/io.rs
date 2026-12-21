//! x86 port I/O.

use core::arch::asm;

pub fn outb(port: u16, v: u8) {
    // SAFETY: a port write; callers pass ports of devices the kernel owns (PIC, PIT, COM1).
    unsafe {
        asm!("out dx, al", in("dx") port, in("al") v, options(nomem, nostack, preserves_flags))
    };
}

pub fn inb(port: u16) -> u8 {
    let v: u8;
    // SAFETY: a port read; see `outb`.
    unsafe {
        asm!("in al, dx", in("dx") port, out("al") v, options(nomem, nostack, preserves_flags))
    };
    v
}

/// A short delay for slow legacy chips: a write to the unused POST port takes about a microsecond.
pub fn wait() {
    outb(0x80, 0);
}
