//! The IDT and the entry of exceptions and interrupts: one stub per vector into a common path
//! that saves a [`TrapFrame`] and calls `handle`, with `swapgs` around it for entries from ring
//! 3. A fault there is the process's business; one in the kernel is a bug, unless it is a
//! user-access routine's. The NMI has a path of its own, on its own stack, that never looks at
//! GS: it may arrive where `swapgs` has not happened yet.

use core::arch::{asm, global_asm};
use core::cell::UnsafeCell;

use super::exceptions::{FaultInfo, TrapFrame};
use super::{gdt, user, usercopy};

const NMI: u64 = 2;
const DOUBLE_FAULT: u64 = 8;
const MACHINE_CHECK: u64 = 18;
const PAGE_FAULT: u64 = 14;

// The stubs push the vector (and 0 where the CPU pushes no error code); the common path then
// leaves a slot for CR2 and the general registers, which makes a `TrapFrame`.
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
.irp n, 0,1,3,4,5,6,7,9,15,16,18,19,20,22,23,24,25,26,27,28,31
    isr_no \n
.endr
.irp n, 8,10,11,12,13,14,17,21,29,30
    isr \n
.endr

isr_common:
    test byte ptr [rsp + 24], 3     /* CS of what was interrupted */
    jz isr_from_kernel
    swapgs
isr_from_kernel:
    push 0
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
    sub rsp, 8          /* 16-byte aligned at the call */
    cld
    call {handle}
    add rsp, 8
/* Restores the `TrapFrame` at RSP; also how a new thread first reaches ring 3. */
.global isr_return
isr_return:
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
    add rsp, 24         /* CR2 slot, vector, error code */
    test byte ptr [rsp + 8], 3
    jz isr_to_kernel
    swapgs
isr_to_kernel:
    iretq

/* The NMI: the caller-saved registers are enough around a call. */
isr_2:
    push rax
    push rcx
    push rdx
    push rsi
    push rdi
    push r8
    push r9
    push r10
    push r11
    mov rdi, rsp        /* on this CPU's NMI stack; 16-byte aligned */
    cld
    call {nmi}
    pop r11
    pop r10
    pop r9
    pop r8
    pop rdi
    pop rsi
    pop rdx
    pop rcx
    pop rax
    iretq

/* Interrupts, 16 bytes apart: `push 0; push vector` (as bytes: imm8, imm32) and the jump. */
.balign 16
.global __irq_stubs
__irq_stubs:
.set vector, 32
.rept 224
    .balign 16
    .byte 0x6a, 0
    .byte 0x68
    .long vector
    jmp isr_common
    .set vector, vector + 1
.endr

.section .rodata
.balign 8
.global __isr_table
__isr_table:
.irp n, 0,1,2,3,4,5,6,7,8,9,10,11,12,13,14,15,16,17,18,19,20,21,22,23,24,25,26,27,28,29,30,31
    .quad isr_\n
.endr
"#,
    handle = sym handle,
    nmi = sym nmi,
);

unsafe extern "C" {
    static __isr_table: [usize; 32];
    static __irq_stubs: [[u8; 16]; 224];
}

#[repr(C)]
#[derive(Clone, Copy)]
struct Gate {
    lo: u16,
    selector: u16,
    ist: u8,
    attributes: u8,
    mid: u16,
    hi: u32,
    zero: u32,
}

struct Idt(UnsafeCell<[Gate; 256]>);

// SAFETY: written once by the boot CPU before any CPU loads it.
unsafe impl Sync for Idt {}

static IDT: Idt = Idt(UnsafeCell::new(
    [Gate {
        lo: 0,
        selector: 0,
        ist: 0,
        attributes: 0,
        mid: 0,
        hi: 0,
        zero: 0,
    }; 256],
));

#[repr(C, packed)]
struct Pointer {
    limit: u16,
    base: u64,
}

/// Fills the gates and loads the IDT on the boot CPU. After [`gdt::init_cpu`] (the
/// gates name its code segment).
pub fn init() {
    // SAFETY: boot CPU, interrupts off, nobody else uses the table yet; `__isr_table` is the
    // assembly table above.
    unsafe {
        let idt = &mut *IDT.0.get();
        let stubs = __irq_stubs.iter().map(|s| s.as_ptr() as usize);
        for (vector, entry) in __isr_table.iter().copied().chain(stubs).enumerate() {
            let double = vector as u64 == DOUBLE_FAULT;
            idt[vector] = Gate {
                lo: entry as u16,
                selector: gdt::KERNEL_CS,
                ist: match vector as u64 {
                    _ if double => gdt::IST_DOUBLE_FAULT,
                    NMI => gdt::IST_NMI,
                    _ => 0,
                },
                attributes: 0x8e, // present, DPL 0, interrupt gate
                mid: (entry >> 16) as u16,
                hi: (entry >> 32) as u32,
                zero: 0,
            };
        }
    }
    load();
}

/// Points this CPU at the table [`init`] filled.
pub fn load() {
    let p = Pointer {
        limit: (core::mem::size_of::<[Gate; 256]>() - 1) as u16,
        base: IDT.0.get() as u64,
    };
    // SAFETY: a filled table that lives forever.
    unsafe { asm!("lidt [{p}]", p = in(reg) &p, options(readonly, nostack)) };
}

/// The kernel's own NMI is the TLB shootdown: it may interrupt anything, so it takes no lock,
/// does not use GS and returns at once.
extern "C" fn nmi(rsp: usize) {
    super::mmu::shootdown_nmi(gdt::cpu_of_nmi_stack(rsp));
}

extern "C" fn handle(tf: &mut TrapFrame) {
    usercopy::close();
    let from_user = tf.is_from_user();
    if tf.vector >= 32 {
        super::irqchip::interrupt(tf.vector as u32);
        crate::sched::preempt_from_irq();
        if from_user {
            user::leave(tf);
        }
        return;
    }
    if tf.vector == PAGE_FAULT {
        // SAFETY: reading CR2 has no side effects; interrupts are off, so it is this fault's.
        unsafe { asm!("mov {}, cr2", out(reg) tf.cr2, options(nomem, nostack)) };
    }
    let info = FaultInfo::from_frame(tf);
    if from_user && tf.vector != DOUBLE_FAULT && tf.vector != MACHINE_CHECK {
        // A lazy page, committed now; anything else kills the process.
        crate::proc::user_fault(tf, &info);
        crate::sched::preempt_from_irq();
        user::leave(tf);
        return;
    }
    #[cfg(feature = "selftest")]
    if super::selftest::expected(tf) {
        return;
    }
    if tf.vector == PAGE_FAULT && crate::proc::kernel_fault_fixup(tf, &info) {
        return;
    }
    panic!(
        "unexpected exception in the kernel: {} at {:#x}\n{}",
        info.describe(),
        if info.memory { info.addr } else { tf.rip },
        tf
    );
}
