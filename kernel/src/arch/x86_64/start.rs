//! x86_64 entry: the loader jumps to `_start` at its physical address, in long mode, interrupts
//! off, `rdi` = the physical address of `BootInfo`, on the firmware's page tables.
//!
//! The boot tables are static data: the first 4 GiB in 2 MiB pages, seen both at their own
//! addresses (this code runs there until it jumps) and at `DIRECT_MAP_BASE`, plus the image at
//! `KERNEL_VBASE`. Everything is writable and executable until `mm::init` replaces them.

use core::arch::global_asm;

use sora_boot::info::{BootInfo, Kind};

use super::layout::{DIRECT_MAP_BASE, KERNEL_LOAD, KERNEL_VBASE};
use super::{Firmware, gdt, idt, timer};
use crate::arch::cpu;
use crate::arch::uart::Uart;
use crate::sync::Once;
use crate::{bootargs, console, info, irq, mm, percpu, platform, time};

global_asm!(
    r#"
.section .text.head, "ax"
.global _start
_start:
    cli
    cld
    /* RIP-relative: physical addresses here. */
    lea rax, [rip + __boot_pml4]
    mov cr3, rax
    movabs rax, offset __boot_high
    jmp rax
__boot_high:
    lea rsp, [rip + __boot_stack_top]
    xor ebp, ebp
    call kmain
.Lhang:
    hlt
    jmp .Lhang

/* Entries hold physical addresses: symbol - KERNEL_VBASE + KERNEL_LOAD. P | W = 3, PS = 0x80. */
.section .data.boot_tables, "aw"
.balign 4096
__boot_pml4:
    .quad __boot_pdpt_low - {vbase} + {load} + 3     /* identity */
    .fill 255, 8, 0
    .quad __boot_pdpt_low - {vbase} + {load} + 3     /* direct map (entry 256) */
    .fill 254, 8, 0
    .quad __boot_pdpt_high - {vbase} + {load} + 3    /* image (entry 511) */
__boot_pdpt_low:
    .quad __boot_pd_low - {vbase} + {load} + 3
    .quad __boot_pd_low - {vbase} + {load} + 0x1003
    .quad __boot_pd_low - {vbase} + {load} + 0x2003
    .quad __boot_pd_low - {vbase} + {load} + 0x3003
    .fill 508, 8, 0
__boot_pdpt_high:
    .fill 510, 8, 0
    .quad __boot_pd_high - {vbase} + {load} + 3      /* 0xffffffff80000000 */
    .quad 0
__boot_pd_low:
    .set page, 0
    .rept 2048
    .quad page * 0x200000 + 0x83
    .set page, page + 1
    .endr
__boot_pd_high:
    .set page, 0
    .rept 512
    .quad page * 0x200000 + {load} + 0x83
    .set page, page + 1
    .endr

.section .bss.boot_stack, "aw", @nobits
.balign 16
    .skip 0x10000
__boot_stack_top:
"#,
    vbase = const KERNEL_VBASE,
    load = const KERNEL_LOAD,
);

static FIRMWARE: Once<Firmware> = Once::new();

