//! aarch64 (ARMv8-A) support: boot, exceptions, MMU, GIC, generic timer, PSCI.

pub mod boot;
pub mod context;
pub mod cpu;
pub mod exceptions;
pub mod firmware;
pub mod fpu;
pub mod gic;
pub mod input;
pub mod irqchip;
pub mod layout;
pub mod mmio;
pub mod mmu;
pub mod pci;
pub mod psci;
pub mod rtc;
mod start;
pub mod timer;
pub mod uart;
pub mod usercopy;

pub use exceptions::TrapFrame;

/// `EM_AARCH64`.
pub const ELF_MACHINE: u16 = 183;

/// How this architecture learns about the machine at boot: the device tree.
pub type Firmware = crate::dtb::Fdt;
