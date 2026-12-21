//! COM1 (16550) output and the `say!` macro.

use core::fmt::{self, Write};
use core::sync::atomic::{AtomicBool, Ordering};

const COM1: u16 = 0x3f8;

unsafe fn outb(port: u16, v: u8) {
    // SAFETY: plain port I/O; the kernel owns the machine.
    unsafe { core::arch::asm!("out dx, al", in("dx") port, in("al") v, options(nomem, nostack)) };
}

unsafe fn inb(port: u16) -> u8 {
    let v: u8;
    // SAFETY: as above.
    unsafe { core::arch::asm!("in al, dx", out("al") v, in("dx") port, options(nomem, nostack)) };
    v
}

pub fn init() {
    // SAFETY: COM1 init, 115200 8N1, FIFO on, interrupts off.
    unsafe {
        outb(COM1 + 1, 0x00);
        outb(COM1 + 3, 0x80);
        outb(COM1, 0x01);
        outb(COM1 + 1, 0x00);
        outb(COM1 + 3, 0x03);
        outb(COM1 + 2, 0xc7);
        outb(COM1 + 4, 0x0b);
    }
}

pub fn put(b: u8) {
    // SAFETY: as above; the wait is bounded so a machine without COM1 cannot hang us.
    unsafe {
        let mut spins = 0u32;
        while inb(COM1 + 5) & 0x20 == 0 && spins < 100_000 {
            spins += 1;
        }
        outb(COM1, b);
    }
}

pub struct Com1;

impl Write for Com1 {
    fn write_str(&mut self, s: &str) -> fmt::Result {
        for b in s.bytes() {
            if b == b'\n' {
                put(b'\r');
            }
            put(b);
        }
        Ok(())
    }
}

static LINE: AtomicBool = AtomicBool::new(false);

/// One whole line, written under a lock so lines from different CPUs do not interleave. Not for
/// interrupt handlers (none print).
pub fn print(args: fmt::Arguments<'_>) {
    while LINE
        .compare_exchange_weak(false, true, Ordering::Acquire, Ordering::Relaxed)
        .is_err()
    {
        core::hint::spin_loop();
    }
    let _ = Com1.write_fmt(args);
    let _ = Com1.write_str("\n");
    LINE.store(false, Ordering::Release);
}

/// For the panic path: a CPU that died holding the line lock must not silence the report.
pub fn break_lock() {
    LINE.store(false, Ordering::Release);
}

macro_rules! say {
    ($($a:tt)*) => {
        $crate::serial::print(format_args!($($a)*))
    };
}

pub fn halt() -> ! {
    loop {
        // SAFETY: nothing left to run.
        unsafe { core::arch::asm!("cli", "hlt", options(nomem, nostack)) };
    }
}
