//! Ring 3 (P2.6): the `syscall`/`sysret` path, a first user task and its self-test.
//!
//! The entry swaps to the kernel's `GS` and stack, builds the same [`Frame`] an exception does,
//! calls [`dispatch`] and returns with `sysretq`. A user task ends by `exit` or by a fault; both
//! unwind to the `run_user` call that started it. The numbers below are provisional: the real
//! `sora-abi` numbering replaces them when the userspace ABI is ported.
//!
//! The test programs are position-independent machine code in this file, copied to a user page.
//! Each runs on a page mapped user-only (code r-x, stack rw- NX) at an address the kernel's
//! identity map never uses.

use core::arch::global_asm;
use core::sync::atomic::{AtomicBool, AtomicU64, Ordering::*};

use crate::cpu::{enable_user_protections, rdmsr, wrmsr};
use crate::frames;
use crate::gdt::{self, KERNEL_CS, USER_DS};
use crate::idt::Frame;
use crate::paging;
use crate::serial::halt;

const MSR_EFER: u32 = 0xc000_0080;
const MSR_STAR: u32 = 0xc000_0081;
const MSR_LSTAR: u32 = 0xc000_0082;
const MSR_SFMASK: u32 = 0xc000_0084;
/// Cleared on entry: IF, TF, DF, NT, AC (so the handler starts with interrupts off and SMAP in
/// its default state).
const SFMASK: u64 = 0x200 | 0x100 | 0x400 | 0x4000 | 0x40000;

pub const SYS_EXIT: u64 = 0;
pub const SYS_WRITE: u64 = 1;
pub const SYS_ADD: u64 = 2;
pub const SYS_GETCPU: u64 = 3;
const ENOSYS: i64 = -38;
const EFAULT: i64 = -14;
const EINVAL: i64 = -22;

/// Where the test task lives (PML4 slot 254: nothing of the kernel is mapped there).
const USER_CODE: u64 = 0x0000_7f00_0000_0000;
const USER_STACK: u64 = USER_CODE + 0x10_0000;
const USER_STACK_PAGES: u64 = 2;

static SMAP: AtomicBool = AtomicBool::new(false);

global_asm!(
    r#"
.section .text.syscall, "ax"
.global syscall_entry
syscall_entry:
    swapgs
    mov gs:[{user_rsp}], rsp
    mov rsp, gs:[{kstack}]
    push {user_ss}
    push qword ptr gs:[{user_rsp}]
    push r11
    push {user_cs}
    push rcx
    push 0
    push 0x80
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
    call {dispatch}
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
    pop rcx
    add rsp, 8
    pop r11
    pop rsp
    swapgs
    sysretq

// run_user(rip, rsp) -> exit code: enters ring 3 and returns when the task exits or faults.
.global run_user
run_user:
    push rbx
    push rbp
    push r12
    push r13
    push r14
    push r15
    mov gs:[{resume_rsp}], rsp
    push {user_ss}
    push rsi
    push 0x202
    push {user_cs}
    push rdi
    swapgs
    iretq

// user_resume(code) -> !: abandons the kernel stack of the task and returns `code` from run_user.
.global user_resume
user_resume:
    mov rsp, gs:[{resume_rsp}]
    mov rax, rdi
    pop r15
    pop r14
    pop r13
    pop r12
    pop rbp
    pop rbx
    ret
.text
"#,
    user_rsp = const 16,
    kstack = const 8,
    resume_rsp = const 24,
    user_ss = const USER_DS as u64,
    user_cs = const gdt::USER_CS as u64,
    dispatch = sym dispatch,
);

unsafe extern "C" {
    fn syscall_entry();
    fn run_user(rip: u64, rsp: u64) -> u64;
    fn user_resume(code: u64) -> !;
}

/// Enables `syscall` on this CPU and points it at the entry. After this CPU's GDT is loaded.
pub fn init_cpu() {
    wrmsr(MSR_EFER, rdmsr(MSR_EFER) | 1);
    // STAR: syscall loads CS from bits 47:32 (SS follows at +8); sysret loads SS from bits 63:48
    // plus 8 and CS plus 16, which is why the GDT has user data before user code.
    wrmsr(MSR_STAR, (0x10u64 << 48) | (u64::from(KERNEL_CS) << 32));
    wrmsr(MSR_LSTAR, syscall_entry as *const () as u64);
    wrmsr(MSR_SFMASK, SFMASK);
    let (_, smap) = enable_user_protections();
    if smap {
        SMAP.store(true, Relaxed);
    }
}

// ---- the system calls ---------------------------------------------------------------------

