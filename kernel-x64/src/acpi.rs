//! Learns CPUs and PCI ECAM windows from ACPI and records them in `Platform` (ADR-048).
//!
//! `sora-acpi` does the parsing; this file only lets it read RAM the kernel has mapped.

use sora_acpi::{Error, Memory, find_table, for_each_table, parse_madt, parse_mcfg, parse_rsdp};
use sora_platform::{Cpu, CpuEnable, Ecam, Platform, Range};

/// Reads only inside RAM that `paging` maps (identity, from 1 MiB): a table the firmware put
/// anywhere else is reported, not dereferenced.
struct Mapped<'a>(&'a Platform);

impl Memory for Mapped<'_> {
    fn slice(&self, addr: u64, len: usize) -> Option<&[u8]> {
        let end = addr.checked_add(len as u64)?;
        if addr < (1 << 20) || !self.0.ram.iter().any(|r| r.base <= addr && end <= r.end()) {
            return None;
        }
        // SAFETY: `[addr, end)` lies inside a RAM range the kernel maps readable.
        Some(unsafe { core::slice::from_raw_parts(addr as *const u8, len) })
    }
}

// The fields are only read through `Debug`, in the line main prints on failure.
#[allow(dead_code)]
#[derive(Debug)]
pub enum Failure {
    NoRsdp,
    Acpi(Error),
    NoMadt,
    BootCpuNotListed(u32),
}

pub struct Report {
    pub revision: u8,
    pub tables: usize,
    pub cpus: usize,
    pub boot_apic_id: u32,
    pub lapic: u64,
    pub ioapics: usize,
    pub ioapic0: u64,
    pub overrides: usize,
    pub ecams: usize,
    pub ignored: usize,
}

/// APIC id of the CPU running this code (the xAPIC id from CPUID leaf 1).
fn boot_apic_id() -> u32 {
    core::arch::x86_64::__cpuid(1).ebx >> 24
}

pub fn init(platform: &mut Platform) -> Result<Report, Failure> {
    let rsdp_at = platform.rsdp.ok_or(Failure::NoRsdp)?;
    let bsp = boot_apic_id();
    let (madt, mcfg, revision, tables) = {
        let mem = Mapped(platform);
        let rsdp = parse_rsdp(&mem, rsdp_at).map_err(Failure::Acpi)?;
        let mut tables = 0;
        for_each_table(&mem, &rsdp, |_, _| tables += 1).map_err(Failure::Acpi)?;
        let madt = find_table(&mem, &rsdp, *b"APIC")
            .map_err(Failure::Acpi)?
            .ok_or(Failure::NoMadt)?;
        let madt = parse_madt(madt).map_err(Failure::Acpi)?;
        let mcfg = match find_table(&mem, &rsdp, *b"MCFG").map_err(Failure::Acpi)? {
            Some(t) => Some(parse_mcfg(t).map_err(Failure::Acpi)?),
            None => None,
        };
        (madt, mcfg, rsdp.revision, tables)
    };

    // The boot CPU first, then the rest (enabled now, or able to come online later).
    let usable = || madt.cpus.iter().filter(|c| c.enabled || c.online_capable);
    if !usable().any(|c| c.apic_id == bsp) {
        return Err(Failure::BootCpuNotListed(bsp));
    }
    let mut ignored = madt.dropped as usize;
    for c in usable()
        .filter(|c| c.apic_id == bsp)
        .chain(usable().filter(|c| c.apic_id != bsp))
    {
        let cpu = Cpu {
            id: u64::from(c.apic_id),
            enable: CpuEnable::Startup,
        };
        if platform.cpus.push(cpu).is_err() {
            ignored += 1;
        }
    }
    let mut ecams = 0;
    if let Some(m) = &mcfg {
        // Only segment 0 for now; other PCI segments are counted as ignored.
        for w in m.iter() {
            let e = Ecam {
                range: Range {
                    base: w.base,
                    size: w.size(),
                },
                first_bus: w.first_bus,
                last_bus: w.last_bus,
            };
            if w.segment == 0 && platform.ecam.push(e).is_ok() {
                ecams += 1;
            } else {
                ignored += 1;
            }
        }
    }
    Ok(Report {
        revision,
        tables,
        cpus: platform.cpus.len(),
        boot_apic_id: bsp,
        lapic: madt.lapic_addr,
        ioapics: madt.ioapics.len(),
        ioapic0: madt.ioapics.iter().next().map_or(0, |i| u64::from(i.addr)),
        overrides: madt.overrides.len(),
        ecams,
        ignored,
    })
}
