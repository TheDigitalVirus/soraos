//! Power control and secondary CPU start: ACPI and INIT-SIPI (not ported yet). The module name
//! follows aarch64; the contract calls it `arch::power`.

use super::Firmware;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PowerError {
    NotSupported,
}

pub fn init(_firmware: &Firmware) -> bool {
    false
}

pub fn conduit_name() -> &'static str {
    "none"
}

pub fn cpu_on(_id: u64, _entry: u64, _context: u64) -> Result<(), PowerError> {
    Err(PowerError::NotSupported)
}

pub fn system_off() -> ! {
    super::cpu::halt()
}

pub fn system_reset() -> ! {
    super::cpu::halt()
}