/// Called by the entry with the saved registers; the result goes back in `rax`.
extern "C" fn dispatch(f: &mut Frame) {
    let ret: i64 = match f.rax {
        SYS_EXIT => exit(f.rdi),
        SYS_WRITE => write(f.rdi, f.rsi),
        SYS_ADD => f.rdi.wrapping_add(f.rsi) as i64,
        SYS_GETCPU => gdt::index() as i64,
        _ => ENOSYS,
    };
    f.rax = ret as u64;
}

fn exit(code: u64) -> ! {
    // SAFETY: we are on the kernel stack of a task started by `run_user` on this CPU.
    unsafe { user_resume(code & 0xffff) }
}

/// `write(ptr, len)`: prints up to 200 bytes of user text on the console, as one line.
fn write(ptr: u64, len: u64) -> i64 {
    const MAX: u64 = 200;
    if len > MAX {
        return EINVAL;
    }
    if !paging::user_range_ok(ptr, len, false) {
        return EFAULT;
    }
    let mut buf = [0u8; MAX as usize];
    let n = len as usize;
    copy_from_user(&mut buf[..n], ptr);
    match core::str::from_utf8(&buf[..n]) {
        Ok(s) => {
            say!("user: {}", s.trim_end());
            len as i64
        }
        Err(_) => EINVAL,
    }
}

/// Copies from a user address already checked with `user_range_ok`. With SMAP the kernel must
/// say it means to (`stac`/`clac`); without it the access is plain.
fn copy_from_user(dst: &mut [u8], src: u64) {
    let smap = SMAP.load(Relaxed);
    // SAFETY: the range was checked mapped and user-readable; `stac`/`clac` only when the CPU
    // has SMAP (they are #UD otherwise).
    unsafe {
        if smap {
            core::arch::asm!("stac", options(nomem, nostack));
        }
        core::ptr::copy_nonoverlapping(src as *const u8, dst.as_mut_ptr(), dst.len());
        if smap {
            core::arch::asm!("clac", options(nomem, nostack));
        }
    }
}

// ---- faults in ring 3 ---------------------------------------------------------------------

static FAULT_VECTOR: AtomicU64 = AtomicU64::new(0);
static FAULT_ERROR: AtomicU64 = AtomicU64::new(0);
static FAULT_CR2: AtomicU64 = AtomicU64::new(0);
static FAULT_RIP: AtomicU64 = AtomicU64::new(0);
const FAULTED: u64 = 1 << 32;

/// A user task faulted: record it and end the task (the kernel goes on).
pub fn user_fault(f: &Frame, cr2: u64) -> ! {
    FAULT_VECTOR.store(f.vector, Relaxed);
    FAULT_ERROR.store(f.error, Relaxed);
    FAULT_CR2.store(cr2, Relaxed);
    FAULT_RIP.store(f.rip, Relaxed);
    // SAFETY: as in `exit`; the fault came from ring 3, so the task's frame is the top of this
    // stack and nothing of the kernel lives below `run_user`'s frame.
    unsafe { user_resume(FAULTED) }
}

// ---- the test programs --------------------------------------------------------------------

global_asm!(
    r#"
.section .rodata
.balign 16
.global uprog_start
uprog_start:
.global uprog_hello
uprog_hello:
    lea rdi, [rip + 90f]
    mov esi, 17
    mov eax, 1
    syscall
    cmp rax, 17
    jne 8f
    mov edi, 40
    mov esi, 2
    mov eax, 2
    syscall
    cmp rax, 42
    jne 8f
    mov eax, 3
    syscall
    test rax, rax
    jnz 8f
    mov eax, 999
    syscall
    cmp rax, -38
    jne 8f
    mov edi, 0x200000
    mov esi, 16
    mov eax, 1
    syscall
    cmp rax, -14
    jne 8f
    xor edi, edi
    xor eax, eax
    syscall
8:  mov edi, 1
    xor eax, eax
    syscall
    ud2
90: .ascii "hello from ring 3" // 17 bytes
91:
.balign 16
.global uprog_kread
uprog_kread:
    mov eax, 0x200000
    mov al, [rax]
    ud2
.balign 16
.global uprog_cli
uprog_cli:
    cli
    ud2
.balign 16
.global uprog_wcode
uprog_wcode:
    lea rax, [rip + uprog_wcode]
    mov byte ptr [rax], 0
    ud2
.balign 16
.global uprog_xstack
uprog_xstack:
    lea rax, [rsp - 8]
    jmp rax
.global uprog_end
uprog_end:
.text
"#
);

unsafe extern "C" {
    static uprog_start: u8;
    static uprog_end: u8;
    static uprog_hello: u8;
    static uprog_kread: u8;
    static uprog_cli: u8;
    static uprog_wcode: u8;
    static uprog_xstack: u8;
}

fn fatal(msg: &str) -> ! {
    say!("kernel: user: FAILED: {}", msg);
    halt()
}

