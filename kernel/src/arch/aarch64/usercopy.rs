//! The user-access routines of `proc::usercopy`: unprivileged `LDTR`/`STTR` loads and stores,
//! checked against EL0's permissions, so they work with PAN set and cannot touch kernel memory.
//! A fault inside them resumes at a landing pad that reports it (`fixup_target`).

use core::arch::global_asm;

global_asm!(
    r#"
.section .text
.balign 16
.global user_access_start
user_access_start:

// x0 = dst (kernel), x1 = src (user), x2 = len -> x0 = 0 (ok) / 1 (fault). Unaligned
// accesses are fine on Normal memory (SCTLR_EL1.A = 0).
.global user_copy_from_asm
user_copy_from_asm:
    cmp     x2, #8
    b.lo    2f
1:  ldtr    x3, [x1]
    add     x1, x1, #8
    str     x3, [x0], #8
    sub     x2, x2, #8
    cmp     x2, #8
    b.hs    1b
2:  cbz     x2, 4f
3:  ldtrb   w3, [x1]
    add     x1, x1, #1
    strb    w3, [x0], #1
    subs    x2, x2, #1
    b.ne    3b
4:  mov     x0, #0
    ret

// x0 = dst (user), x1 = src (kernel), x2 = len -> x0 = 0 (ok) / 1 (fault).
.global user_copy_to_asm
user_copy_to_asm:
    cmp     x2, #8
    b.lo    2f
1:  ldr     x3, [x1], #8
    sttr    x3, [x0]
    add     x0, x0, #8
    sub     x2, x2, #8
    cmp     x2, #8
    b.hs    1b
2:  cbz     x2, 4f
3:  ldrb    w3, [x1], #1
    sttrb   w3, [x0]
    add     x0, x0, #1
    subs    x2, x2, #1
    b.ne    3b
4:  mov     x0, #0
    ret

// x0 = address, w1 = value: a *privileged* store (self-test of PAN only).
.global pan_probe_store_asm
pan_probe_store_asm:
    str     w1, [x0]
    mov     x0, #0
    ret

// x0 = user address (4-byte aligned) -> x0 = value, x1 = 0 ok / 1 fault. An unprivileged load
// followed by a barrier: acquire ordering, like LDAR.
.global user_load_u32_asm
user_load_u32_asm:
    ldtr    w0, [x0]
    dmb     ish
    mov     x1, #0
    ret

.global user_access_end
user_access_end:

// Fault landing pads (outside the covered range).
.global user_copy_fault
user_copy_fault:
    mov     x0, #1
    ret
.global user_load_fault
user_load_fault:
    mov     x0, #0
    mov     x1, #1
    ret
"#
);

unsafe extern "C" {
    fn user_copy_from_asm(dst: *mut u8, src: *const u8, len: usize) -> u64;
    fn user_copy_to_asm(dst: *mut u8, src: *const u8, len: usize) -> u64;
    #[cfg(feature = "selftest")]
    fn pan_probe_store_asm(addr: usize, v: u32) -> u64;
    fn user_load_u32_asm(addr: usize) -> U32Result;
    static user_access_start: u8;
    static user_access_end: u8;
}

#[repr(C)]
struct U32Result {
    value: u64,
    fault: u64,
}

fn addr_of(f: unsafe extern "C" fn()) -> usize {
    f as usize
}

unsafe extern "C" {
    fn user_copy_fault();
    fn user_load_fault();
}

/// If `pc` is inside a user-access routine, returns the address to resume at after an
/// unrecoverable fault.
pub fn fixup_target(pc: u64) -> Option<u64> {
    let start = &raw const user_access_start as u64;
    let end = &raw const user_access_end as u64;
    if !(start..end).contains(&pc) {
        return None;
    }
    let load = user_load_u32_asm as *const () as u64;
    if pc >= load {
        Some(addr_of(user_load_fault) as u64)
    } else {
        Some(addr_of(user_copy_fault) as u64)
    }
}

/// Do kernel accesses to user memory outside these routines fault (PAN)?
pub fn user_access_guarded() -> bool {
    super::cpu::has_pan()
}

/// Copies `len` bytes from user address `src`; false on a fault.
///
/// # Safety
/// `dst` must be valid for writes of `len` bytes and `[src, src+len)` must be in the user half.
pub unsafe fn copy_from_user(dst: *mut u8, src: usize, len: usize) -> bool {
    // SAFETY: the caller's contract; user accesses are covered by the fixup.
    unsafe { user_copy_from_asm(dst, src as *const u8, len) == 0 }
}

/// Copies `len` bytes to user address `dst`; false on a fault.
///
/// # Safety
/// `src` must be valid for reads of `len` bytes and `[dst, dst+len)` must be in the user half.
pub unsafe fn copy_to_user(dst: usize, src: *const u8, len: usize) -> bool {
    // SAFETY: as in `copy_from_user`.
    unsafe { user_copy_to_asm(dst as *mut u8, src, len) == 0 }
}

/// Loads a user `u32` with acquire ordering; `None` on a fault.
///
/// # Safety
/// `addr` must be 4-byte aligned and in the user half.
pub unsafe fn load_user_u32(addr: usize) -> Option<u32> {
    // SAFETY: the caller's contract; the load is covered by the fixup.
    let r = unsafe { user_load_u32_asm(addr) };
    (r.fault == 0).then_some(r.value as u32)
}

/// A *privileged* store to a user address, for the self-test of PAN; false if it faulted.
///
/// # Safety
/// `addr` must be a user address the caller may overwrite should the store succeed.
#[cfg(feature = "selftest")]
pub unsafe fn probe_privileged_store(addr: usize, v: u32) -> bool {
    // SAFETY: the store is covered by the fault fixup.
    unsafe { pan_probe_store_asm(addr, v) == 0 }
}