/// Rust entry, running in the upper half.
#[unsafe(no_mangle)]
extern "C" fn kmain(info_pa: usize) -> ! {
    let entry = timer::counter();
    // The console's line header asks which CPU this is: the per-CPU block comes first.
    // The GDT first: loading it clears the GS base.
    gdt::init_cpu(0);
    // SAFETY: the boot CPU's own block; no segment register is loaded after this.
    unsafe { super::cpu::set_percpu_ptr(core::ptr::from_ref(percpu::get(0)) as usize) };
    percpu::init_slot(0, cpu::hw_id());
    console::install(Uart::com1());
    idt::init();
    super::fpu::init_cpu();
    super::user::init_cpu();
    crate::proc::usercopy::init();
    // The clock: the log's time stamps start at kernel entry.
    timer::calibrate();
    time::early_init(entry);
    let here = kmain as *const () as usize;
    info!("kernel: SORAOS (sora-kernel) x86_64, running at {here:#x}");
    info!(
        "kernel: user mode: syscall on; smap {}",
        if crate::proc::usercopy::pan_enabled() {
            "on"
        } else {
            "unsupported"
        }
    );
    // SAFETY: the loader's block, reserved (`Kind::BootInfo`), below 4 GiB, read through the
    // direct map of the boot tables; `from_ptr` checks its magic and version.
    let info = unsafe { BootInfo::from_ptr((DIRECT_MAP_BASE + info_pa) as *const BootInfo) };
    let info = info.unwrap_or_else(|e| panic!("bad BootInfo: {e:?}"));
    // The image must be where the map says the kernel is, or the boot tables are wrong.
    let pa = (here - KERNEL_VBASE + KERNEL_LOAD) as u64;
    assert!(
        info.regions()
            .iter()
            .any(|r| r.kind() == Some(Kind::Kernel) && (r.start..r.end()).contains(&pa)),
        "memory map does not put the kernel at {pa:#x}"
    );
    info!(
        "kernel: bootinfo v{}: {} regions, {} MiB usable",
        info.version,
        info.regions().len(),
        info.usable_bytes() >> 20
    );
    // The CPUs `smp` will start. An id above 254 needs x2APIC destinations: left out.
    let madt = super::acpi::madt_at_boot(info.rsdp);
    let cpus = madt
        .iter()
        .flat_map(|m| m.cpus.iter())
        .filter(|c| c.enabled && c.apic_id < 255)
        .map(|c| u64::from(c.apic_id));
    // The MCFG gives where bus 0 of each window would be.
    let mcfg = super::acpi::mcfg_at_boot(info.rsdp);
    let ecam = mcfg
        .iter()
        .flat_map(|m| m.iter())
        .map(|w| sora_platform::Ecam {
            range: sora_platform::Range {
                base: w.base + (u64::from(w.first_bus) << 20),
                size: w.size(),
            },
            first_bus: w.first_bus,
            last_bus: w.last_bus,
        });
    let platform = platform::init_from_bootinfo(info, cpus, ecam)
        .unwrap_or_else(|e| panic!("bad BootInfo for Platform: {e:?}"));
    info!(
        "kernel: platform: {} ram ranges, {} MiB ram, {} reserved ranges, {} cpus",
        platform.ram.len(),
        platform.ram_bytes() >> 20,
        platform.reserved.len(),
        platform.cpus.len()
    );
    bootargs::init(platform.cmdline());
    if bootargs::has("debug") {
        console::set_max_level(console::Level::Debug);
    }
    // This port's own boot tests, for the boot gates only (`archtest`): the other self-test
    // boots go as the system does, fragmented memory (`fragment=K`) included.
    #[cfg(feature = "selftest")]
    if bootargs::has("archtest") {
        super::selftest::exceptions();
    }
    let firmware = FIRMWARE.call_once(|| Firmware { rsdp: info.rsdp });
    // The final page tables, the frame allocator and the heap. `info` is not used past here.
    mm::init(platform, firmware, KERNEL_LOAD);
    #[cfg(feature = "selftest")]
    if bootargs::has("archtest") {
        super::selftest::memory();
    }
    irq::init(firmware);
    time::timer::init(firmware);
    if !super::psci::init(firmware) {
        crate::warn!("acpi: no S5 state: power off halts the CPUs");
    }
    #[cfg(feature = "selftest")]
    if bootargs::has("archtest") {
        super::selftest::interrupts();
    }
    crate::run_scheduler(first_thread)
}

/// The first thread: the other CPUs, then the rest of the boot up to `/bin/init`.
///
/// The self-test kernel asked for this port's own boot tests (`archtest` on the command line,
/// as the boot gates do) runs them and stops short of user space: its driver tests write raw
/// blocks to the disks a system would mount.
fn first_thread() {
    crate::smp::init();
    #[cfg(feature = "selftest")]
    if bootargs::has("archtest") {
        super::selftest::threads();
        crate::init::run_stages(&["smp", "proc"]);
        super::selftest::drivers();
        info!("kernel: sora-kernel: ok");
        return;
    }
    crate::init::finish_boot(&["smp"]);
}
