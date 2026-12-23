//! ACPI tables the kernel needs to learn the machine: RSDP, XSDT/RSDT, MADT (CPUs, local APIC,
//! I/O APICs, interrupt overrides), MCFG (PCI ECAM windows) and, to power off and reset, the
//! FADT with the DSDT's `\_S5` package.
//!
//! Everything is read through [`Memory`], so the parser never touches a raw pointer: the kernel
//! implements it over RAM it has mapped (and refuses addresses outside it), the tests over a
//! byte buffer. Every table is length- and checksum-checked before it is believed.

#![no_std]

/// Where the parser reads physical memory from. `None` means the range is not readable (not
/// mapped, or out of range): the parser reports it instead of guessing.
pub trait Memory {
    fn slice(&self, addr: u64, len: usize) -> Option<&[u8]>;
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    /// Bad signature, checksum or length in the RSDP.
    BadRsdp,
    /// A table's checksum does not add up to zero.
    BadChecksum([u8; 4]),
    /// A table or entry is shorter than its own header says it needs to be.
    Truncated,
    /// A table sits outside the memory the caller can read.
    Unreachable(u64),
    /// A MADT/MCFG entry with a length that cannot be right.
    BadEntry,
}

/// Fixed-capacity list. `push` fails (returns `false`) when full; callers count what was lost.
#[derive(Clone, Copy, Debug)]
pub struct Fixed<T: Copy, const N: usize> {
    items: [T; N],
    len: usize,
}

impl<T: Copy, const N: usize> Fixed<T, N> {
    pub const fn new(fill: T) -> Self {
        Fixed {
            items: [fill; N],
            len: 0,
        }
    }
    pub fn push(&mut self, v: T) -> bool {
        if self.len == N {
            return false;
        }
        self.items[self.len] = v;
        self.len += 1;
        true
    }
    pub fn len(&self) -> usize {
        self.len
    }
    pub fn is_empty(&self) -> bool {
        self.len == 0
    }
    pub fn as_slice(&self) -> &[T] {
        &self.items[..self.len]
    }
    pub fn iter(&self) -> core::slice::Iter<'_, T> {
        self.as_slice().iter()
    }
}

fn le16(b: &[u8], o: usize) -> Option<u16> {
    Some(u16::from_le_bytes(b.get(o..o + 2)?.try_into().ok()?))
}
fn le32(b: &[u8], o: usize) -> Option<u32> {
    Some(u32::from_le_bytes(b.get(o..o + 4)?.try_into().ok()?))
}
fn le64(b: &[u8], o: usize) -> Option<u64> {
    Some(u64::from_le_bytes(b.get(o..o + 8)?.try_into().ok()?))
}

fn checksum_ok(b: &[u8]) -> bool {
    b.iter().fold(0u8, |a, &x| a.wrapping_add(x)) == 0
}

/// The largest table we agree to read (a sanity bound against a corrupt length).
const MAX_TABLE: usize = 16 << 20;
const SDT_HEADER: usize = 36;
/// The most tables we walk in the XSDT/RSDT.
const MAX_ENTRIES: usize = 512;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rsdp {
    pub revision: u8,
    pub rsdt: u32,
    /// Zero before revision 2.
    pub xsdt: u64,
}

/// Validates and decodes the RSDP at `addr`.
pub fn parse_rsdp<M: Memory>(mem: &M, addr: u64) -> Result<Rsdp, Error> {
    let v1 = mem.slice(addr, 20).ok_or(Error::Unreachable(addr))?;
    if &v1[..8] != b"RSD PTR " || !checksum_ok(v1) {
        return Err(Error::BadRsdp);
    }
    let revision = v1[15];
    let rsdt = le32(v1, 16).ok_or(Error::BadRsdp)?;
    if revision < 2 {
        return Ok(Rsdp {
            revision,
            rsdt,
            xsdt: 0,
        });
    }
    let v2 = mem.slice(addr, 36).ok_or(Error::Unreachable(addr))?;
    let len = le32(v2, 20).ok_or(Error::BadRsdp)? as usize;
    if !(36..=256).contains(&len) {
        return Err(Error::BadRsdp);
    }
    let full = mem.slice(addr, len).ok_or(Error::Unreachable(addr))?;
    if !checksum_ok(full) {
        return Err(Error::BadRsdp);
    }
    Ok(Rsdp {
        revision,
        rsdt,
        xsdt: le64(v2, 24).ok_or(Error::BadRsdp)?,
    })
}