enum Outcome {
    Exit(u64),
    Fault { vector: u64, error: u64, cr2: u64 },
}

/// Runs the test program at `entry` (an address inside the image) from a fresh stack.
fn run(entry: *const u8) -> Outcome {
    let off = entry as u64 - (&raw const uprog_start) as u64;
    // SAFETY: the code page holds the image; the stack page is mapped user rw-. Interrupts are
    // off (kmain's state). `run_user` returns when the task exits or faults.
    let code = unsafe { run_user(USER_CODE + off, USER_STACK + USER_STACK_PAGES * 4096 - 8) };
    if code & FAULTED != 0 {
        Outcome::Fault {
            vector: FAULT_VECTOR.load(Relaxed),
            error: FAULT_ERROR.load(Relaxed),
            cr2: FAULT_CR2.load(Relaxed),
        }
    } else {
        Outcome::Exit(code)
    }
}

/// Maps the test task's pages, runs the programs and reports. Boot CPU, after `init_cpu`.
pub fn selftest() {
    let len = (&raw const uprog_end) as u64 - (&raw const uprog_start) as u64;
    if len > 4096 {
        fatal("the test programs do not fit in one page");
    }
    let (code_pa, stack_pa) =
        frames::with(|f| (f.alloc(), f.alloc_contiguous(USER_STACK_PAGES as usize)));
    let (Some(code_pa), Some(stack_pa)) = (code_pa, stack_pa) else {
        fatal("no frames for the user task");
    };
    // SAFETY: both frames are fresh RAM, identity-mapped rw- in the kernel's tables; the image is
    // `len` bytes of `.rodata`.
    unsafe {
        core::ptr::write_bytes(code_pa as *mut u8, 0, 4096);
        core::ptr::copy_nonoverlapping(&raw const uprog_start, code_pa as *mut u8, len as usize);
        core::ptr::write_bytes(stack_pa as *mut u8, 0, (USER_STACK_PAGES * 4096) as usize);
    }
    paging::map_user(USER_CODE, code_pa, 4096, paging::USER_TEXT);
    paging::map_user(
        USER_STACK,
        stack_pa,
        USER_STACK_PAGES * 4096,
        paging::USER_DATA,
    );
    let (has_smep, has_smap) = crate::cpu::user_protections();
    say!(
        "kernel: user: syscall on; smep {}, smap {}; task pages at {:#x} (code r-x) and {:#x} (stack rw- NX)",
        if has_smep { "on" } else { "unsupported" },
        if has_smap { "on" } else { "unsupported" },
        USER_CODE,
        USER_STACK
    );

    match run(&raw const uprog_hello) {
        Outcome::Exit(0) => {
            say!("kernel: user: syscall test ok (write, add, getcpu, unknown number, bad pointer)")
        }
        Outcome::Exit(c) => {
            say!("kernel: user: FAILED: the syscall test exited with code {c}");
            halt()
        }
        Outcome::Fault { vector, error, cr2 } => {
            say!(
                "kernel: user: FAILED: the syscall test faulted: vector {vector} error {error:#x} cr2 {cr2:#x}"
            );
            halt()
        }
    }

    // (name, program, vector, error code, cr2 or 0 when not a page fault)
    let faults: [(&str, *const u8, u64, u64, u64); 4] = [
        ("kernel read", &raw const uprog_kread, 14, 0x5, 0x20_0000),
        ("cli", &raw const uprog_cli, 13, 0, 0),
        (
            "code write",
            &raw const uprog_wcode,
            14,
            0x7,
            USER_CODE + (&raw const uprog_wcode as u64 - &raw const uprog_start as u64),
        ),
        (
            "stack exec",
            &raw const uprog_xstack,
            14,
            0x15,
            USER_STACK + USER_STACK_PAGES * 4096 - 16,
        ),
    ];
    for (name, prog, want_vec, want_err, want_cr2) in faults {
        match run(prog) {
            Outcome::Fault { vector, error, cr2 }
                if vector == want_vec
                    && error == want_err
                    && (want_vec != 14 || cr2 == want_cr2) =>
            {
                if vector == 14 {
                    say!("kernel: user: fault test {name} ok (#PF error {error:#x}, cr2 {cr2:#x})");
                } else {
                    say!("kernel: user: fault test {name} ok (#GP error {error:#x})");
                }
            }
            Outcome::Fault { vector, error, cr2 } => {
                say!(
                    "kernel: user: FAILED: fault test {name}: vector {vector} error {error:#x} cr2 {cr2:#x}, wanted vector {want_vec} error {want_err:#x}"
                );
                halt()
            }
            Outcome::Exit(c) => {
                say!(
                    "kernel: user: FAILED: fault test {name}: the task exited ({c}) instead of faulting"
                );
                halt()
            }
        }
    }
    say!("kernel: user: ok");
}
