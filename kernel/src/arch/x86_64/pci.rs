//! The PCI host bridges of the ACPI MCFG (in the `Platform`), and message-signalled
//! interrupts to the local APIC.
//!
//! The kernel does not run AML, so it knows neither the windows a bridge forwards nor how the
//! INTx pins are routed:
//!
//! - the firmware's BAR assignment is kept, never redone; a BAR is accepted when it lies
//!   outside RAM (below or above 4 GiB);
//! - devices interrupt through MSI-X or MSI. A function with neither gets no interrupt.

use alloc::vec::Vec;

use super::irqchip;
use crate::drivers::pci::config::Ecam;
use crate::drivers::pci::host::{Host, IntxMap, MsiFrame, Resources, Window, Windows};
use crate::{percpu, platform, warn};

const GIB4: u64 = 1 << 32;
/// The end of the physical address space the architecture allows.
const PHYS_END: u64 = 1 << 52;

/// Addresses map one to one.
fn window(start: u64, end: u64) -> Option<Window> {
    (start < end).then(|| Window {
        cpu: start,
        pci: start,
        size: end - start,
    })
}

pub fn host_bridges() -> Vec<Host> {
    let platform = platform::get();
    let low = platform
        .ram
        .iter()
        .filter(|r| r.base < GIB4)
        .map(|r| r.end().min(GIB4))
        .max()
        .unwrap_or(0);
    let high = platform.ram.iter().map(|r| r.end()).max().unwrap_or(0);
    let windows = Windows {
        io: window(0, 0x1_0000),
        mem32: window(low, GIB4),
        mem64: window(high.max(GIB4), PHYS_END),
    };
    let bridges = platform.ecam.len() as u32;
    if bridges == 0 {
        warn!("pci: no ECAM window (no ACPI MCFG)");
        return Vec::new();
    }
    // The MSI vectors are shared out: an allocator belongs to one bridge.
    let share = irqchip::MSI_COUNT / bridges;
    let doorbell = irqchip::msi_address(percpu::get(0).hw_id() as u32);
    platform
        .ecam
        .iter()
        .zip(0u32..)
        .map(|(e, i)| Host {
            name: "the MCFG window",
            ecam: Ecam::new(e.range.base, e.range.size, e.first_bus, e.last_bus),
            windows,
            resources: Resources::Firmware,
            intx: IntxMap::default(),
            msi: Some(MsiFrame {
                doorbell,
                base: irqchip::MSI_INTID + i * share,
                count: share,
                data: irqchip::msi_vector(irqchip::MSI_INTID + i * share),
            }),
            msi_kind: "local APIC",
        })
        .collect()
}
