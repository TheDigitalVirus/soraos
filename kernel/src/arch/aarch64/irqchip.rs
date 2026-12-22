//! The contract's interrupt controller (`arch::irqchip`), implemented over the GIC.
//!
//! Interrupt ids are the GIC's: the first `Ipi` values are software-generated interrupts.

use super::gic::{self, Ack, Gic};
use crate::dtb::Fdt;

/// Finds the controller in the device tree and initialises it and the boot CPU's interface.
pub fn init(fdt: &Fdt) -> Result<(), &'static str> {
    gic::init(fdt).map(|_| ())
}

/// Whether `init` has run (the panic path and early interrupts must not assume it).
pub fn is_ready() -> bool {
    gic::try_get().is_some()
}

/// Per-CPU setup for a secondary CPU.
pub fn init_cpu() {
    gic::get().init_cpu();
}

/// The controller's name, for the boot log.
pub fn name() -> &'static str {
    match gic::get() {
        Gic::V2(_) => "GICv2",
        Gic::V3(_) => "GICv3",
    }
}

/// Number of interrupt ids implemented.
pub fn num_irqs() -> u32 {
    gic::get().num_irqs()
}

/// Acknowledges the highest-priority pending interrupt; `None` when there is none.
#[inline]
pub fn ack() -> Option<Ack> {
    gic::get().ack()
}

/// Ends the interrupt `ack` returned.
#[inline]
pub fn eoi(ack: Ack) {
    gic::get().eoi(ack);
}

/// Enables `intid` (a per-CPU one: on the calling CPU only).
pub fn enable(intid: u32) {
    gic::get().enable(intid);
}

pub fn disable(intid: u32) {
    gic::get().disable(intid);
}

/// Edge (true) or level (false) triggered.
pub fn set_trigger(intid: u32, edge: bool) {
    gic::get().set_trigger(intid, edge);
}

/// Routes a device interrupt to CPU `cpu` (kernel CPU index).
pub fn set_target(intid: u32, cpu: usize) {
    gic::get().set_target(intid, cpu);
}

/// Raises a device interrupt by software (tests).
pub fn set_pending(intid: u32) {
    gic::get().set_pending(intid);
}

/// Sends the inter-processor interrupt `intid` to CPU `cpu` (kernel CPU index).
pub fn send_ipi(intid: u32, cpu: usize) {
    gic::get().send_sgi(intid, cpu);
}
