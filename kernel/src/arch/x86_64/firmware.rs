//! What the generic layer asks of the firmware tables (not ported yet).

use super::Firmware;

/// The ACPI tables are in firmware-reserved memory already.
pub fn blob(_firmware: &Firmware) -> Option<(usize, usize)> {
    None
}

/// The console is a port-mapped 16550: nothing to map.
pub fn console_mmio(_firmware: &Firmware) -> Option<(usize, usize)> {
    None
}
