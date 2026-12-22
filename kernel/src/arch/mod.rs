//! The architecture contract (ADR-048, P1.4).
//!
//! The rest of the kernel reaches architecture code only through the items listed here; the
//! implementation module is private, so anything not listed is out of reach. A new architecture
//! provides modules with the same names and items.
//!
//! Each module has two lists. The first is the **contract**: names that mean the same thing on
//! every architecture. The second, marked *aarch64 only*, is what generic code still uses but
//! that names an ARM concept; each of these needs a neutral replacement (or its caller has to move
//! under `arch`) before x86_64 can build this kernel. No behaviour lives in this file.

mod aarch64;
use aarch64 as imp;

/// The registers saved on entry from user space or on a kernel fault. Generic code uses its
/// methods (`new_user`, `pc`, `set_pc`, `syscall_args`, ...), never the registers.
pub use imp::TrapFrame;

/// Secondary CPU bring-up data.
pub mod boot {
    pub use super::imp::boot::SecondaryBoot;
}

/// Thread context switch.
pub mod context {
    pub use super::imp::context::{Context, switch};
}

/// The current CPU.
pub mod cpu {
    // Contract.
    pub use super::imp::cpu::{dcache_clean_pou, icache_invalidate_all};
    pub use super::imp::cpu::io_barrier;
    // The saved interrupt state is opaque: only `irq_save` makes one.
    pub use super::imp::cpu::{irq_restore, irq_state_masked};
    // Hardware CPU ids and the per-CPU block pointer.
    pub use super::imp::cpu::{halt, irq_disable, irq_enable, irq_save, irqs_enabled, wfi};
    pub use super::imp::cpu::{hw_id, normalize_hw_id, percpu_ptr};
    // aarch64 only: data-independent timing, cache cleaning to the point of coherency,
    // barriers, MIDR.
    pub use super::imp::cpu::{dcache_clean_poc, dit_on, dsb_ish, enable_dit, midr};
}

/// Exceptions, faults and the return to user space.
pub mod exceptions {
    // Contract.
    pub use super::imp::exceptions::{FaultInfo, TRAP_FRAME_SIZE, return_to_user};
}

/// Floating-point and vector state of a thread.
pub mod fpu {
    pub use super::imp::fpu::{FpState, restore, save};
}

/// The interrupt controller (GIC on aarch64; local APIC and I/O APIC on x86_64). Ids are small
/// integers below `irq::MAX_IRQS`; the generic layer keeps the handler table.
pub mod irqchip {
    // Contract.
    pub use super::imp::irqchip::{ack, eoi, init_cpu, is_ready, name, num_irqs};
    pub use super::imp::irqchip::{disable, enable, send_ipi, set_target, set_trigger};
    // Software-raised device interrupt, for the self-tests.
    #[cfg(feature = "selftest")]
    pub use super::imp::irqchip::set_pending;
    // aarch64 only: the controller is found in the device tree.
    pub use super::imp::irqchip::init;
}

/// Single-instruction loads and stores of device registers.
pub mod mmio {
    // Contract.
    pub use super::imp::mmio::{read8, read16, read32, read64, write8, write16, write32, write64};
}

/// Page tables and TLB.
pub mod mmu {
    // Contract.
    pub use super::imp::mmu::{MapError, MapFlags, PAGE_SIZE, PageTable};
    pub use super::imp::mmu::{asid_bits, flush_tlb_asid};
    // Address spaces: an opaque root value (`PageTable::hw_root`) for the user half and for the
    // kernel half (TTBR0 and TTBR1 on aarch64; x86_64 has one register, CR3, for both).
    pub use super::imp::mmu::{set_kernel_root, set_user_root, user_root};
}

/// Power control and secondary CPU start (PSCI on aarch64; ACPI and INIT-SIPI on x86_64).
pub mod power {
    // Contract. `cpu_on` starts the CPU with hardware id `hw_id` at a physical entry address,
    // translation off, with one argument; an implementation that needs a trampoline hides it.
    pub use super::imp::psci::{cpu_on, system_off, system_reset};
    pub use super::imp::psci::conduit_name as method_name;
    // aarch64 only: the method is read from the device tree.
    pub use super::imp::psci::init;
}

/// The one-shot per-CPU timer and the monotonic counter.
pub mod timer {
    // Contract.
    pub use super::imp::timer::{counter, disarm, frequency, set_deadline};
    #[cfg(feature = "selftest")]
    pub use super::imp::timer::counter_unordered;
    // aarch64 only: user access to the counter registers.
    pub use super::imp::timer::deny_el0_access;
}

/// Access to user memory with a fault fixup (LDTR/STTR and PAN on aarch64; SMAP on x86_64).
pub mod usercopy {
    // Contract.
    pub use super::imp::usercopy::{copy_from_user, copy_to_user, load_user_u32};
    pub use super::imp::usercopy::{fixup_target, user_access_guarded};
    // For the self-test of the guard.
    #[cfg(feature = "selftest")]
    pub use super::imp::usercopy::probe_privileged_store;
}
