//! `Platform`: what the kernel knows about the machine it booted on (ADR-048).
//!
//! The kernel does not read device trees or ACPI tables itself. Each architecture's boot path
//! builds one [`Platform`]: from the FDT on aarch64 ([`from_fdt`]), from the loader's `BootInfo`
//! (UEFI memory map, RSDP, GOP) on x86_64 ([`from_bootinfo`]; CPUs and interrupt controllers
//! will come from ACPI in P2). Everything here is plain data with fixed capacities, so
//! the UEFI loader can build and pass it before any allocator exists, and the whole crate is
//! testable on the host.
//!
//! Scope today: RAM and reserved ranges, CPUs, initrd, command line, PCI ECAM windows. The
//! interrupt controller and MMIO device discovery still go through the FDT and move here in
//! later P1 steps.

#![no_std]

mod bootinfo;
#[cfg(feature = "fdt")]
mod fdt;

pub use bootinfo::{BootInfoError, from_bootinfo};
#[cfg(feature = "fdt")]
pub use fdt::from_fdt;

/// Capacity of the RAM range list.
pub const MAX_RAM: usize = 16;
/// Capacity of the reserved range list.
pub const MAX_RESERVED: usize = 64;
/// Capacity of the CPU list.
pub const MAX_CPUS: usize = 64;
/// Capacity of the PCI ECAM window list.
pub const MAX_ECAM: usize = 4;
/// Capacity of the command line, in bytes.
pub const CMDLINE_CAP: usize = 1024;

/// A fixed-capacity list. Pushing past the capacity fails instead of growing.
#[derive(Clone, Debug)]
pub struct List<T: Copy, const N: usize> {
    items: [Option<T>; N],
    len: usize,
}

impl<T: Copy, const N: usize> List<T, N> {
    pub const fn new() -> Self {
        List {
            items: [None; N],
            len: 0,
        }
    }

    /// Appends `v`; returns it back when the list is full.
    pub fn push(&mut self, v: T) -> Result<(), T> {
        if self.len == N {
            return Err(v);
        }
        self.items[self.len] = Some(v);
        self.len += 1;
        Ok(())
    }

    pub fn len(&self) -> usize {
        self.len
    }

    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    pub fn last_mut(&mut self) -> Option<&mut T> {
        self.items[..self.len].last_mut().and_then(|o| o.as_mut())
    }

    pub fn iter(&self) -> impl Iterator<Item = &T> {
        self.items[..self.len].iter().flatten()
    }
}

impl<T: Copy, const N: usize> Default for List<T, N> {
    fn default() -> Self {
        Self::new()
    }
}

/// A physical address range `[base, base + size)`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Range {
    pub base: u64,
    pub size: u64,
}

impl Range {
    pub fn end(&self) -> u64 {
        self.base.saturating_add(self.size)
    }

    pub fn contains(&self, addr: u64) -> bool {
        addr >= self.base && addr < self.end()
    }
}

/// How a secondary CPU is started.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CpuEnable {
    /// PSCI `CPU_ON` (aarch64).
    Psci,
    /// INIT-SIPI-SIPI through the local APIC (x86_64).
    Startup,
    /// The firmware did not say, or says something we do not support.
    Unknown,
}

/// One CPU. `id` is the architecture's hardware id: MPIDR affinity on aarch64, APIC id on x86_64.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Cpu {
    pub id: u64,
    pub enable: CpuEnable,
}

/// A PCI ECAM configuration window and the bus numbers it covers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Ecam {
    pub range: Range,
    pub first_bus: u8,
    pub last_bus: u8,
}

/// A linear framebuffer the firmware set up.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Framebuffer {
    pub range: Range,
    pub width: u32,
    pub height: u32,
    /// Pixels per scan line.
    pub stride: u32,
    /// UEFI `EFI_GRAPHICS_PIXEL_FORMAT` (x86_64 only; 0 elsewhere).
    pub format: u32,
}

/// The machine, as the boot path describes it to the kernel.
#[derive(Clone, Debug)]
pub struct Platform {
    /// RAM ranges, in firmware order.
    pub ram: List<Range, MAX_RAM>,
    /// Ranges the kernel must not hand out: firmware reservations and reserved-memory nodes.
    pub reserved: List<Range, MAX_RESERVED>,
    pub cpus: List<Cpu, MAX_CPUS>,
    pub ecam: List<Ecam, MAX_ECAM>,
    /// Initial ramdisk, physical `[start, end)`.
    pub initrd: Option<Range>,
    /// Physical address of the ACPI RSDP (x86_64; `None` when the firmware gave none).
    pub rsdp: Option<u64>,
    /// The firmware framebuffer, when there is one (filled by `from_bootinfo`).
    pub framebuffer: Option<Framebuffer>,
    cmdline: [u8; CMDLINE_CAP],
    cmdline_len: usize,
}

impl Platform {
    pub const fn new() -> Self {
        Platform {
            ram: List::new(),
            reserved: List::new(),
            cpus: List::new(),
            ecam: List::new(),
            initrd: None,
            rsdp: None,
            framebuffer: None,
            cmdline: [0; CMDLINE_CAP],
            cmdline_len: 0,
        }
    }

    /// The kernel command line (empty when none was given).
    pub fn cmdline(&self) -> &str {
        // Only whole UTF-8 prefixes are ever stored (see `set_cmdline`).
        core::str::from_utf8(&self.cmdline[..self.cmdline_len]).unwrap_or("")
    }

    /// Stores the command line, cut at the capacity on a character boundary.
    pub fn set_cmdline(&mut self, s: &str) {
        let mut n = s.len().min(CMDLINE_CAP);
        while !s.is_char_boundary(n) {
            n -= 1;
        }
        self.cmdline[..n].copy_from_slice(&s.as_bytes()[..n]);
        self.cmdline_len = n;
    }

    /// Total bytes of RAM ranges.
    pub fn ram_bytes(&self) -> u64 {
        self.ram.iter().fold(0u64, |a, r| a.saturating_add(r.size))
    }

    /// Whether `addr` is inside any RAM range.
    pub fn is_ram(&self, addr: u64) -> bool {
        self.ram.iter().any(|r| r.contains(addr))
    }
}

impl Default for Platform {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
extern crate std;

#[cfg(test)]
mod tests;
