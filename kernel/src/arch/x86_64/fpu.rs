/// The FXSAVE area (x87 and SSE state).
#[repr(C, align(16))]
pub struct FpState {
    pub bytes: [u8; 512],
}

impl FpState {
    pub const fn new() -> Self {
        Self { bytes: [0; 512] }
    }
}

impl Default for FpState {
    fn default() -> Self {
        Self::new()
    }
}

/// # Safety
/// `state` must be valid for writes.
pub unsafe fn save(_state: *mut FpState) {
    missing!("FP state save")
}

/// # Safety
/// `state` must hold a saved state.
pub unsafe fn restore(_state: *const FpState) {
    missing!("FP state restore")
}
