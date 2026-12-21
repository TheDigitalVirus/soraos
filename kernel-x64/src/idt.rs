//! IDT and the exception path. Vectors 0..31 go through one assembly stub each into a common
//! entry that saves every register and calls `exc_handler` with a [`Frame`].
//!
//! Self-test support: `EXPECT` names one vector the kernel is about to provoke on purpose; the
//! handler counts it, skips `SKIP` bytes of the faulting instruction and returns. Anything else
//! is fatal: a line on COM1 and a halt. The double fault runs on its own IST stack.

use core::arch::{asm, global_asm};
use core::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering::Relaxed};

use crate::gdt::{self, Racy};
use crate::serial::halt;
use crate::{apic, smp};

#[repr(C)]
pub struct Frame {
    pub r15: u64,
    pub r14: u64,
    pub r13: u64,
    pub r12: u64,
    pub r11: u64,
    pub r10: u64,
    pub r9: u64,
    pub r8: u64,
    pub rbp: u64,
    pub rdi: u64,
    pub rsi: u64,
    pub rdx: u64,
    pub rcx: u64,
    pub rbx: u64,
    pub rax: u64,
    pub vector: u64,
    pub error: u64,
    pub rip: u64,
    pub cs: u64,
    pub rflags: u64,
    pub rsp: u64,
    pub ss: u64,
}

global_asm!(
    r#"
.macro isr_no n
isr_\n:
    push 0
    push \n
    jmp isr_common
.endm
.macro isr n
isr_\n:
    push \n
    jmp isr_common
.endm

.section .text.isr, "ax"
isr_no 0
isr_no 1
isr_no 2
isr_no 3
isr_no 4
isr_no 5
isr_no 6
isr_no 7
isr 8
isr_no 9
isr 10
isr 11
isr 12
isr 13
isr 14
isr_no 15
isr_no 16
isr 17
isr_no 18
isr_no 19
isr_no 20
isr 21
isr_no 22
isr_no 23
isr_no 24
isr_no 25
isr_no 26
isr_no 27
isr_no 28
isr 29
isr 30
isr_no 31
isr_no 64
isr_no 255
isr_no 65
isr_no 66

isr_common:
    test qword ptr [rsp + 24], 3
    jz 1f
    swapgs
1:
    push rax
    push rbx
    push rcx
    push rdx
    push rsi
    push rdi
    push rbp
    push r8
    push r9
    push r10
    push r11
    push r12
    push r13
    push r14
    push r15
    mov rdi, rsp
    cld
    call {handler}
    pop r15
    pop r14
    pop r13
    pop r12
    pop r11
    pop r10
    pop r9
    pop r8
    pop rbp
    pop rdi
    pop rsi
    pop rdx
    pop rcx
    pop rbx
    pop rax
    add rsp, 16
    test qword ptr [rsp + 8], 3
    jz 2f
    swapgs
2:
    iretq

.section .rodata
.balign 8
.global isr_irq_table
isr_irq_table:
    .quad isr_64, isr_255, isr_65, isr_66
.global isr_table
isr_table:
    .quad isr_0, isr_1, isr_2, isr_3, isr_4, isr_5, isr_6, isr_7, isr_8, isr_9, isr_10, isr_11, isr_12, isr_13, isr_14, isr_15, isr_16, isr_17, isr_18, isr_19, isr_20, isr_21, isr_22, isr_23, isr_24, isr_25, isr_26, isr_27, isr_28, isr_29, isr_30, isr_31
"#,
    handler = sym exc_handler,
);

unsafe extern "C" {
    static isr_table: [usize; 32];
    /// Timer and spurious interrupt stubs (`apic::TIMER_VECTOR`, `apic::SPURIOUS_VECTOR`).
    static isr_irq_table: [usize; 4];
}

#[repr(C)]
#[derive(Clone, Copy)]
struct Entry {
    lo: u16,
    sel: u16,
    ist: u8,
    attr: u8,
    mid: u16,
    hi: u32,
    zero: u32,
}

const MISSING: Entry = Entry {
    lo: 0,
    sel: 0,
    ist: 0,
    attr: 0,
    mid: 0,
    hi: 0,
    zero: 0,
};

static IDT: Racy<[Entry; 256]> = Racy::new([MISSING; 256]);

#[repr(C, packed)]
struct Pointer {
    limit: u16,
    base: u64,
}

fn gate(handler: usize, ist: u8) -> Entry {
    Entry {
        lo: handler as u16,
        sel: gdt::KERNEL_CS,
        ist,
        attr: 0x8e, // present, DPL 0, interrupt gate (interrupts stay off inside)
        mid: (handler >> 16) as u16,
        hi: (handler >> 32) as u32,
        zero: 0,
    }
}

/// Fills the exception gates and loads the IDT. Needs the GDT first (the gates name its CS).
pub fn init() {
    // SAFETY: boot CPU, interrupts off; `isr_table` is the assembly table above.
    unsafe {
        let idt = &mut *IDT.get();
        for v in 0..32 {
            let ist = if v == 8 { gdt::IST_DOUBLE_FAULT } else { 0 };
            idt[v] = gate(isr_table[v], ist);
        }
        idt[apic::TIMER_VECTOR as usize] = gate(isr_irq_table[0], 0);
        idt[apic::SPURIOUS_VECTOR as usize] = gate(isr_irq_table[1], 0);
        idt[smp::PING_VECTOR as usize] = gate(isr_irq_table[2], 0);
        idt[smp::PONG_VECTOR as usize] = gate(isr_irq_table[3], 0);
    }
    load();
}