/// Reads the whole table at `addr` after checking its length and checksum.
fn read_table<M: Memory>(mem: &M, addr: u64) -> Result<&[u8], Error> {
    let head = mem
        .slice(addr, SDT_HEADER)
        .ok_or(Error::Unreachable(addr))?;
    let len = le32(head, 4).ok_or(Error::Truncated)? as usize;
    if !(SDT_HEADER..=MAX_TABLE).contains(&len) {
        return Err(Error::Truncated);
    }
    let full = mem.slice(addr, len).ok_or(Error::Unreachable(addr))?;
    if !checksum_ok(full) {
        let mut sig = [0; 4];
        sig.copy_from_slice(&full[..4]);
        return Err(Error::BadChecksum(sig));
    }
    Ok(full)
}

/// Calls `f(address, signature)` for each table the XSDT (revision 2+) or RSDT lists.
/// Entries that cannot be read are skipped; the root table itself must be good.
pub fn for_each_table<M: Memory>(
    mem: &M,
    rsdp: &Rsdp,
    mut f: impl FnMut(u64, [u8; 4]),
) -> Result<(), Error> {
    let (root, wide) = if rsdp.revision >= 2 && rsdp.xsdt != 0 {
        (rsdp.xsdt, true)
    } else {
        (u64::from(rsdp.rsdt), false)
    };
    let table = read_table(mem, root)?;
    let size = if wide { 8 } else { 4 };
    let n = ((table.len() - SDT_HEADER) / size).min(MAX_ENTRIES);
    for i in 0..n {
        let o = SDT_HEADER + i * size;
        let addr = if wide {
            le64(table, o)
        } else {
            le32(table, o).map(u64::from)
        };
        let Some(addr) = addr else { break };
        if let Some(h) = mem.slice(addr, 4) {
            f(addr, [h[0], h[1], h[2], h[3]]);
        }
    }
    Ok(())
}

/// The first table with signature `sig`, checked. `Ok(None)` when the firmware has none.
pub fn find_table<'m, M: Memory>(
    mem: &'m M,
    rsdp: &Rsdp,
    sig: [u8; 4],
) -> Result<Option<&'m [u8]>, Error> {
    let mut found = None;
    for_each_table(mem, rsdp, |a, s| {
        if found.is_none() && s == sig {
            found = Some(a);
        }
    })?;
    match found {
        Some(a) => read_table(mem, a).map(Some),
        None => Ok(None),
    }
}

/// One processor from the MADT.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LocalApic {
    pub apic_id: u32,
    pub uid: u32,
    /// Usable now (`Enabled` flag).
    pub enabled: bool,
    /// Can be brought up later (`Online Capable` flag).
    pub online_capable: bool,
    /// Described by an x2APIC entry (ids above 254).
    pub x2apic: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct IoApic {
    pub id: u8,
    pub addr: u32,
    pub gsi_base: u32,
}

/// An interrupt source override (ISA IRQ → global system interrupt, with polarity/trigger).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct IrqOverride {
    pub bus: u8,
    pub source: u8,
    pub gsi: u32,
    pub flags: u16,
}

pub const MAX_CPUS: usize = 256;
pub const MAX_IOAPICS: usize = 8;
pub const MAX_OVERRIDES: usize = 32;

#[derive(Clone, Copy, Debug)]
pub struct Madt {
    /// Physical address of the local APIC registers (with any 64-bit override applied).
    pub lapic_addr: u64,
    /// Bit 0: the machine also has dual 8259s.
    pub flags: u32,
    pub cpus: Fixed<LocalApic, MAX_CPUS>,
    pub ioapics: Fixed<IoApic, MAX_IOAPICS>,
    pub overrides: Fixed<IrqOverride, MAX_OVERRIDES>,
    /// Entries that did not fit the lists above.
    pub dropped: u32,
}

