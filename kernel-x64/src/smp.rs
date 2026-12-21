//! Bringing up the other CPUs (P2.5): INIT-SIPI-SIPI, a real-mode trampoline that climbs to long
//! mode, then each CPU sets itself up (GDT/TSS, IDT, kernel page tables, local APIC, timer).
//!
//! The trampoline is copied to one page below 1 MiB (`TRAMP`, SIPI vector 8) and runs there:
//! real mode -> protected mode -> long mode on a small *temporary* identity map of the first
//! GiB (the kernel's own tables leave low memory unmapped) -> `ap_main` in the kernel image,
//! which switches to the kernel tables. The CPUs are started one at a time, so one parameter
//! block (CR3, stack, entry, index) in the trampoline page serves them all. `tramp_stage` records
//! how far a CPU got (1 real mode, 2 protected, 3 long mode), which is all we can see when one
//! fails to come up.
//!
//! INIT leaves a CPU with CR0.CD/NW set (caches off); the trampoline overwrites CR0 outright.

use core::arch::{asm, global_asm};
use core::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering::*};

use sora_platform::Platform;

use crate::cpu::rdtsc;
use crate::gdt::{self, MAX_CPUS, Racy};
use crate::serial::halt;
use crate::{acpi, apic, idt, paging, syscall, timer};

pub const PING_VECTOR: u64 = 0x41;
pub const PONG_VECTOR: u64 = 0x42;
/// Physical address of the trampoline page: below 1 MiB, page aligned, SIPI vector `TRAMP >> 12`.
const TRAMP: u64 = 0x8000;

// The parameter block and the GDT sit at fixed offsets at the start of the image, so the code can
// address them with plain constants (the assembler cannot subtract labels inside a memory operand).
const OFF_CR3: u64 = 8;
const OFF_STACK: u64 = 16;
const OFF_ENTRY: u64 = 24;
const OFF_INDEX: u64 = 32;
const OFF_STAGE: u64 = 40;
const OFF_GDT: u64 = 48;
const OFF_GDTR: u64 = 80;

global_asm!(
    r#"
.section .trampoline, "a"
.balign 16
.global tramp_start
tramp_start:
.code16
    jmp 2f
.org tramp_start + {off_cr3}
    .quad 0
.org tramp_start + {off_stack}
    .quad 0
.org tramp_start + {off_entry}
    .quad 0
.org tramp_start + {off_index}
    .quad 0
.org tramp_start + {off_stage}
    .quad 0
.org tramp_start + {off_gdt}
    .quad 0
    .quad 0x00cf9a000000ffff
    .quad 0x00cf92000000ffff
    .quad 0x00af9a000000ffff
.org tramp_start + {off_gdtr}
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
    .byte 0x66, 0xea
    .long {base} + (tramp32 - tramp_start)
    .word 0x08
.code32
tramp32:
    mov ax, 0x10
    mov ds, ax
    mov es, ax
    mov ss, ax
    mov byte ptr [{base} + {off_stage}], 2
    mov eax, cr4
    or eax, 0x20
    mov cr4, eax
    mov eax, [{base} + {off_cr3}]
    mov cr3, eax
    mov ecx, 0xc0000080
    rdmsr
    or eax, 0x900
    wrmsr
    mov eax, 0x80000001
    mov cr0, eax
    .byte 0xea
    .long {base} + (tramp64 - tramp_start)
    .word 0x18
.code64
tramp64:
    mov byte ptr [{base} + {off_stage}], 3
    mov ax, 0x10
    mov ds, ax
    mov es, ax
    mov ss, ax
    mov rsp, [{base} + {off_stack}]
    mov rdi, [{base} + {off_index}]
    mov rax, [{base} + {off_entry}]
    xor ebp, ebp
    call rax
1:  hlt
    jmp 1b
.global tramp_end
tramp_end:
.code64
.text
"#,
    base = const TRAMP,
    off_cr3 = const OFF_CR3,
    off_stack = const OFF_STACK,
    off_entry = const OFF_ENTRY,
    off_index = const OFF_INDEX,
    off_stage = const OFF_STAGE,
    off_gdt = const OFF_GDT,
    off_gdtr = const OFF_GDTR,
);

unsafe extern "C" {
    static tramp_start: u8;
    static tramp_end: u8;
}

/// A parameter-block field of the copied trampoline, by its offset in the image.
fn at_tramp(off: u64) -> *mut u64 {
    (TRAMP + off) as *mut u64
}

#[repr(C, align(4096))]
struct Page([u64; 512]);

