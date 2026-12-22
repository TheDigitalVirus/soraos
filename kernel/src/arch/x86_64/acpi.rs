//! Lets `sora-acpi` read the firmware's tables through the direct map. They usually sit in RAM
//! the map already covers; a page it does not cover is mapped read-only on first use.

use sora_acpi::{Error, Madt, Memory, find_table, parse_madt, parse_rsdp};

use super::layout::{DIRECT_MAP_BASE, DIRECT_MAP_SIZE};
use crate::mm::addr::{PhysAddr, VirtAddr};
use crate::mm::{MapFlags, PAGE_SIZE, kernel_space};

/// No table the kernel reads is anywhere near this long.
const MAX_LEN: usize = 1 << 20;

struct Tables;

impl Memory for Tables {
    fn slice(&self, addr: u64, len: usize) -> Option<&[u8]> {
        let start = usize::try_from(addr).ok()?;
        let end = start.checked_add(len)?;
        if start == 0 || len > MAX_LEN || end > DIRECT_MAP_SIZE {
            return None;
        }
        let mut page = start & !(PAGE_SIZE - 1);
        while page < end {
            let va = VirtAddr::new(DIRECT_MAP_BASE + page);
            let mut kernel = kernel_space();
            if kernel.translate(va).is_none() {
                kernel
                    .map(va, PhysAddr::new(page), PAGE_SIZE, MapFlags::READ)
                    .ok()?;
            }
            page += PAGE_SIZE;
        }
        // SAFETY: every page of the range is mapped, for good, and the firmware does not
        // change its tables once the kernel runs.
        Some(unsafe { core::slice::from_raw_parts((DIRECT_MAP_BASE + start) as *const u8, len) })
    }
}

/// The MADT (interrupt controllers) under the RSDP at physical `rsdp`.
pub fn madt(rsdp: u64) -> Result<Madt, Error> {
    let rsdp = parse_rsdp(&Tables, rsdp)?;
    let table = find_table(&Tables, &rsdp, *b"APIC")?.ok_or(Error::Truncated)?;
    parse_madt(table)
}
