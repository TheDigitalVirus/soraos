//! x87 and SSE state, saved with FXSAVE.

use core::arch::asm;

const CR4_OSFXSR: u64 = 1 << 9;
const CR4_OSXMMEXCPT: u64 = 1 << 10;

/// The FXSAVE area.
#[repr(C, align(16))]
pub struct FpState {
    pub bytes: [u8; 512],
}

impl FpState {
    /// The reset state: all exceptions masked (FCW 0x037f, MXCSR 0x1f80).
    pub const fn new() -> Self {
        let mut bytes = [0; 512];
        bytes[0] = 0x7f;
        bytes[1] = 0x03;
        bytes[24] = 0x80;
        bytes[25] = 0x1f;
        Self { bytes }
    }
}

impl Default for FpState {
    fn default() -> Self {
        Self::new()
    }
}

/// Lets this CPU use SSE, with FXSAVE covering its registers.
pub fn init_cpu() {
    // SAFETY: both bits only enable what x86_64 guarantees.
    unsafe {
        asm!("mov {t}, cr4", "or {t}, {bits}", "mov cr4, {t}",
            t = out(reg) _, bits = in(reg) CR4_OSFXSR | CR4_OSXMMEXCPT, options(nostack));
    }
}

/// # Safety
/// `state` must be valid for writes.
pub unsafe fn save(state: *mut FpState) {
    // SAFETY: a 16-byte aligned 512-byte area, per the caller.
    unsafe { asm!("fxsave64 [{0}]", in(reg) state, options(nostack, preserves_flags)) };
}

/// # Safety
/// `state` must hold a saved state (or a new one).
pub unsafe fn restore(state: *const FpState) {
    // SAFETY: the caller's contract; the kernel holds nothing in these registers.
    unsafe { asm!("fxrstor64 [{0}]", in(reg) state, options(nostack, preserves_flags)) };
}
