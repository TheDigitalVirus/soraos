//! The architecture contract (ADR-048, P1.4).
//!
//! The rest of the kernel reaches architecture code only through the items listed here; the
//! implementation module is private, so anything not listed is out of reach. A new architecture
//! provides modules with the same names and items.
//!
//! Every name here means the same thing on every architecture. No behaviour lives in this file.

mod mapping;

#[cfg(target_arch = "aarch64")]
mod aarch64;
#[cfg(target_arch = "aarch64")]
use aarch64 as imp;

#[cfg(target_arch = "x86_64")]
mod x86_64;
#[cfg(target_arch = "x86_64")]
use x86_64 as imp;

/// The registers saved on entry from user space or on a kernel fault. Generic code uses its
/// methods (`new_user`, `pc`, `set_pc`, `syscall_args`, ...), never the registers.
pub use imp::TrapFrame;

/// What the boot code hands the drivers to find the machine (the device tree on aarch64, the
/// ACPI tables on x86_64).
pub use imp::Firmware;

/// Secondary CPU bring-up data.
pub mod boot {
    pub use super::imp::boot::{SecondaryBoot, secondary_entry_address};
}

/// Thread context switch.
pub mod context {
    pub use super::imp::context::{Context, switch};
}

/// The current CPU.
pub mod cpu {
    // Contract.
    // The architecture's own words in each CPU's `percpu::PerCpu`.
    pub use super::imp::cpu::PerCpuArch;
    pub use super::imp::cpu::{dcache_clean_pou, icache_invalidate_all};
    pub use super::imp::cpu::io_barrier;
    pub use super::imp::cpu::hardware_random;
    // The saved interrupt state is opaque: only `irq_save` makes one.
    pub use super::imp::cpu::{irq_restore, irq_state_masked};
    // Hardware CPU ids and the per-CPU block pointer.
    pub use super::imp::cpu::{halt, irq_disable, irq_enable, irq_save, irqs_enabled, wfi};
    pub use super::imp::cpu::{hw_id, normalize_hw_id, percpu_ptr};
    // Data-independent timing of user and kernel code (`false` where the CPU lacks it).
    pub use super::imp::cpu::DIT_NAME as TIMING_CONTROL_NAME;
    pub use super::imp::cpu::enable_dit as enable_data_independent_timing;
    pub use super::imp::cpu::enable_dit_secondary as init_secondary_timing;
    // Memory seen by a CPU or device that does not snoop the caches, and the barrier that
    // completes this CPU's TLB and cache maintenance before a thread migrates.
    pub use super::imp::cpu::dcache_clean_poc as clean_dcache_to_memory;
    pub use super::imp::cpu::dsb_ish as maintenance_barrier;
    // CPU model, for the boot log and the calibration of self-test bounds.
    pub use super::imp::cpu::{MODEL_ID_NAME, midr as model_id};
    #[cfg(feature = "selftest")]
    pub use super::imp::cpu::is_tcg_gate_model;
}

/// The `e_machine` of the executables user space runs.
pub use imp::ELF_MACHINE;

/// Exceptions, faults and the return to user space.
pub mod exceptions {
    // Contract.
    pub use super::imp::exceptions::{FaultInfo, TRAP_FRAME_SIZE, return_to_user};
}

/// What the generic layer asks of the machine description the boot code found.
pub mod firmware {
    // Contract.
    pub use super::imp::firmware::{blob, console_mmio};
}

/// Floating-point and vector state of a thread.
pub mod fpu {
    pub use super::imp::fpu::{FpState, restore, save};
}

/// Input devices built into the machine, not found on a bus: the PS/2 keyboard and mouse on
/// x86_64, none on aarch64.
pub mod input {
    // Contract.
    pub use super::imp::input::init;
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
    // Boot: finds and starts the controller.
    pub use super::imp::irqchip::init;
}

/// Single-instruction loads and stores of device registers.
pub mod mmio {
    // Contract.
    pub use super::imp::mmio::{read8, read16, read32, read64, write8, write16, write32, write64};
}

/// Where the kernel half's windows start, and where the user half ends.
pub mod layout {
    // Contract.
    pub use super::imp::layout::{DIRECT_MAP_BASE, DIRECT_MAP_SIZE, IOREMAP_BASE, KERNEL_VBASE};
    pub use super::imp::layout::{KSTACK_BASE, USER_END, VMAP_BASE};
}

/// Page tables and TLB.
pub mod mmu {
    // Contract.
    pub use super::imp::mmu::{MapError, MapFlags, PAGE_SIZE, PageTable};
    pub use super::imp::mmu::{asid_bits, flush_tlb_asid};
    // Address spaces: an opaque root value (`PageTable::hw_root`) for the user half and for the
    // kernel half (TTBR0 and TTBR1 on aarch64; x86_64 has one register, CR3, for both).
    pub use super::imp::mmu::{set_kernel_root, set_user_root, user_root};
    // The user root that maps nothing (kernel threads run on it).
    pub use super::imp::mmu::empty_user_root;
}

/// PCI host bridges: the device tree on aarch64, the ACPI MCFG on x86_64.
pub mod pci {
    // Contract.
    pub use super::imp::pci::host_bridges;
}

/// Power control and secondary CPU start (PSCI on aarch64; ACPI and INIT-SIPI on x86_64).
pub mod power {
    // Contract. `cpu_on` starts the CPU with hardware id `hw_id` at a physical entry address,
    // translation off, with one argument; an implementation that needs a trampoline hides it.
    pub use super::imp::psci::{cpu_on, system_off, system_reset};
    pub use super::imp::psci::conduit_name as method_name;
    /// The enable method a `Platform` CPU must have for `cpu_on` to start it.
    pub use super::imp::psci::ENABLE_METHOD;
    // Boot: finds how to reach the firmware.
    pub use super::imp::psci::init;
}

/// The real-time clock: the PL031 on aarch64, the CMOS clock on x86_64.
pub mod rtc {
    // Contract. `probe` returns the clock and the Unix time it shows; `resample` reads it
    // again where that is cheap.
    pub use super::imp::rtc::{Clock, probe};
}

/// The one-shot per-CPU timer and the monotonic counter.
pub mod timer {
    // Contract.
    pub use super::imp::timer::{counter, disarm, frequency, set_deadline};
    #[cfg(feature = "selftest")]
    pub use super::imp::timer::counter_unordered;
    // The timer's interrupt, and the per-CPU setup (user space gets no counter access).
    pub use super::imp::timer::deny_el0_access as init_cpu;
    pub use super::imp::timer::interrupt;
}

/// The console UART (PL011 on aarch64, the 16550 at COM1 on x86_64). `token` and `from_token`
/// carry it where only a number fits: the panic path.
pub mod uart {
    // Contract. `interrupt` is the UART's, once the interrupt controller is up.
    pub use super::imp::uart::{FIFO_DEPTH, INT_TX, Uart, interrupt};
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
