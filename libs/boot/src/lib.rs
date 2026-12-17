//! Pure parts of the x86_64 boot path: what the UEFI loader learns from the firmware is
//! checked and summarised here, where it can be tested on the host.

#![no_std]

pub mod elf;
pub mod info;

#[cfg(test)]
extern crate std;

#[cfg(test)]
mod tests;

pub const PAGE: u64 = 4096;

/// `EFI_MEMORY_TYPE` values the loader cares about.
pub mod mem {
    pub const RESERVED: u32 = 0;
    pub const LOADER_CODE: u32 = 1;
    pub const LOADER_DATA: u32 = 2;
    pub const BOOT_SERVICES_CODE: u32 = 3;
    pub const BOOT_SERVICES_DATA: u32 = 4;
    pub const RUNTIME_SERVICES_CODE: u32 = 5;
    pub const RUNTIME_SERVICES_DATA: u32 = 6;
    pub const CONVENTIONAL: u32 = 7;
    pub const UNUSABLE: u32 = 8;
    pub const ACPI_RECLAIM: u32 = 9;
    pub const ACPI_NVS: u32 = 10;
    pub const MMIO: u32 = 11;
    pub const MMIO_PORT_SPACE: u32 = 12;
    pub const PAL_CODE: u32 = 13;
    pub const PERSISTENT: u32 = 14;
    pub const UNACCEPTED: u32 = 15;
}

/// One memory map entry (the fields of `EFI_MEMORY_DESCRIPTOR` the loader uses).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MemDesc {
    pub ty: u32,
    pub start: u64,
    pub pages: u64,
}

impl MemDesc {
    pub fn bytes(&self) -> u64 {
        self.pages.saturating_mul(PAGE)
    }

    pub fn end(&self) -> u64 {
        self.start.saturating_add(self.bytes())
    }

    /// RAM the kernel may use once boot services are gone.
    pub fn is_free_after_exit(&self) -> bool {
        matches!(
            self.ty,
            mem::LOADER_CODE
                | mem::LOADER_DATA
                | mem::BOOT_SERVICES_CODE
                | mem::BOOT_SERVICES_DATA
                | mem::CONVENTIONAL
        )
    }

    /// Memory that must stay untouched: firmware runtime, ACPI tables and NVS, reserved,
    /// unusable, persistent... MMIO ranges are not RAM and are not counted either way.
    pub fn must_reserve(&self) -> bool {
        !self.is_free_after_exit() && !matches!(self.ty, mem::MMIO | mem::MMIO_PORT_SPACE)
    }
}

/// Totals over a memory map.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct MemSummary {
    pub descriptors: u64,
    /// Bytes the kernel may use after boot services exit.
    pub usable: u64,
    /// Bytes that must stay untouched.
    pub reserved: u64,
    /// Bytes of MMIO ranges.
    pub mmio: u64,
    /// Highest end address of usable memory (0 when there is none).
    pub ram_top: u64,
}

/// Sums a memory map.
pub fn summarize(map: impl IntoIterator<Item = MemDesc>) -> MemSummary {
    let mut s = MemSummary::default();
    for d in map {
        s.descriptors += 1;
        if d.is_free_after_exit() {
            s.usable = s.usable.saturating_add(d.bytes());
            s.ram_top = s.ram_top.max(d.end());
        } else if d.must_reserve() {
            s.reserved = s.reserved.saturating_add(d.bytes());
        } else {
            s.mmio = s.mmio.saturating_add(d.bytes());
        }
    }
    s
}

/// What the ACPI RSDP says.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rsdp {
    /// 0: ACPI 1.0 (RSDT only); 2 or more: XSDT available.
    pub revision: u8,
    pub rsdt: u32,
    /// Physical address of the XSDT (0 for revision 0).
    pub xsdt: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RsdpError {
    TooShort,
    Signature,
    Checksum,
    ExtendedChecksum,
}

fn sum(b: &[u8]) -> u8 {
    b.iter().fold(0u8, |a, &x| a.wrapping_add(x))
}

/// Validates an RSDP (signature `RSD PTR `, checksum over the first 20 bytes and, from
/// revision 2, over the whole structure).
pub fn parse_rsdp(b: &[u8]) -> Result<Rsdp, RsdpError> {
    if b.len() < 20 {
        return Err(RsdpError::TooShort);
    }
    if &b[..8] != b"RSD PTR " {
        return Err(RsdpError::Signature);
    }
    if sum(&b[..20]) != 0 {
        return Err(RsdpError::Checksum);
    }
    let revision = b[15];
    let rsdt = u32::from_le_bytes([b[16], b[17], b[18], b[19]]);
    if revision < 2 {
        return Ok(Rsdp {
            revision,
            rsdt,
            xsdt: 0,
        });
    }
    if b.len() < 36 {
        return Err(RsdpError::TooShort);
    }
    let len = u32::from_le_bytes([b[20], b[21], b[22], b[23]]) as usize;
    if len < 36 || len > b.len() || sum(&b[..len]) != 0 {
        return Err(RsdpError::ExtendedChecksum);
    }
    let mut x = [0u8; 8];
    x.copy_from_slice(&b[24..32]);
    Ok(Rsdp {
        revision,
        rsdt,
        xsdt: u64::from_le_bytes(x),
    })
}

/// Size in bytes of the RSDP structure whose first 20 bytes are `head`: 20 for revision 0/1,
/// the `length` field for revision 2+ (`None` if `head` is too short or inconsistent).
pub fn rsdp_len(head: &[u8]) -> Option<usize> {
    if head.len() < 24 {
        return None;
    }
    if head[15] < 2 {
        return Some(20);
    }
    let len = u32::from_le_bytes([head[20], head[21], head[22], head[23]]) as usize;
    (36..=4096).contains(&len).then_some(len)
}
