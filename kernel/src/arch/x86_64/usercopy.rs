//! The user-access routines of `proc::usercopy`: plain loads and stores between `stac` and
//! `clac`, so that with SMAP every *other* kernel access to user memory faults. A fault inside
//! them resumes at a landing pad that reports it (`fixup_target`). SMEP keeps the kernel from
//! running user pages.

use core::arch::x86_64::__cpuid_count;
use core::arch::{asm, global_asm};
use core::sync::atomic::{AtomicBool, Ordering};

const CR4_SMEP: u64 = 1 << 20;
const CR4_SMAP: u64 = 1 << 21;

static SMAP: AtomicBool = AtomicBool::new(false);

global_asm!(
    r#"
.section .text
.balign 16
.global user_access_start
user_access_start:

// rdi = dst, rsi = src, rdx = len -> rax = 0 (ok) / 1 (fault). Either side may be user memory.
.global user_copy_asm
user_copy_asm:
    mov rcx, rdx
    rep movsb
    xor eax, eax
    ret

// rdi = address, esi = value: a store *without* `stac` (self-test of SMAP only).
.global user_probe_store_asm
user_probe_store_asm:
    mov [rdi], esi
    xor eax, eax
    ret

// rdi = user address (4-byte aligned) -> rax = value, rdx = 0 ok / 1 fault. A load is an
// acquire load on x86_64.
.global user_load_u32_asm
user_load_u32_asm:
    mov eax, [rdi]
    xor edx, edx
    ret

.global user_access_end
user_access_end:

// Fault landing pads (outside the covered range).
.global user_copy_fault
user_copy_fault:
    mov eax, 1
    ret
.global user_load_fault
user_load_fault:
    xor eax, eax
    mov edx, 1
    ret
"#
);

#[repr(C)]
struct U32Result {
    value: u64,
    fault: u64,
}

unsafe extern "C" {
    fn user_copy_asm(dst: *mut u8, src: *const u8, len: usize) -> u64;
    #[cfg(feature = "selftest")]
    fn user_probe_store_asm(addr: usize, v: u32) -> u64;
    fn user_load_u32_asm(addr: usize) -> U32Result;
    fn user_copy_fault();
    fn user_load_fault();
    static user_access_start: u8;
    static user_access_end: u8;
}

/// Turns on SMEP and SMAP where this CPU has them. Once per CPU.
pub(super) fn init_cpu() {
    let ebx = __cpuid_count(7, 0).ebx;
    let mut bits = 0;
    if ebx & (1 << 7) != 0 {
        bits |= CR4_SMEP;
    }
    if ebx & (1 << 20) != 0 {
        bits |= CR4_SMAP;
    }
    // SAFETY: the kernel runs no user page, and touches user memory only through the routines
    // here.
    unsafe {
        asm!("mov {t}, cr4", "or {t}, {bits}", "mov cr4, {t}",
            t = out(reg) _, bits = in(reg) bits, options(nostack));
    }
    if bits & CR4_SMAP != 0 {
        SMAP.store(true, Ordering::Relaxed);
    }
}

/// Lets the kernel reach user memory until [`close`].
fn open() {
    if SMAP.load(Ordering::Relaxed) {
        // SAFETY: sets RFLAGS.AC; `stac` exists where SMAP does.
        unsafe { asm!("stac", options(nostack)) };
    }
}

/// Back to SMAP faulting on user memory. Also the first thing every interrupt and exception
/// does: neither clears RFLAGS.AC, and user space may set it (`iretq` restores it afterwards).
pub(super) fn close() {
    if SMAP.load(Ordering::Relaxed) {
        // SAFETY: clears RFLAGS.AC; `clac` exists where SMAP does.
        unsafe { asm!("clac", options(nostack)) };
    }
}

/// If `pc` is inside a user-access routine, returns the address to resume at after an
/// unrecoverable fault.
pub fn fixup_target(pc: u64) -> Option<u64> {
    let start = &raw const user_access_start as u64;
    let end = &raw const user_access_end as u64;
    if !(start..end).contains(&pc) {
        return None;
    }
    let pad: unsafe extern "C" fn() = if pc >= user_load_u32_asm as *const () as u64 {
        user_load_fault
    } else {
        user_copy_fault
    };
    Some(pad as usize as u64)
}

/// Do kernel accesses to user memory outside these routines fault (SMAP)?
pub fn user_access_guarded() -> bool {
    SMAP.load(Ordering::Relaxed)
}

/// Copies `len` bytes from user address `src`; false on a fault.
///
/// # Safety
/// `dst` must be valid for writes of `len` bytes and `[src, src+len)` must be in the user half.
pub unsafe fn copy_from_user(dst: *mut u8, src: usize, len: usize) -> bool {
    open();
    // SAFETY: the caller's contract; user accesses are covered by the fixup.
    let fault = unsafe { user_copy_asm(dst, src as *const u8, len) };
    close();
    fault == 0
}

/// Copies `len` bytes to user address `dst`; false on a fault (CR0.WP makes read-only user
/// pages fault for the kernel too).
///
/// # Safety
/// `src` must be valid for reads of `len` bytes and `[dst, dst+len)` must be in the user half.
pub unsafe fn copy_to_user(dst: usize, src: *const u8, len: usize) -> bool {
    open();
    // SAFETY: as in `copy_from_user`.
    let fault = unsafe { user_copy_asm(dst as *mut u8, src, len) };
    close();
    fault == 0
}

/// Loads a user `u32` with acquire ordering; `None` on a fault.
///
/// # Safety
/// `addr` must be 4-byte aligned and in the user half.
pub unsafe fn load_user_u32(addr: usize) -> Option<u32> {
    open();
    // SAFETY: the caller's contract; the load is covered by the fixup.
    let r = unsafe { user_load_u32_asm(addr) };
    close();
    (r.fault == 0).then_some(r.value as u32)
}

/// A store to a user address without opening SMAP, for its self-test; false if it faulted.
///
/// # Safety
/// `addr` must be a user address the caller may overwrite should the store succeed.
#[cfg(feature = "selftest")]
pub unsafe fn probe_privileged_store(addr: usize, v: u32) -> bool {
    // SAFETY: the store is covered by the fault fixup.
    unsafe { user_probe_store_asm(addr, v) == 0 }
}
