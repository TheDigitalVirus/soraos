//! SORAOS x86_64 kernel, first image: validates the loader's `BootInfo`, reports over COM1.

#![no_std]
#![no_main]

#[macro_use]
mod serial;
#[macro_use]
mod selftest;
mod acpi;
mod apic;
mod cpu;
mod frames;
mod gdt;
mod idt;
mod io;
mod mem;
mod paging;
mod smp;
mod sync;
mod syscall;
mod timer;

use core::arch::asm;
use core::sync::atomic::Ordering::Relaxed;

use serial::halt;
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
    let mut platform = match sora_platform::from_bootinfo(info) {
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
    gdt::init_cpu(0);
    idt::init();
    say!(
        "kernel: gdt+idt+tss loaded (cs {:#x}, tr {:#x})",
        gdt::KERNEL_CS,
        gdt::TSS_SEL
    );
    paging::init(&platform, info as *const BootInfo as u64);
    paging::selftest(&platform);
    let fr = frames::init(&platform);
    frames::selftest(info, &platform);
    say!(
        "kernel: frames: {} frames free ({} MiB), {} MiB of RAM above the tracked range, allocator test ok",
        fr.free,
        (fr.free as u64 * 4096) >> 20,
        fr.untracked_bytes >> 20
    );
    let acpi = match acpi::init(&mut platform) {
        Ok(a) => a,
        Err(e) => {
            say!("kernel: acpi: FAILED ({:?})", e);
            halt()
        }
    };
    say!(
        "kernel: acpi: rev {}, {} tables; {} cpus (boot apic id {}), lapic {:#x}, {} ioapic(s) (first {:#x}), {} irq overrides, {} ecam window(s), {} ignored",
        acpi.revision,
        acpi.tables,
        acpi.cpus,
        acpi.boot_apic_id,
        acpi.lapic,
        acpi.ioapics,
        acpi.ioapic0,
        acpi.overrides,
        acpi.ecams,
        acpi.ignored
    );
    interrupts_and_timer(&acpi);
    smp::start(&platform, &acpi);
    syscall::init_cpu();
    syscall::selftest();
    exception_tests();
}

/// The interrupt controllers and the timer: quiet state, calibration, then a run of periodic
/// ticks checked against the TSC.
fn interrupts_and_timer(a: &acpi::Report) {
    let apic = apic::init(a.lapic, a.ioapic0);
    say!(
        "kernel: apic: {} at {:#x}, id {}; i/o apic at {:#x}: version {:#x}, {} inputs masked; 8259 pic masked",
        if apic.x2apic {
            "x2apic (msr)"
        } else {
            "xapic (mmio)"
        },
        a.lapic,
        apic.apic_id,
        a.ioapic0,
        apic.ioapic_version,
        apic.ioapic_inputs
    );
    if apic.apic_id != a.boot_apic_id {
        say!(
            "kernel: apic: FAILED: the local APIC says id {}, CPUID says {}",
            apic.apic_id,
            a.boot_apic_id
        );
        halt()
    }
    let c = timer::init();
    say!(
        "kernel: timer: tsc {} MHz, lapic counter {} kHz, mode {}",
        c.tsc_hz / 1_000_000,
        c.lapic_hz / 1000,
        if c.deadline {
            "tsc-deadline"
        } else {
            "one-shot"
        }
    );
    const PERIOD_NS: u64 = 10_000_000;
    const TICKS: usize = 20;
    let (min, mean) = timer::selftest(PERIOD_NS, TICKS);
    say!(
        "kernel: timer: {} ticks of {} us: min {} us, mean {} us: ok",
        TICKS,
        PERIOD_NS / 1000,
        min,
        mean
    );
}

fn exception_tests() -> ! {
    // SAFETY (all blocks): each instruction faults on purpose and the handler skips exactly the
    // bytes of that instruction; the registers named are the only ones it touches.
    provoke!("exception test", "#BP", 3, 0, { unsafe { asm!("int3") } });
    provoke!("exception test", "#UD", 6, 2, { unsafe { asm!("ud2") } });
    provoke!("exception test", "#DE", 0, 2, {
        unsafe { asm!("div ecx", in("ecx") 0u32, inout("eax") 1u32 => _, inout("edx") 0u32 => _) }
    });
    // A non-canonical address is a general protection fault; an unmapped canonical one a page
    // fault whose CR2 is the address. Both loads are the 2-byte `mov al, [rdx]`.
    provoke!("exception test", "#GP", 13, 2, {
        unsafe { asm!("mov al, [rdx]", in("rdx") 0x8000_0000_0000_0000u64, out("al") _) }
    });
    const UNMAPPED: u64 = 0x0000_7000_0000_0000;
    provoke!("exception test", "#PF", 14, 2, {
        unsafe { asm!("mov al, [rdx]", in("rdx") UNMAPPED, out("al") _) }
    });
    if idt::LAST_CR2.load(Relaxed) != UNMAPPED {
        say!(
            "kernel: exception test #PF FAILED: cr2 {:#x}",
            idt::LAST_CR2.load(Relaxed)
        );
        halt()
    }
    // Double fault: an interrupt with a stack pointer that cannot take the frame. The CPU
    // cannot resume that, so the handler leaves for `after_double_fault` on the kernel stack.
    idt::DF_CONTINUE.store(after_double_fault as *const () as usize, Relaxed);
    // SAFETY: the kernel never returns from here; `rsp` is garbage on purpose.
    unsafe { asm!("mov rsp, {bad}", "int3", bad = in(reg) 0u64, options(noreturn)) }
}

extern "C" fn after_double_fault() -> ! {
    if !idt::DF_ON_IST.load(Relaxed) {
        say!("kernel: double fault test FAILED: not on the IST stack");
        halt()
    }
    say!("kernel: exception test #DF: ok (on its own IST stack)");
    say!("kernel: exceptions ok: #BP #UD #DE #GP #PF #DF");
    say!("kernel: ok");
    halt()
}

#[panic_handler]
fn panic(info: &core::panic::PanicInfo<'_>) -> ! {
    serial::break_lock();
    serial::init();
    if let Some(l) = info.location() {
        say!("kernel: panic at {}:{}", l.file(), l.line());
    }
    halt()
}
