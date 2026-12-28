//! Kernel thread context switch.
//!
//! Only callee-saved state is switched here (the switch is a function call); caller-saved and
//! interrupt state already lives on the thread's own stack. FP/SSE state is NOT switched: the
//! kernel is soft-float. The scheduler saves and restores it for user threads (`fpu`).

use core::arch::{asm, global_asm};

/// Callee-saved registers of a switched-out thread. Layout shared with `cpu_switch_to`.
#[repr(C)]
#[derive(Default, Debug)]
pub struct Context {
    pub rbx: u64,
    pub rbp: u64,
    pub r12: u64,
    pub r13: u64,
    pub r14: u64,
    pub r15: u64,
    pub rsp: u64,
    pub rip: u64,
    /// User TLS base, switched with the thread.
    pub fs_base: u64,
}

impl Context {
    /// Context for a new thread: starts in `thread_trampoline`, which calls
    /// `thread_start(arg0, arg1)` on the given stack.
    pub fn new_thread(stack_top: usize, arg0: usize, arg1: usize) -> Self {
        Self {
            r12: arg0 as u64,
            r13: arg1 as u64,
            // 16-byte aligned here, so the `call` leaves what the ABI expects at entry.
            rsp: (stack_top & !15) as u64,
            rip: thread_trampoline as *const () as u64,
            ..Default::default()
        }
    }
}

global_asm!(
    r#"
.section .text
.global cpu_switch_to
cpu_switch_to:
    mov [rdi + 0], rbx
    mov [rdi + 8], rbp
    mov [rdi + 16], r12
    mov [rdi + 24], r13
    mov [rdi + 32], r14
    mov [rdi + 40], r15
    pop rax                     /* where `prev` goes on */
    mov [rdi + 48], rsp
    mov [rdi + 56], rax
    mov rbx, [rsi + 0]
    mov rbp, [rsi + 8]
    mov r12, [rsi + 16]
    mov r13, [rsi + 24]
    mov r14, [rsi + 32]
    mov r15, [rsi + 40]
    mov rsp, [rsi + 48]
    jmp qword ptr [rsi + 56]

.global thread_trampoline
thread_trampoline:
    mov rdi, r12
    mov rsi, r13
    xor ebp, ebp                /* terminate frame-pointer chains */
    call thread_start
    ud2
"#
);

unsafe extern "C" {
    fn cpu_switch_to(prev: *mut Context, next: *const Context);
    fn thread_trampoline();
}

const MSR_FS_BASE: u32 = 0xc000_0100;

/// Saves the current callee-saved state into `prev` and resumes `next`.
///
/// # Safety
/// IRQs must be masked; `prev` must be the running thread's context and `next` a context that
/// was saved by this function or built with [`Context::new_thread`], whose stack is still alive.
#[inline(always)]
pub unsafe fn switch(prev: *mut Context, next: *const Context) {
    let (lo, hi): (u32, u32);
    // SAFETY: the FS base belongs to the running thread (the kernel does not use FS); the rest
    // is guaranteed by the caller.
    unsafe {
        asm!("rdmsr", in("ecx") MSR_FS_BASE, out("eax") lo, out("edx") hi,
            options(nomem, nostack, preserves_flags));
        let old = u64::from(lo) | (u64::from(hi) << 32);
        (*prev).fs_base = old;
        let new = (*next).fs_base;
        if new != old {
            asm!("wrmsr", in("ecx") MSR_FS_BASE, in("eax") new as u32,
                in("edx") (new >> 32) as u32, options(nostack, preserves_flags));
        }
        cpu_switch_to(prev, next);
    }
}
