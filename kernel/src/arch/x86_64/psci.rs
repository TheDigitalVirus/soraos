//! Power control and secondary CPU start: ACPI and INIT-SIPI-SIPI. The module name follows
//! aarch64; the contract calls it `arch::power`. Power off is the ACPI S5 state; reset is the
//! FADT's reset register, else the chipset's, else the keyboard controller's line.
//!
//! A started CPU begins in real mode at a page below 1 MiB, so `cpu_on` copies a trampoline
//! there: real mode -> protected mode -> long mode on temporary tables (the kernel's upper half
//! plus the first 2 MiB at their own addresses, which the kernel's tables leave unmapped) -> the
//! entry in the kernel image. One CPU is started at a time, so one parameter block serves all.

use core::arch::global_asm;
use core::cell::UnsafeCell;
use core::time::Duration;

use sora_acpi::Power;
use sora_platform::CpuEnable;

use super::boot::SecondaryBoot;
use super::layout::{DIRECT_MAP_BASE, KERNEL_LOAD, KERNEL_VBASE};
use super::port::{inb, inw, outb, outw};
use super::{Firmware, cpu, irqchip};
use crate::mm::addr::VirtAddr;
use crate::mm::kernel_space;
use crate::sync::Once;
use crate::time::Instant;

/// What the FADT and the DSDT said, read at boot: powering off must not need `mm`.
static POWER: Once<Power> = Once::new();

/// `PM1_CNT`: ACPI mode is on; the sleep type; go.
const SCI_EN: u16 = 1 << 0;
const SLP_TYP_SHIFT: u16 = 10;
const SLP_EN: u16 = 1 << 13;

/// CPUs `cpu_on` can start.
pub const ENABLE_METHOD: CpuEnable = CpuEnable::Startup;

/// The trampoline's page: below 1 MiB, which `mm` never hands out.
const TRAMPOLINE: usize = 0x8000;

// The parameter block and the GDT sit at fixed offsets at the start of the trampoline, so the
// code can address them with plain constants.
const OFF_CR3: usize = 8;
const OFF_ENTRY: usize = 16;
const OFF_ARG: usize = 24;
/// How far the CPU got: 1 real mode, 2 protected, 3 long mode with its parameters read.
const OFF_STAGE: usize = 32;
const OFF_GDT: usize = 40;
const OFF_GDTR: usize = 72;

global_asm!(
    r#"
.section .rodata.ap_trampoline, "a"
.balign 16
.global __tramp_start
__tramp_start:
.code16
    jmp 2f
.org __tramp_start + {off_cr3}
    .quad 0
.org __tramp_start + {off_entry}
    .quad 0
.org __tramp_start + {off_arg}
    .quad 0
.org __tramp_start + {off_stage}
    .quad 0
.org __tramp_start + {off_gdt}
    .quad 0
    .quad 0x00cf9a000000ffff
    .quad 0x00cf92000000ffff
    .quad 0x00af9a000000ffff
.org __tramp_start + {off_gdtr}
    .word 31
    .long {base} + {off_gdt}
.balign 16
2:
    cli
    cld
    mov ax, cs
    mov ds, ax
    mov byte ptr [{off_stage}], 1
    lgdt [{off_gdtr}]
    mov eax, 1
    mov cr0, eax
    /* far jump to 32-bit code */
    .byte 0x66, 0xea
    .long {base} + (3f - __tramp_start)
    .word 0x08
.code32
3:
    mov ax, 0x10
    mov ds, ax
    mov es, ax
    mov ss, ax
    mov byte ptr [{base} + {off_stage}], 2
    mov eax, 0x20               /* CR4.PAE */
    mov cr4, eax
    mov eax, [{base} + {off_cr3}]
    mov cr3, eax
    mov ecx, 0xc0000080         /* EFER: LME, NXE */
    rdmsr
    or eax, 0x900
    wrmsr
    mov eax, 0x80010023         /* CR0: PG, WP, NE, MP, PE; caches on */
    mov cr0, eax
    /* far jump to 64-bit code */
    .byte 0xea
    .long {base} + (4f - __tramp_start)
    .word 0x18
.code64
4:
    mov ax, 0x10
    mov ds, ax
    mov es, ax
    mov ss, ax
    mov rdi, [{base} + {off_arg}]
    mov rax, [{base} + {off_entry}]
    mov byte ptr [{base} + {off_stage}], 3
    jmp rax
.global __tramp_end
__tramp_end:
.text
"#,
    base = const TRAMPOLINE,
    off_cr3 = const OFF_CR3,
    off_entry = const OFF_ENTRY,
    off_arg = const OFF_ARG,
    off_stage = const OFF_STAGE,
    off_gdt = const OFF_GDT,
    off_gdtr = const OFF_GDTR,
);

#[repr(C, align(4096))]
struct Table([u64; 512]);

/// The temporary PML4, PDPT and PD. In the image, so below 4 GiB as 32-bit code needs.
struct Temporary(UnsafeCell<[Table; 3]>);

// SAFETY: written only by `cpu_on`, one start at a time.
unsafe impl Sync for Temporary {}

static TEMPORARY: Temporary = Temporary(UnsafeCell::new([const { Table([0; 512]) }; 3]));

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PowerError {
    /// The trampoline page is not RAM the kernel can write.
    NoTrampoline,
    /// The CPU did not get through the trampoline; the last stage it reached.
    NoResponse(u8),
}

/// Reads how to power off and reset; needs `mm`. True when the machine can be powered off.
pub fn init(firmware: &Firmware) -> bool {
    let Ok(power) = super::acpi::power(firmware.rsdp) else {
        return false;
    };
    let power = POWER.call_once(|| power);
    power.pm1a_cnt != 0 && power.s5.is_some()
}

