//! The machine description (ADR-048): built once at boot from the device tree (aarch64) and
//! read by the subsystems that used to parse the device tree themselves.

use crate::sync::Once;

pub use sora_platform::Platform;

static PLATFORM: Once<Platform> = Once::new();

/// Builds the global [`Platform`] from the boot device tree. Call once, on the boot CPU,
/// before anything reads [`get`].
pub fn init(fdt: &sora_fdt::Fdt<'_>) -> &'static Platform {
    PLATFORM.call_once(|| sora_platform::from_fdt(fdt))
}

/// The machine description; panics if called before [`init`].
pub fn get() -> &'static Platform {
    PLATFORM.get().expect("platform not initialised")
}