/// Temporary identity map of the first GiB (2 MiB pages, rwx): PML4, PDPT, PD.
static TEMP: Racy<[Page; 3]> = Racy::new([const { Page([0; 512]) }; 3]);

static APIC_IDS: [AtomicU32; MAX_CPUS] = [const { AtomicU32::new(0) }; MAX_CPUS];
static UP: [AtomicBool; MAX_CPUS] = [const { AtomicBool::new(false) }; MAX_CPUS];
static TIMER_DONE: [AtomicBool; MAX_CPUS] = [const { AtomicBool::new(false) }; MAX_CPUS];
static TIMER_RESULT: [AtomicU64; MAX_CPUS] = [const { AtomicU64::new(0) }; MAX_CPUS];
static PINGS: [AtomicU64; MAX_CPUS] = [const { AtomicU64::new(0) }; MAX_CPUS];
static PONGS: AtomicU64 = AtomicU64::new(0);
static BSP_APIC: AtomicU32 = AtomicU32::new(0);

fn fatal(msg: &str) -> ! {
    say!("kernel: smp: {}", msg);
    halt()
}

fn build_temp_tables() -> u64 {
    // SAFETY: boot CPU, before any other CPU runs; the statics are ours.
    unsafe {
        let t = &mut *TEMP.get();
        let (pml4, pdpt, pd) = (
            t[0].0.as_mut_ptr() as u64,
            t[1].0.as_mut_ptr() as u64,
            t[2].0.as_mut_ptr() as u64,
        );
        t[0].0[0] = pdpt | 3;
        t[1].0[0] = pd | 3;
        for (i, e) in t[2].0.iter_mut().enumerate() {
            *e = (i as u64) << 21 | 0x83; // present, writable, 2 MiB page
        }
        pml4
    }
}

/// Waits up to `ms` milliseconds (by the TSC) for `done`; interrupts as they are.
fn wait_until(ms: u64, done: impl Fn() -> bool) -> bool {
    let end = rdtsc() + timer::tsc_hz() / 1000 * ms;
    while !done() {
        if rdtsc() > end {
            return false;
        }
        core::hint::spin_loop();
    }
    true
}

/// Entered by the trampoline in 64-bit mode on the CPU's own stack, with `index` in `rdi`.
#[unsafe(no_mangle)]
extern "C" fn ap_main(index: u64) -> ! {
    let index = index as usize;
    paging::activate_ap();
    gdt::init_cpu(index);
    idt::load();
    apic::init_local();
    timer::init_local();
    syscall::init_cpu();
    APIC_IDS[index].store(apic::id(), Relaxed);
    UP[index].store(true, Release);

    // Its own timer: a few ticks, checked against the TSC like the boot CPU's.
    let (min, mean) = timer::selftest(10_000_000, 5);
    TIMER_RESULT[index].store(min << 32 | mean, Relaxed);
    TIMER_DONE[index].store(true, Release);

    // Idle, answering pings.
    loop {
        // SAFETY: `sti; hlt` waits for the next interrupt; the handlers are installed.
        unsafe { asm!("sti", "hlt") };
    }
}

pub fn ping_irq() {
    PINGS[gdt::index()].fetch_add(1, Relaxed);
    apic::eoi();
    apic::send_ipi(BSP_APIC.load(Relaxed), apic::ICR_FIXED | PONG_VECTOR as u32);
}

pub fn pong_irq() {
    PONGS.fetch_add(1, Release);
    apic::eoi();
}

/// INIT, SIPI, SIPI; returns once the CPU reports in, or halts with the stage it reached.
fn start_ap(index: usize, apic_id: u32, temp_cr3: u64) {
    // SAFETY: the trampoline page is mapped and ours; no other CPU touches it (one start at a time).
    unsafe {
        at_tramp(OFF_CR3).write_volatile(temp_cr3);
        at_tramp(OFF_STACK).write_volatile(gdt::stack_top(index));
        at_tramp(OFF_ENTRY).write_volatile(ap_main as *const () as u64);
        at_tramp(OFF_INDEX).write_volatile(index as u64);
        at_tramp(OFF_STAGE).write_volatile(0);
    }
    UP[index].store(false, Release);
    apic::send_ipi(apic_id, apic::ICR_INIT);
    timer::delay_us(10_000);
    let sipi = apic::ICR_STARTUP | (TRAMP >> 12) as u32;
    apic::send_ipi(apic_id, sipi);
    timer::delay_us(200);
    if !UP[index].load(Acquire) {
        apic::send_ipi(apic_id, sipi);
    }
    if !wait_until(3000, || UP[index].load(Acquire)) {
        // SAFETY: as above.
        let stage = unsafe { at_tramp(OFF_STAGE).read_volatile() };
        say!(
            "kernel: smp: FAILED: cpu {} (apic id {}) did not come online (trampoline stage {}; 1 real mode, 2 protected, 3 long mode)",
            index,
            apic_id,
            stage
        );
        halt()
    }
}

