//! Building a [`Platform`] from a flattened device tree (aarch64 boot path).

use sora_fdt::Fdt;

use crate::{Cpu, CpuEnable, Ecam, Platform, Range};

/// Reads `fdt` into a [`Platform`]. Entries past a list's capacity are dropped; malformed
/// nodes are skipped (the parser never panics on a hostile blob).
pub fn from_fdt(fdt: &Fdt<'_>) -> Platform {
    let mut p = Platform::new();

    for (base, size) in fdt.memory_regions() {
        let _ = p.ram.push(Range { base, size });
    }

    // Header reservations, reserved-memory children and firmware framebuffers: the kernel
    // keeps all of them away from its allocators (the framebuffer may sit inside RAM without
    // a reservation of its own).
    let fbs = fdt
        .find_compatible("simple-framebuffer")
        .flat_map(|n| n.reg().take(1));
    for (base, size) in fdt
        .mem_reservations()
        .chain(fdt.reserved_memory())
        .chain(fbs)
    {
        let _ = p.reserved.push(Range { base, size });
    }

    if let Some(cpus) = fdt.find_path("/cpus") {
        for node in cpus
            .children()
            .filter(|n| n.prop_str("device_type") == Some("cpu"))
        {
            let Some((id, _)) = node.reg().next() else {
                continue;
            };
            let enable = match node.prop_str("enable-method") {
                Some("psci") => CpuEnable::Psci,
                _ => CpuEnable::Unknown,
            };
            let _ = p.cpus.push(Cpu { id, enable });
        }
    }

    for node in fdt.find_compatible("pci-host-ecam-generic") {
        let Some((base, size)) = node.reg().next() else {
            continue;
        };
        // `bus-range` is two big-endian u32 cells; the default is the whole bus space.
        let (first_bus, last_bus) = match node.prop("bus-range") {
            Some(v) if v.len() >= 8 => (
                u32::from_be_bytes([v[0], v[1], v[2], v[3]]).min(255) as u8,
                u32::from_be_bytes([v[4], v[5], v[6], v[7]]).min(255) as u8,
            ),
            _ => (0, 255),
        };
        let _ = p.ecam.push(Ecam {
            range: Range { base, size },
            first_bus,
            last_bus,
        });
    }

    if let Some((start, end)) = fdt.initrd() {
        p.initrd = Some(Range {
            base: start,
            size: end - start,
        });
    }
    p.set_cmdline(fdt.bootargs());
    p
}