/// Loads the (shared) IDT on the calling CPU; the secondary CPUs call this after their GDT.
pub fn load() {
    let p = Pointer {
        limit: (core::mem::size_of::<[Entry; 256]>() - 1) as u16,
        base: IDT.get() as u64,
    };
    // SAFETY: the IDT is built (by `init`, on the boot CPU) before any CPU loads it.
    unsafe { asm!("lidt [{p}]", p = in(reg) &p, options(readonly, nostack)) };
}

// ---- the handler ----------------------------------------------------------------------------

/// The vector the self-test is provoking (`NONE`: none).
pub static EXPECT: AtomicU64 = AtomicU64::new(NONE);
/// Bytes of the faulting instruction to skip once it was expected.
pub static SKIP: AtomicU64 = AtomicU64::new(0);
pub static HITS: AtomicU64 = AtomicU64::new(0);
pub static LAST_ERROR: AtomicU64 = AtomicU64::new(0);
pub static LAST_CR2: AtomicU64 = AtomicU64::new(0);
pub static LAST_RIP: AtomicU64 = AtomicU64::new(0);
/// When non-zero, the expected fault resumes here instead of `SKIP` bytes past the faulting
/// instruction (for faults whose RIP is not an instruction of ours, such as a fetch from NX).
pub static RESUME: AtomicU64 = AtomicU64::new(0);
/// Whether the last double fault ran on the IST stack.
pub static DF_ON_IST: AtomicBool = AtomicBool::new(false);
/// Set before provoking the double fault: where to continue (the CPU state is not resumable).
pub static DF_CONTINUE: AtomicUsize = AtomicUsize::new(0);
pub const NONE: u64 = u64::MAX;

const NAMES: [&str; 32] = [
    "#DE divide error",
    "#DB debug",
    "NMI",
    "#BP breakpoint",
    "#OF overflow",
    "#BR bound range",
    "#UD invalid opcode",
    "#NM device not available",
    "#DF double fault",
    "coprocessor segment overrun",
    "#TS invalid TSS",
    "#NP segment not present",
    "#SS stack fault",
    "#GP general protection",
    "#PF page fault",
    "reserved",
    "#MF x87 error",
    "#AC alignment check",
    "#MC machine check",
    "#XM SIMD error",
    "#VE virtualization",
    "#CP control protection",
    "reserved",
    "reserved",
    "reserved",
    "reserved",
    "reserved",
    "reserved",
    "#HV hypervisor injection",
    "#VC VMM communication",
    "#SX security",
    "reserved",
];

fn cr2() -> u64 {
    let v: u64;
    // SAFETY: reading CR2 has no side effects.
    unsafe { asm!("mov {}, cr2", out(reg) v, options(nomem, nostack)) };
    v
}

fn exc_handler(f: &mut Frame) {
    if f.vector == 8 {
        double_fault(f);
    }
    // A fault in ring 3 ends that task, whatever the self-test is doing.
    if f.cs & 3 == 3 && f.vector < 32 {
        crate::syscall::user_fault(f, cr2());
    }
    // Hardware interrupts first: they are never provoked by a self-test.
    match f.vector {
        apic::TIMER_VECTOR => return crate::timer::irq(),
        apic::SPURIOUS_VECTOR => return, // no EOI for a spurious interrupt
        smp::PING_VECTOR => return smp::ping_irq(),
        smp::PONG_VECTOR => return smp::pong_irq(),
        _ => {}
    }
    if f.vector == EXPECT.load(Relaxed) {
        LAST_ERROR.store(f.error, Relaxed);
        if f.vector == 14 {
            LAST_CR2.store(cr2(), Relaxed);
        }
        LAST_RIP.store(f.rip, Relaxed);
        match RESUME.swap(0, Relaxed) {
            0 => f.rip += SKIP.load(Relaxed),
            to => f.rip = to,
        }
        HITS.fetch_add(1, Relaxed);
        return;
    }
    let name = NAMES.get(f.vector as usize).copied().unwrap_or("?");
    say!(
        "kernel: EXCEPTION {} (vector {}) on cpu {} error {:#x} rip {:#x} rsp {:#x} cr2 {:#x}",
        name,
        f.vector,
        gdt::index(),
        f.error,
        f.rip,
        f.rsp,
        cr2()
    );
    halt()
}

fn double_fault(f: &Frame) -> ! {
    let sp = f as *const Frame as usize;
    let (lo, hi) = gdt::ist_stack_range();
    let cont = DF_CONTINUE.load(Relaxed);
    if cont == 0 {
        say!(
            "kernel: EXCEPTION #DF double fault, rip {:#x} rsp {:#x}",
            f.rip,
            f.rsp
        );
        halt()
    }
    DF_ON_IST.store(sp >= lo && sp < hi, Relaxed);
    HITS.fetch_add(1, Relaxed);
    // The faulting context cannot be resumed: leave on the kernel stack, at the continuation.
    // SAFETY: `cont` is a `extern "C" fn() -> !` the self-test registered; the kernel stack top
    // is 16-byte aligned, minus 8 as a call would leave it.
    unsafe {
        asm!(
            "mov rsp, {top}",
            "jmp {cont}",
            top = in(reg) gdt::kernel_stack_top() - 8,
            cont = in(reg) cont,
            options(noreturn),
        )
    }
}
