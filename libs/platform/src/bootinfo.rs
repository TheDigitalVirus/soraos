//! `Platform` from the x86_64 loader's `BootInfo` (UEFI memory map, RSDP, framebuffer, system
//! image, command line).
//!
//! RAM is every region that is memory the kernel may ever use (usable, ACPI tables, the kernel
//! image, the `BootInfo` block, the system image); `reserved` is what it must not touch yet
//! (the kernel image, the `BootInfo` block, ACPI tables until copied, firmware-reserved
//! memory). The system image is kept by the memory manager through `initrd`, as on aarch64.
//! Neighbouring ranges are merged. CPUs and interrupt controllers are not in `BootInfo`: ACPI (MADT) fills
//! them in P2.

use sora_boot::info::{BootInfo, Kind};

use crate::{Framebuffer, List, Platform, Range};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BootInfoError {
    /// More distinct RAM ranges than `MAX_RAM`.
    TooManyRam,
    /// More distinct reserved ranges than `MAX_RESERVED`.
    TooManyReserved,
    /// A region with a kind this kernel does not know (a newer loader).
    UnknownKind,
}

fn add<const N: usize>(list: &mut List<Range, N>, start: u64, size: u64) -> Result<(), ()> {
    if let Some(last) = list.last_mut()
        && last.end() == start
    {
        last.size = last.size.saturating_add(size);
        return Ok(());
    }
    list.push(Range { base: start, size }).map_err(|_| ())
}

pub fn from_bootinfo(b: &BootInfo) -> Result<Platform, BootInfoError> {
    let mut p = Platform::new();
    for r in b.regions() {
        let kind = r.kind().ok_or(BootInfoError::UnknownKind)?;
        let size = r.bytes();
        if matches!(
            kind,
            Kind::Usable | Kind::AcpiReclaim | Kind::Kernel | Kind::BootInfo | Kind::SysImg
        ) {
            add(&mut p.ram, r.start, size).map_err(|_| BootInfoError::TooManyRam)?;
        }
        if matches!(
            kind,
            Kind::Reserved | Kind::AcpiReclaim | Kind::Kernel | Kind::BootInfo
        ) {
            add(&mut p.reserved, r.start, size).map_err(|_| BootInfoError::TooManyReserved)?;
        }
    }
    // Reserved by the memory manager through `initrd`, as on the other architecture.
    if b.sysimg.base != 0 && b.sysimg.size != 0 {
        p.initrd = Some(Range {
            base: b.sysimg.base,
            size: b.sysimg.size,
        });
    }
    p.set_cmdline(b.cmdline());
    if b.rsdp != 0 {
        p.rsdp = Some(b.rsdp);
    }
    let fb = &b.framebuffer;
    if fb.base != 0 {
        p.framebuffer = Some(Framebuffer {
            range: Range {
                base: fb.base,
                size: fb.size,
            },
            width: fb.width,
            height: fb.height,
            stride: fb.stride,
            format: fb.format,
        });
    }
    Ok(p)
}
