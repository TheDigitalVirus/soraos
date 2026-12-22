//! Local APIC and I/O APIC (not ported yet).

use super::Firmware;

/// An acknowledged interrupt.
pub struct Ack {
    pub intid: u32,
}

pub fn init(_firmware: &Firmware) -> Result<(), &'static str> {
    missing!("interrupt controller")
}

pub fn is_ready() -> bool {
    false
}

pub fn init_cpu() {
    missing!("local APIC")
}

pub fn name() -> &'static str {
    "APIC"
}

pub fn num_irqs() -> u32 {
    missing!("interrupt lines")
}

pub fn ack() -> Option<Ack> {
    missing!("interrupt acknowledge")
}

pub fn eoi(_ack: Ack) {
    missing!("end of interrupt")
}

pub fn enable(_intid: u32) {
    missing!("interrupt enable")
}

pub fn disable(_intid: u32) {
    missing!("interrupt disable")
}

pub fn set_trigger(_intid: u32, _edge: bool) {
    missing!("interrupt trigger mode")
}

pub fn set_target(_intid: u32, _cpu: usize) {
    missing!("interrupt routing")
}

#[cfg(feature = "selftest")]
pub fn set_pending(_intid: u32) {
    missing!("software-raised interrupt")
}

pub fn send_ipi(_intid: u32, _cpu: usize) {
    missing!("IPI")
}
