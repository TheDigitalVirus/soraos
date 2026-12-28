//! The console UART: QEMU `virt`'s (and most boards') PL011, driven by `console::pl011`.

pub use crate::console::pl011::{FIFO_DEPTH, INT_TX, Pl011 as Uart};

use crate::dtb::{self, IrqSpec};

/// The interrupt of the console UART: that of the `/chosen/stdout-path` node, if it is a PL011.
pub fn interrupt() -> Option<IrqSpec> {
    let fdt = dtb::get();
    fdt.chosen()
        .and_then(|c| c.prop_str("stdout-path"))
        .and_then(|p| p.split(':').next())
        .and_then(|p| {
            if p.starts_with('/') {
                fdt.find_path(p)
            } else {
                fdt.alias(p).and_then(|a| fdt.find_path(a))
            }
        })
        .filter(|n| n.is_compatible("arm,pl011"))?
        .interrupts()
        .next()
}
