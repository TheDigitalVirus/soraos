//! User access with SMAP and a fault fixup (not ported yet).

pub fn fixup_target(_pc: u64) -> Option<u64> {
    None
}

pub fn user_access_guarded() -> bool {
    false
}

/// # Safety
/// `dst` valid for `len` bytes, the source range in the user half.
pub unsafe fn copy_from_user(_dst: *mut u8, _src: usize, _len: usize) -> bool {
    missing!("copy from user")
}

/// # Safety
/// `src` valid for `len` bytes, the destination range in the user half.
pub unsafe fn copy_to_user(_dst: usize, _src: *const u8, _len: usize) -> bool {
    missing!("copy to user")
}

/// # Safety
/// `addr` aligned and in the user half.
pub unsafe fn load_user_u32(_addr: usize) -> Option<u32> {
    missing!("user atomic load")
}

/// # Safety
/// `addr` a user address the caller may overwrite.
#[cfg(feature = "selftest")]
pub unsafe fn probe_privileged_store(_addr: usize, _v: u32) -> bool {
    missing!("SMAP probe")
}