pub fn conduit_name() -> &'static str {
    "INIT-SIPI"
}

fn delay(d: Duration) {
    let end = Instant::now() + d;
    while Instant::now() < end {
        core::hint::spin_loop();
    }
}

/// Fills the temporary tables for `kernel_root`; returns their physical root.
fn temporary_tables(kernel_root: u64) -> u64 {
    let image_pa = |p: *const Table| (p as usize - KERNEL_VBASE + KERNEL_LOAD) as u64;
    // SAFETY: one start at a time, so nobody else reads or writes them now; the kernel's root
    // is a live table, seen through the direct map.
    unsafe {
        let t = &mut *TEMPORARY.0.get();
        let (pdpt, pd) = (image_pa(&t[1]), image_pa(&t[2]));
        let kernel = (DIRECT_MAP_BASE + kernel_root as usize) as *const u64;
        for i in 256..512 {
            t[0].0[i] = kernel.add(i).read_volatile();
        }
        t[0].0[0] = pdpt | 3;
        t[1].0[0] = pd | 3;
        t[2].0[0] = 0x83; // the first 2 MiB: present, writable, large
        image_pa(&t[0])
    }
}

/// Starts the CPU with APIC id `id` at the image's physical address `entry`, handing it the
/// `SecondaryBoot` at physical `context`. One CPU at a time.
pub fn cpu_on(id: u64, entry: u64, context: u64) -> Result<(), PowerError> {
    let page = VirtAddr::new(DIRECT_MAP_BASE + TRAMPOLINE);
    if kernel_space().translate(page).is_none() {
        return Err(PowerError::NoTrampoline);
    }
    unsafe extern "C" {
        static __tramp_start: u8;
        static __tramp_end: u8;
    }
    let base = page.as_usize();
    let param = |off: usize| (base + off) as *mut u64;
    let arg = DIRECT_MAP_BASE + context as usize;
    // SAFETY: the caller's block, at its physical address.
    let kernel_root = unsafe { (*(arg as *const SecondaryBoot)).kernel_root };
    let root = temporary_tables(kernel_root);
    // SAFETY: the page is below 1 MiB, which `mm` keeps to itself, and no CPU runs in it now;
    // the image is `__tramp_start..__tramp_end`, less than a page.
    unsafe {
        let from = &raw const __tramp_start;
        let len = &raw const __tramp_end as usize - from as usize;
        assert!(len <= 0x1000, "the trampoline does not fit in a page");
        core::ptr::copy_nonoverlapping(from, base as *mut u8, len);
        param(OFF_CR3).write_volatile(root);
        param(OFF_ENTRY).write_volatile(entry - KERNEL_LOAD as u64 + KERNEL_VBASE as u64);
        param(OFF_ARG).write_volatile(arg as u64);
        param(OFF_STAGE).write_volatile(0);
    }
    // SAFETY: inside the page just written.
    let stage = || unsafe { param(OFF_STAGE).cast::<u8>().read_volatile() };
    let id = id as u32;
    let vector = (TRAMPOLINE >> 12) as u8;
    irqchip::send_init(id);
    delay(Duration::from_millis(10));
    irqchip::send_startup(id, vector);
    delay(Duration::from_micros(200));
    if stage() == 0 {
        irqchip::send_startup(id, vector);
    }
    let end = Instant::now() + Duration::from_millis(500);
    while stage() != 3 {
        if Instant::now() > end {
            return Err(PowerError::NoResponse(stage()));
        }
        core::hint::spin_loop();
    }
    Ok(())
}

/// Enters S5. Halts this CPU if the firmware gave no way to.
pub fn system_off() -> ! {
    // Queued console output must not be lost.
    crate::console::flush();
    cpu::irq_disable();
    if let Some(p) = POWER.get()
        && let Some((a, b)) = p.s5
        && p.pm1a_cnt != 0
    {
        // SAFETY: the ports are ACPI's power management registers, as the FADT names them;
        // they reach no memory.
        unsafe {
            // UEFI hands over in ACPI mode already; a firmware that did not is asked to.
            if p.smi_cmd != 0 && p.acpi_enable != 0 && inw(p.pm1a_cnt) & SCI_EN == 0 {
                outb(p.smi_cmd, p.acpi_enable);
                delay(Duration::from_millis(10));
            }
            for (port, typ) in [(p.pm1a_cnt, a), (p.pm1b_cnt, b)] {
                if port != 0 {
                    let kept = inw(port) & !(7 << SLP_TYP_SHIFT);
                    outw(port, kept | (u16::from(typ) << SLP_TYP_SHIFT) | SLP_EN);
                }
            }
        }
        delay(Duration::from_millis(500));
    }
    crate::warn!("acpi: the machine did not power off; halted");
    crate::console::flush();
    cpu::halt()
}

pub fn system_reset() -> ! {
    crate::console::flush();
    cpu::irq_disable();
    // SAFETY: the reset register the FADT names, the chipset's reset control register and the
    // keyboard controller's command port: each resets the machine or does nothing to memory.
    unsafe {
        if let Some((port, value)) = POWER.get().and_then(|p| p.reset) {
            outb(port, value);
            delay(Duration::from_millis(50));
        }
        outb(0xcf9, 0x02);
        outb(0xcf9, 0x06);
        delay(Duration::from_millis(50));
        // Wait for the controller to take input, then pulse the CPU's reset line.
        for _ in 0..1000 {
            if inb(0x64) & 2 == 0 {
                break;
            }
            delay(Duration::from_micros(10));
        }
        outb(0x64, 0xfe);
        delay(Duration::from_millis(50));
    }
    crate::warn!("acpi: the machine did not reset; halted");
    crate::console::flush();
    cpu::halt()
}
