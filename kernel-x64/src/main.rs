//! SORAOS x86_64 kernel, first image: validates the loader's `BootInfo`, reports over COM1.

#![no_std]
#![no_main]

use core::fmt::{self, Write};

use sora_boot::info::{BootInfo, Kind};

// The loader jumps here with the CPU in 64-bit mode, interrupts off, `rdi` = &BootInfo and the
// firmware's stack (still mapped, but boot-services memory): switch to our own at once.
core::arch::global_asm!(
    r#"
.section .text.boot, "ax"
.global _start
_start:
    cli
    lea rsp, [rip + __stack_top]
    xor ebp, ebp
    call kmain
2:  hlt
    jmp 2b
"#
);

mod serial {
    const COM1: u16 = 0x3f8;

    unsafe fn outb(port: u16, v: u8) {
        // SAFETY: plain port I/O; the kernel owns the machine.
        unsafe {
            core::arch::asm!("out dx, al", in("dx") port, in("al") v, options(nomem, nostack))
        };
    }

    unsafe fn inb(port: u16) -> u8 {
        let v: u8;
        // SAFETY: as above.
        unsafe {
            core::arch::asm!("in al, dx", out("al") v, in("dx") port, options(nomem, nostack))
        };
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
}

struct Com1;

impl Write for Com1 {
    fn write_str(&mut self, s: &str) -> fmt::Result {
        for b in s.bytes() {
            if b == b'\n' {
                serial::put(b'\r');
            }
            serial::put(b);
        }
        Ok(())
    }
}

macro_rules! say {
    ($($a:tt)*) => {{ let _ = writeln!(Com1, $($a)*); }};
}

fn halt() -> ! {
    loop {
        // SAFETY: nothing left to run.
        unsafe { core::arch::asm!("cli", "hlt", options(nomem, nostack)) };
    }
}

#[unsafe(no_mangle)]
extern "C" fn kmain(info: *const BootInfo) -> ! {
    serial::init();
    say!(
        "kernel: SORAOS x86_64, entered at {:#x}",
        kmain as *const () as usize
    );
    // SAFETY: the loader passes a pointer to the block it filled before ExitBootServices; the
    // memory is reserved (`Kind::BootInfo`) and untouched until the kernel releases it.
    let info = match unsafe { BootInfo::from_ptr(info) } {
        Ok(i) => i,
        Err(e) => {
            say!("kernel: bad BootInfo ({:?})", e);
            halt()
        }
    };
    let count = |k: Kind| {
        info.regions()
            .iter()
            .filter(|r| r.kind() == Some(k))
            .count()
    };
    say!(
        "kernel: bootinfo v{}: {} regions, {} MiB usable, rsdp {:#x}",
        info.version,
        info.regions().len(),
        info.usable_bytes() >> 20,
        info.rsdp
    );
    let fb = &info.framebuffer;
    if fb.base != 0 {
        say!(
            "kernel: framebuffer {}x{} stride {} at {:#x}",
            fb.width,
            fb.height,
            fb.stride,
            fb.base
        );
    }
    // The kernel image must be in the map as `Kind::Kernel`, and we must be running inside it.
    let here = kmain as *const () as usize as u64;
    let inside = info
        .regions()
        .iter()
        .any(|r| r.kind() == Some(Kind::Kernel) && (r.start..r.end()).contains(&here));
    if !inside || count(Kind::BootInfo) == 0 {
        say!("kernel: memory map does not describe the kernel and BootInfo");
        halt()
    }
    // The architecture-neutral view of the machine (ADR-048): this is what the rest of the
    // kernel will read, not `BootInfo`.
    let platform = match sora_platform::from_bootinfo(info) {
        Ok(p) => p,
        Err(e) => {
            say!("kernel: bad BootInfo for Platform ({:?})", e);
            halt()
        }
    };
    say!(
        "kernel: platform: {} ram ranges, {} MiB ram, {} reserved ranges, rsdp {:#x}",
        platform.ram.len(),
        platform.ram_bytes() >> 20,
        platform.reserved.len(),
        platform.rsdp.unwrap_or(0)
    );
    say!("kernel: ok");
    halt()
}

#[panic_handler]
fn panic(info: &core::panic::PanicInfo<'_>) -> ! {
    serial::init();
    if let Some(l) = info.location() {
        say!("kernel: panic at {}:{}", l.file(), l.line());
    }
    halt()
}