/// Decodes a MADT (the whole table, header included, checksum already verified).
pub fn parse_madt(t: &[u8]) -> Result<Madt, Error> {
    if t.get(..4) != Some(b"APIC") || t.len() < 44 {
        return Err(Error::Truncated);
    }
    let mut m = Madt {
        lapic_addr: u64::from(le32(t, 36).ok_or(Error::Truncated)?),
        flags: le32(t, 40).ok_or(Error::Truncated)?,
        cpus: Fixed::new(LocalApic {
            apic_id: 0,
            uid: 0,
            enabled: false,
            online_capable: false,
            x2apic: false,
        }),
        ioapics: Fixed::new(IoApic {
            id: 0,
            addr: 0,
            gsi_base: 0,
        }),
        overrides: Fixed::new(IrqOverride {
            bus: 0,
            source: 0,
            gsi: 0,
            flags: 0,
        }),
        dropped: 0,
    };
    let mut o = 44;
    while o + 2 <= t.len() {
        let kind = t[o];
        let len = usize::from(t[o + 1]);
        if len < 2 || o + len > t.len() {
            return Err(Error::BadEntry);
        }
        let e = &t[o..o + len];
        let ok = match (kind, len) {
            (0, 8) => {
                let flags = le32(e, 4).ok_or(Error::BadEntry)?;
                m.cpus.push(LocalApic {
                    apic_id: u32::from(e[3]),
                    uid: u32::from(e[2]),
                    enabled: flags & 1 != 0,
                    online_capable: flags & 2 != 0,
                    x2apic: false,
                })
            }
            (9, 16) => {
                let flags = le32(e, 8).ok_or(Error::BadEntry)?;
                m.cpus.push(LocalApic {
                    apic_id: le32(e, 4).ok_or(Error::BadEntry)?,
                    uid: le32(e, 12).ok_or(Error::BadEntry)?,
                    enabled: flags & 1 != 0,
                    online_capable: flags & 2 != 0,
                    x2apic: true,
                })
            }
            (1, 12) => m.ioapics.push(IoApic {
                id: e[2],
                addr: le32(e, 4).ok_or(Error::BadEntry)?,
                gsi_base: le32(e, 8).ok_or(Error::BadEntry)?,
            }),
            (2, 10) => m.overrides.push(IrqOverride {
                bus: e[2],
                source: e[3],
                gsi: le32(e, 4).ok_or(Error::BadEntry)?,
                flags: le16(e, 8).ok_or(Error::BadEntry)?,
            }),
            (5, 12) => {
                m.lapic_addr = le64(e, 4).ok_or(Error::BadEntry)?;
                true
            }
            // Known kinds with the wrong length are corrupt; unknown kinds are skipped.
            (0 | 1 | 2 | 5 | 9, _) => return Err(Error::BadEntry),
            _ => true,
        };
        if !ok {
            m.dropped += 1;
        }
        o += len;
    }
    Ok(m)
}

/// One PCI ECAM window from the MCFG.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct EcamWindow {
    pub base: u64,
    pub segment: u16,
    pub first_bus: u8,
    pub last_bus: u8,
}

impl EcamWindow {
    /// Bytes of configuration space the window covers (1 MiB per bus).
    pub fn size(&self) -> u64 {
        (u64::from(self.last_bus) - u64::from(self.first_bus) + 1) << 20
    }
}

pub const MAX_ECAM: usize = 8;

/// Decodes an MCFG (whole table, checksum already verified).
pub fn parse_mcfg(t: &[u8]) -> Result<Fixed<EcamWindow, MAX_ECAM>, Error> {
    if t.get(..4) != Some(b"MCFG") || t.len() < 44 {
        return Err(Error::Truncated);
    }
    let mut out = Fixed::new(EcamWindow {
        base: 0,
        segment: 0,
        first_bus: 0,
        last_bus: 0,
    });
    let mut o = 44;
    while o + 16 <= t.len() {
        let w = EcamWindow {
            base: le64(t, o).ok_or(Error::BadEntry)?,
            segment: le16(t, o + 8).ok_or(Error::BadEntry)?,
            first_bus: t[o + 10],
            last_bus: t[o + 11],
        };
        if w.last_bus < w.first_bus {
            return Err(Error::BadEntry);
        }
        out.push(w);
        o += 16;
    }
    Ok(out)
}

