//! What the generic layer asks of the firmware tables (not ported yet).

use super::Firmware;

/// The first MiB: BIOS leftovers and the page a secondary CPU will start in (real mode). The
/// ACPI tables are in firmware-reserved memory already.
pub fn blob(_firmware: &Firmware) -> Option<(usize, usize)> {
    Some((0, 1 << 20))
}

/// The console is a port-mapped 16550: nothing to map.
pub fn console_mmio(_firmware: &Firmware) -> Option<(usize, usize)> {
    None
}
