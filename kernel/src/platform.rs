//! The machine description (ADR-048): built once at boot from the device tree (aarch64) or
//! the loader's `BootInfo` (x86_64) and read by the subsystems that used to parse the device tree themselves.

use crate::sync::Once;

pub use sora_platform::Platform;

static PLATFORM: Once<Platform> = Once::new();

/// Builds the global [`Platform`] from the boot device tree. Call once, on the boot CPU,
/// before anything reads [`get`].
pub fn init(fdt: &sora_fdt::Fdt<'_>) -> &'static Platform {
    let p = PLATFORM.call_once(|| sora_platform::from_fdt(fdt));
    if p.cmdline().len() < fdt.bootargs().len() {
        crate::warn!(
            "platform: command line cut at {} bytes",
            sora_platform::CMDLINE_CAP
        );
    }
    p
}

/// Builds the global [`Platform`] from the loader's `BootInfo` (x86_64), and the APIC ids of
/// the CPUs and the PCI ECAM windows ACPI lists. Interrupt controllers come later.
#[cfg(target_arch = "x86_64")]
pub fn init_from_bootinfo(
    info: &sora_boot::info::BootInfo,
    cpus: impl Iterator<Item = u64>,
    ecam: impl Iterator<Item = sora_platform::Ecam>,
) -> Result<&'static Platform, sora_platform::BootInfoError> {
    let mut p = sora_platform::from_bootinfo(info)?;
    for id in cpus {
        let cpu = sora_platform::Cpu {
            id,
            enable: sora_platform::CpuEnable::Startup,
        };
        if p.cpus.push(cpu).is_err() {
            break;
        }
    }
    for window in ecam {
        if p.ecam.push(window).is_err() {
            break;
        }
    }
    Ok(PLATFORM.call_once(|| p))
}

/// The machine description; panics if called before [`init`].
pub fn get() -> &'static Platform {
    PLATFORM.get().expect("platform not initialised")
}
