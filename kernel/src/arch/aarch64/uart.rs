//! The console UART: QEMU `virt`'s (and most boards') PL011, driven by `console::pl011`.

pub use crate::console::pl011::{FIFO_DEPTH, INT_TX, Pl011 as Uart};
