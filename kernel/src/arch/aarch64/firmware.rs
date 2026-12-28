//! What the generic layer asks of the device tree.

use super::Firmware;
use crate::mm::layout::DIRECT_MAP_BASE;

/// Physical range of the device tree blob, which must not be handed out as free memory.
pub fn blob(fdt: &Firmware) -> Option<(usize, usize)> {
    let pa = fdt.as_ptr() as usize - DIRECT_MAP_BASE;
    Some((pa, fdt.total_size()))
}

/// Physical range of the console UART's registers (QEMU `virt`'s PL011 if the tree names none).
pub fn console_mmio(fdt: &Firmware) -> Option<(usize, usize)> {
    Some(crate::console::uart_from_dtb(fdt).unwrap_or((0x0900_0000, 0x1000)))
}
