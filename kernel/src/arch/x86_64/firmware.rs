//! What the generic layer asks of the firmware tables (not ported yet).

use super::Firmware;

/// The ACPI tables are in firmware-reserved memory already.
pub fn blob(_firmware: &Firmware) -> Option<(usize, usize)> {
    None
}

/// x86_64's console is a port-mapped 16550, which `console` does not drive yet.
pub fn console_mmio(_firmware: &Firmware) -> (usize, usize) {
    missing!("console")
}
