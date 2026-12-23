//! Ring 3: the `syscall` entry and `sysretq` back, and what every return to ring 3 does.
//! Interrupts and exceptions from ring 3 enter through `idt`, which calls [`leave`] too.
//!
//! In the kernel the GS base is this CPU's `PerCpu`; `swapgs` trades it with the user's (always
//! 0: user space cannot move it, `CR4.FSGSBASE` off) on the way out and back on the way in.
//! A thread's `TrapFrame` is the top of its kernel stack. Each return to ring 3 points `rsp0`
//! (interrupts) and `PerCpuArch::kernel_rsp` (`syscall`) past the frame it is returning from,
//! so the scheduler has nothing to switch.

use core::arch::{asm, global_asm};
use core::mem::offset_of;
use core::sync::atomic::Ordering;

use super::exceptions::{TRAP_FRAME_SIZE, TrapFrame};
use super::{gdt, usercopy};
use crate::arch::cpu::{self, PerCpuArch};
use crate::percpu::{self, PerCpu};

const MSR_EFER: u32 = 0xc000_0080;
const MSR_STAR: u32 = 0xc000_0081;
const MSR_LSTAR: u32 = 0xc000_0082;
const MSR_SFMASK: u32 = 0xc000_0084;
const MSR_KERNEL_GS_BASE: u32 = 0xc000_0102;
const EFER_SCE: u64 = 1;
/// Cleared on `syscall`: TF, IF, DF, IOPL, NT, AC.
const SFMASK: u64 = 0x100 | 0x200 | 0x400 | 0x3000 | 0x4000 | 0x4_0000;
const CR0_MP: u64 = 1 << 1;
const CR0_EM: u64 = 1 << 2;
const CR0_TS: u64 = 1 << 3;
const CR0_NE: u64 = 1 << 5;
const CR4_TSD: u64 = 1 << 2;
const CR4_PCE: u64 = 1 << 8;
const CR4_FSGSBASE: u64 = 1 << 16;
/// First address past the lower half.
const LOWER_HALF_END: u64 = 1 << 47;

// The frame is pushed as an interrupt's would be (`idt`), so generic code sees one `TrapFrame`.
global_asm!(
    r#"
.section .text
.global syscall_entry
syscall_entry:
    swapgs
    mov gs:[{user_rsp}], rsp
    mov rsp, gs:[{kernel_rsp}]
    push {user_ss}
    push qword ptr gs:[{user_rsp}]
    push r11                /* RFLAGS */
    push {user_cs}
    push rcx                /* RIP */
    push 0                  /* error code */
    push 0x80               /* vector: a system call */
    push 0                  /* CR2 */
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
    sub rsp, 8              /* 16-byte aligned at the call */
    cld
    call {syscall}
    add rsp, 8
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
    add rsp, 24             /* CR2, vector, error code */
    pop rcx                 /* RIP */
    add rsp, 8              /* CS */
    pop r11                 /* RFLAGS */
    pop rsp
    swapgs
    sysretq
"#,
    user_rsp = const offset_of!(PerCpu, arch) + offset_of!(PerCpuArch, user_rsp),
    kernel_rsp = const offset_of!(PerCpu, arch) + offset_of!(PerCpuArch, kernel_rsp),
    user_ss = const gdt::USER_DS as u64,
    user_cs = const gdt::USER_CS as u64,
    syscall = sym syscall,
);

unsafe extern "C" {
    fn syscall_entry();
}

fn wrmsr(msr: u32, value: u64) {
    // SAFETY: the callers write MSRs that exist on every x86_64 CPU, with values that keep the
    // kernel running.
    unsafe {
        asm!("wrmsr", in("ecx") msr, in("eax") value as u32, in("edx") (value >> 32) as u32,
            options(nostack, preserves_flags))
    };
}

fn rdmsr(msr: u32) -> u64 {
    let (lo, hi): (u32, u32);
    // SAFETY: reading an architectural MSR has no side effects.
    unsafe {
        asm!("rdmsr", in("ecx") msr, out("eax") lo, out("edx") hi,
            options(nomem, nostack, preserves_flags))
    };
    u64::from(lo) | (u64::from(hi) << 32)
}