fn ping_pong(index: usize, apic_id: u32) {
    const ROUNDS: u64 = 100;
    let base = PONGS.load(Acquire);
    // SAFETY: interrupts on so the pongs can arrive; off again below.
    unsafe { asm!("sti") };
    let t0 = rdtsc();
    for k in 1..=ROUNDS {
        apic::send_ipi(apic_id, apic::ICR_FIXED | PING_VECTOR as u32);
        if !wait_until(2000, || PONGS.load(Acquire) >= base + k) {
            // SAFETY: back to interrupts off before reporting.
            unsafe { asm!("cli") };
            say!(
                "kernel: smp: FAILED: no pong from cpu {} after {} round trips",
                index,
                k - 1
            );
            halt()
        }
    }
    let t1 = rdtsc();
    // SAFETY: as above.
    unsafe { asm!("cli") };
    let got = PINGS[index].load(Relaxed);
    if got != ROUNDS {
        say!(
            "kernel: smp: FAILED: cpu {} counted {} pings, {} were sent",
            index,
            got,
            ROUNDS
        );
        halt()
    }
    let us =
        (u128::from(t1 - t0) * 1_000_000 / u128::from(timer::tsc_hz()) / u128::from(ROUNDS)) as u64;
    say!(
        "kernel: smp: ping-pong with cpu {}: {} round trips, mean {} us: ok",
        index,
        ROUNDS,
        us
    );
}

/// Starts every other CPU the platform lists (up to `MAX_CPUS`) and tests each: its timer, then
/// IPIs both ways. Returns how many CPUs are online, the boot CPU included.
pub fn start(platform: &Platform, a: &acpi::Report) -> usize {
    BSP_APIC.store(a.boot_apic_id, Relaxed);
    APIC_IDS[0].store(a.boot_apic_id, Relaxed);
    UP[0].store(true, Relaxed);

    if platform.cpus.len() < 2 {
        return 1;
    }
    let free = platform
        .ram
        .iter()
        .any(|r| r.contains(TRAMP) && r.contains(TRAMP + 0xfff))
        && !platform
            .reserved
            .iter()
            .any(|r| r.contains(TRAMP) || r.contains(TRAMP + 0xfff));
    if !free {
        fatal("the trampoline page (0x8000) is not free RAM on this machine");
    }
    paging::map_data(TRAMP, 0x1000);
    let temp_cr3 = build_temp_tables();
    let len = (&raw const tramp_end as usize) - (&raw const tramp_start as usize);
    if len > 0x1000 {
        fatal("the trampoline does not fit in one page");
    }
    // SAFETY: the image is `tramp_start..tramp_end` in `.rodata`, the page was just mapped
    // writable, and source and destination do not overlap.
    unsafe { core::ptr::copy_nonoverlapping(&raw const tramp_start, TRAMP as *mut u8, len) };

    let mut online = 1;
    for (index, cpu) in platform.cpus.iter().enumerate().skip(1) {
        if index >= MAX_CPUS {
            say!(
                "kernel: smp: {} more cpu(s) left parked (the kernel has state for {})",
                platform.cpus.len() - MAX_CPUS,
                MAX_CPUS
            );
            break;
        }
        let apic_id = cpu.id as u32;
        start_ap(index, apic_id, temp_cr3);
        say!(
            "kernel: smp: cpu {} online (apic id {}, local apic id {})",
            index,
            apic_id,
            APIC_IDS[index].load(Relaxed)
        );
        if !wait_until(5000, || TIMER_DONE[index].load(Acquire)) {
            fatal("FAILED: a secondary CPU's timer self-test did not finish");
        }
        let r = TIMER_RESULT[index].load(Relaxed);
        say!(
            "kernel: smp: cpu {} timer: 5 ticks of 10000 us: min {} us, mean {} us: ok",
            index,
            r >> 32,
            r & 0xffff_ffff
        );
        ping_pong(index, apic_id);
        online += 1;
    }
    say!("kernel: smp: {} cpus online", online);
    online
}
