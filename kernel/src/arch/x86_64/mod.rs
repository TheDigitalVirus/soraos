//! x86_64 (ADR-048, P1.4b): the same interface as `aarch64`, being filled in.
//!
//! **Bring-up in progress.** `start::kmain` runs boot page tables, the console on COM1,
//! exceptions (GDT, TSS, IDT), the `Platform`, `mm` (final page tables, frames, heap),
//! interrupts (local and I/O APIC), the timer, and then the generic scheduler (context switch,
//! FPU/SSE state) on every CPU, the others started by INIT-SIPI; user threads run in ring 3 and
//! call the kernel with `syscall`. Drivers (console input among them), and so file systems and
//! `/bin/init`, are next.

/// A part of the port that does not exist yet.
macro_rules! missing {
    ($what:literal) => {
        unimplemented!(concat!("x86_64: ", $what, " is not ported yet"))
    };
}

mod acpi;
pub mod boot;
pub mod context;
pub mod cpu;
pub mod exceptions;
pub mod firmware;
pub mod fpu;
mod gdt;
mod idt;
pub mod irqchip;
pub mod layout;
pub mod mmio;
pub mod mmu;
pub mod pci;
mod port;
pub mod psci;
#[cfg(feature = "selftest")]
mod selftest;
mod start;
pub mod timer;
pub mod uart;
mod user;
pub mod usercopy;

pub use exceptions::TrapFrame;

/// `EM_X86_64`.
pub const ELF_MACHINE: u16 = 62;

/// How this architecture learns about the machine at boot: the ACPI tables.
#[derive(Clone, Copy, Debug)]
pub struct Firmware {
    /// Physical address of the ACPI RSDP, from the loader's `BootInfo`.
    pub rsdp: u64,
}