/// How to power off and reset, from the FADT and the DSDT.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Power {
    /// The `PM1a_CNT` and `PM1b_CNT` I/O ports (0: none).
    pub pm1a_cnt: u16,
    pub pm1b_cnt: u16,
    /// `SLP_TYPa` and `SLP_TYPb` of the S5 (soft off) state; `None` without a `\_S5` package.
    pub s5: Option<(u8, u8)>,
    /// The SMI command port and the value written there to switch ACPI mode on (0: none).
    pub smi_cmd: u16,
    pub acpi_enable: u8,
    /// The reset register (port, value), when the FADT has one in I/O space.
    pub reset: Option<(u16, u8)>,
}

/// FADT flag: the reset register is supported.
const RESET_REG_SUP: u32 = 1 << 10;
/// Generic address structure: system I/O space.
const SPACE_IO: u8 = 1;

/// Reads the FADT and, from the DSDT it points at, the S5 sleep types.
pub fn power<M: Memory>(mem: &M, rsdp: &Rsdp) -> Result<Power, Error> {
    let fadt = find_table(mem, rsdp, *b"FACP")?.ok_or(Error::Truncated)?;
    // ACPI 1.0's table ends at byte 116.
    if fadt.len() < 116 {
        return Err(Error::Truncated);
    }
    let port = |o: usize| le32(fadt, o).and_then(|v| u16::try_from(v).ok());
    let mut power = Power {
        pm1a_cnt: port(64).unwrap_or(0),
        pm1b_cnt: port(68).unwrap_or(0),
        s5: None,
        smi_cmd: port(48).unwrap_or(0),
        acpi_enable: fadt[52],
        reset: None,
    };
    let flags = le32(fadt, 112).ok_or(Error::Truncated)?;
    if flags & RESET_REG_SUP != 0
        && fadt.get(116) == Some(&SPACE_IO)
        && let Some(port) = le64(fadt, 120).and_then(|v| u16::try_from(v).ok())
        && let Some(&value) = fadt.get(128)
        && port != 0
    {
        power.reset = Some((port, value));
    }
    // `X_DSDT` (64-bit) wins over `DSDT` when the table is long enough and it is set.
    let dsdt = match le64(fadt, 140) {
        Some(x) if x != 0 => x,
        _ => u64::from(le32(fadt, 40).ok_or(Error::Truncated)?),
    };
    let dsdt = read_table(mem, dsdt)?;
    power.s5 = s5_sleep_types(&dsdt[SDT_HEADER..]);
    Ok(power)
}

/// Finds `Name (\_S5, Package () { SLP_TYPa, SLP_TYPb, ... })` in AML without interpreting it:
/// the object is a constant by specification, and this is the only one the kernel needs.
fn s5_sleep_types(aml: &[u8]) -> Option<(u8, u8)> {
    const NAME_OP: u8 = 0x08;
    const PACKAGE_OP: u8 = 0x12;
    (0..aml.len().saturating_sub(4)).find_map(|i| {
        if &aml[i..i + 4] != b"_S5_" {
            return None;
        }
        let before = &aml[..i];
        if !(before.ends_with(&[NAME_OP]) || before.ends_with(&[NAME_OP, b'\\'])) {
            return None;
        }
        let mut o = i + 4;
        if aml.get(o) != Some(&PACKAGE_OP) {
            return None;
        }
        o += 1;
        // PkgLength: bits 7:6 of its first byte count the bytes that follow it. Then
        // NumElements.
        o += 1 + usize::from(aml.get(o)? >> 6) + 1;
        let mut integer = || {
            let (value, len) = match *aml.get(o)? {
                0x00 => (0, 1),                // ZeroOp
                0x01 => (1, 1),                // OneOp
                0x0a => (*aml.get(o + 1)?, 2), // BytePrefix
                _ => return None,
            };
            o += len;
            Some(value & 7)
        };
        Some((integer()?, integer()?))
    })
}

#[cfg(test)]
mod tests;