/// What ring 3 needs on this CPU: `syscall`, SMEP and SMAP, native FPU errors. After its GDT.
pub fn init_cpu() {
    wrmsr(MSR_EFER, rdmsr(MSR_EFER) | EFER_SCE);
    // `syscall` loads CS from bits 47:32 and SS 8 above; `sysretq` loads SS from bits 63:48
    // plus 8 and CS plus 16, hence user data before user code in the GDT.
    let sysret_base = u64::from(gdt::USER_DS - 8);
    wrmsr(
        MSR_STAR,
        (sysret_base << 48) | (u64::from(gdt::KERNEL_CS) << 32),
    );
    wrmsr(MSR_LSTAR, syscall_entry as *const () as u64);
    wrmsr(MSR_SFMASK, SFMASK);
    wrmsr(MSR_KERNEL_GS_BASE, 0);
    // SAFETY: x87/SSE errors as exceptions (#MF, #XM) and no lazy-FPU traps; ring 3 gets no
    // `wrgsbase`, which the `swapgs` pairing relies on, and no `rdtsc` or `rdpmc`: as on
    // aarch64, user space reads time through `CLOCK_GET`.
    unsafe {
        asm!("mov {t}, cr0", "and {t}, {clear}", "or {t}, {set}", "mov cr0, {t}",
            t = out(reg) _, clear = in(reg) !(CR0_EM | CR0_TS), set = in(reg) CR0_MP | CR0_NE,
            options(nostack));
        asm!("mov {t}, cr4", "and {t}, {clear}", "or {t}, {set}", "mov cr4, {t}",
            t = out(reg) _, clear = in(reg) !(CR4_FSGSBASE | CR4_PCE), set = in(reg) CR4_TSD,
            options(nostack));
    }
    usercopy::init_cpu();
}

/// A system call, with interrupts off on entry.
extern "C" fn syscall(tf: &mut TrapFrame) {
    cpu::irq_enable();
    crate::syscall::dispatch(tf);
    cpu::irq_disable();
    crate::sched::preempt_from_irq();
    leave(tf);
}

/// The last thing before going back to ring 3 from an entry, interrupts off: a thread told to
/// exit does so here; otherwise the next entry is set up.
pub(super) fn leave(tf: &mut TrapFrame) {
    crate::proc::return_to_user_hook(tf);
    arm(tf);
}

/// Points this CPU's entries from ring 3 at the stack `tf` is the top of.
fn arm(tf: &mut TrapFrame) {
    // `iretq` and `sysretq` fault in ring 0 on a non-canonical RIP, which ring 3 can ask for as a
    // thread's entry point (no `syscall` can return there: the last page of the lower half is
    // never mapped). Address 0 is never mapped either: the thread faults there, in ring 3.
    if tf.rip >= LOWER_HALF_END {
        tf.rip = 0;
    }
    let top = core::ptr::from_mut(tf) as u64 + TRAP_FRAME_SIZE as u64;
    percpu::this().arch.kernel_rsp.store(top, Ordering::Relaxed);
    // SAFETY: interrupts are off, so this is the CPU the thread leaves from, and `top` is the
    // end of the frame at the top of its kernel stack.
    unsafe { gdt::set_rsp0(percpu::id(), top) };
}

/// Restores `tf` and enters ring 3.
///
/// # Safety
/// `tf` must live at the very top of the current thread's kernel stack (the next entry from
/// ring 3 reuses that memory) and describe a ring 3 context.
pub unsafe fn return_to_user(tf: *const TrapFrame) -> ! {
    cpu::irq_disable();
    // SAFETY: the caller's frame, which nothing else refers to now.
    arm(unsafe { &mut *tf.cast_mut() });
    // SAFETY: `isr_return` pops a `TrapFrame` from RSP and, for ring 3, does the `swapgs`.
    unsafe { asm!("mov rsp, {tf}", "jmp isr_return", tf = in(reg) tf, options(noreturn)) }
}
