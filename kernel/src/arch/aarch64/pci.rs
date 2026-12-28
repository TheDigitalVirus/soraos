//! The PCI host bridges of the device tree (`pci-host-ecam-generic`).

use alloc::vec::Vec;

use crate::drivers::pci::host::Host;
use crate::{dtb, warn};

pub fn host_bridges() -> Vec<Host> {
    let fdt = dtb::get();
    fdt.find_compatible("pci-host-ecam-generic")
        .filter_map(|node| {
            let host = Host::from_node(fdt, &node);
            if host.is_none() {
                warn!("pci: {}: unusable host bridge node", node.name());
            }
            host
        })
        .collect()
}
