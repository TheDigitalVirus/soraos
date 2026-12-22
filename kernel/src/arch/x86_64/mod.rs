//! x86_64 (ADR-048, P1.4b): the same interface as `aarch64`, being filled in.
//!
//! **This architecture does not boot this kernel yet.** What is a single instruction or a plain
//! data layout is written; everything that needs bring-up code (paging, interrupts, timer, SMP,
//! context switch, user access) stops with `missing!` until it is ported from `kernel-x64`.
//! Nothing here is exercised by a test: it only has to compile.

/// A part of the port that does not exist yet.
macro_rules! missing {
    ($what:literal) => {
        unimplemented!(concat!("x86_64: ", $what, " is not ported yet"))
    };
}

pub mod boot;
pub mod context;
pub mod cpu;
pub mod exceptions;
pub mod firmware;
pub mod fpu;
pub mod irqchip;
pub mod mmio;
pub mod mmu;
pub mod psci;
pub mod timer;
pub mod usercopy;

pub use exceptions::TrapFrame;

/// How this architecture learns about the machine at boot: the ACPI tables.
#[derive(Clone, Copy, Debug)]
pub struct Firmware {
    /// Physical address of the ACPI RSDP, from the loader's `BootInfo`.
    pub rsdp: u64,
}
