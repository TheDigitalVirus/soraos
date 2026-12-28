//! `BootInfo`: what the x86_64 loader hands to the kernel (physical address in `rdi`, SysV).
//! A plain `repr(C)` block with a magic and a version; the kernel validates it with
//! [`BootInfo::from_ptr`] before reading anything else. The kernel turns it into the
//! architecture-neutral `Platform` (ADR-048).

use crate::{MemDesc, PAGE, mem};

pub const MAGIC: u64 = u64::from_le_bytes(*b"SORABOOT");
pub const VERSION: u32 = 2;
pub const MAX_REGIONS: usize = 256;
/// Bytes of kernel command line the block carries (a longer one is cut by the loader).
pub const CMDLINE_MAX: usize = 1024;

/// `EFI_MEMORY_TYPE` values (OS-defined range) naming the loader's own allocations, so the
/// kernel knows what is the kernel image and what is this block. They are applied to the final
/// memory map with [`retype`] and never handed to the firmware: VirtualBox's EDK2 indexes a
/// table with the type in `ExitBootServices` and faults on values outside the specified ones.
pub const KERNEL_MEM_TYPE: u32 = 0x8000_0001;
pub const BOOTINFO_MEM_TYPE: u32 = 0x8000_0002;
pub const SYSIMG_MEM_TYPE: u32 = 0x8000_0003;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u32)]
pub enum Kind {
    /// RAM the kernel may use right away.
    Usable = 0,
    /// Firmware runtime, ACPI NVS, reserved, unusable...: never touch.
    Reserved = 1,
    /// ACPI tables: free once the kernel has copied what it needs.
    AcpiReclaim = 2,
    /// The kernel image itself.
    Kernel = 3,
    /// This `BootInfo` block: free once the kernel has copied it.
    BootInfo = 4,
    /// The system image ([`BootInfo::sysimg`]): in use for as long as the system runs.
    SysImg = 5,
}

impl Kind {
    pub fn from_u32(v: u32) -> Option<Kind> {
        Some(match v {
            0 => Kind::Usable,
            1 => Kind::Reserved,
            2 => Kind::AcpiReclaim,
            3 => Kind::Kernel,
            4 => Kind::BootInfo,
            5 => Kind::SysImg,
            _ => return None,
        })
    }
}

/// `map` with the ranges in `owned` given their types, splitting descriptors where needed.
/// The ranges in `owned` must not overlap each other.
pub fn retype<'a>(
    map: impl IntoIterator<Item = MemDesc> + 'a,
    owned: &'a [MemDesc],
) -> impl Iterator<Item = MemDesc> + 'a {
    let end_of = |d: &MemDesc| d.start.saturating_add(d.bytes());
    map.into_iter().flat_map(move |d| {
        let end = end_of(&d);
        let mut at = d.start;
        core::iter::from_fn(move || {
            if at >= end {
                return None;
            }
            // The first owned range that reaches into what is left of this descriptor.
            let next = owned
                .iter()
                .filter(|o| o.pages > 0 && o.start < end && end_of(o) > at)
                .min_by_key(|o| o.start);
            let (ty, stop) = match next {
                Some(o) if o.start <= at => (o.ty, end_of(o).min(end)),
                Some(o) => (d.ty, o.start),
                None => (d.ty, end),
            };
            let piece = MemDesc {
                ty,
                start: at,
                pages: (stop - at) / PAGE,
            };
            at = stop;
            Some(piece)
        })
    })
}

/// How a memory-map entry shows up in `BootInfo` (`None`: MMIO, not RAM, left out).
pub fn classify(d: &MemDesc) -> Option<Kind> {
    match d.ty {
        KERNEL_MEM_TYPE => Some(Kind::Kernel),
        BOOTINFO_MEM_TYPE => Some(Kind::BootInfo),
        SYSIMG_MEM_TYPE => Some(Kind::SysImg),
        mem::ACPI_RECLAIM => Some(Kind::AcpiReclaim),
        mem::MMIO | mem::MMIO_PORT_SPACE => None,
        _ if d.is_free_after_exit() => Some(Kind::Usable),
        _ => Some(Kind::Reserved),
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[repr(C)]
pub struct Region {
    pub start: u64,
    pub pages: u64,
    /// A [`Kind`] (kept as a number: the block comes from another program).
    pub kind: u32,
    pub _pad: u32,
}

impl Region {
    pub fn bytes(&self) -> u64 {
        self.pages.saturating_mul(PAGE)
    }
    pub fn end(&self) -> u64 {
        self.start.saturating_add(self.bytes())
    }
    pub fn kind(&self) -> Option<Kind> {
        Kind::from_u32(self.kind)
    }
}

/// A linear framebuffer (`base == 0`: none).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[repr(C)]
pub struct Framebuffer {
    pub base: u64,
    pub size: u64,
    pub width: u32,
    pub height: u32,
    /// Pixels per scan line.
    pub stride: u32,
    /// UEFI `EFI_GRAPHICS_PIXEL_FORMAT`.
    pub format: u32,
}

/// A file the loader read into memory (`base == 0`: none).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[repr(C)]
pub struct Blob {
    /// Physical address, page aligned.
    pub base: u64,
    /// Length in bytes.
    pub size: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InfoError {
    Null,
    Misaligned,
    Magic,
    Version,
    Size,
    Count,
    TooManyRegions,
}

#[repr(C)]
pub struct BootInfo {
    pub magic: u64,
    pub version: u32,
    /// `size_of::<BootInfo>()`, so a kernel and a loader that disagree notice.
    pub size: u32,
    /// Physical address of the ACPI RSDP (0: none).
    pub rsdp: u64,
    pub framebuffer: Framebuffer,
    /// The system image (`\sora\sysimg`).
    pub sysimg: Blob,
    /// The kernel command line (`\sora\cmdline`); see [`BootInfo::set_cmdline`].
    pub cmdline: [u8; CMDLINE_MAX],
    pub cmdline_len: u32,
    pub region_count: u32,
    pub regions: [Region; MAX_REGIONS],
}

impl BootInfo {
    pub const fn empty() -> BootInfo {
        BootInfo {
            magic: MAGIC,
            version: VERSION,
            size: core::mem::size_of::<BootInfo>() as u32,
            rsdp: 0,
            framebuffer: Framebuffer {
                base: 0,
                size: 0,
                width: 0,
                height: 0,
                stride: 0,
                format: 0,
            },
            sysimg: Blob { base: 0, size: 0 },
            cmdline: [0; CMDLINE_MAX],
            cmdline_len: 0,
            region_count: 0,
            regions: [Region {
                start: 0,
                pages: 0,
                kind: 0,
                _pad: 0,
            }; MAX_REGIONS],
        }
    }

    /// Stores `text` (the contents of a command line file) as one line: line breaks become
    /// spaces, the ends are trimmed, and what does not fit is cut at a character boundary.
    /// Bytes that are not UTF-8 end the line.
    pub fn set_cmdline(&mut self, text: &[u8]) {
        let text = match core::str::from_utf8(text) {
            Ok(t) => t,
            Err(e) => core::str::from_utf8(&text[..e.valid_up_to()]).unwrap_or(""),
        };
        let text = text.trim_start_matches('\u{feff}').trim();
        let mut n = text.len().min(CMDLINE_MAX);
        while !text.is_char_boundary(n) {
            n -= 1;
        }
        for (d, s) in self.cmdline.iter_mut().zip(&text.as_bytes()[..n]) {
            *d = if matches!(s, b'\r' | b'\n' | b'\t') {
                b' '
            } else {
                *s
            };
        }
        self.cmdline_len = n as u32;
    }

    /// The kernel command line (empty when the block holds none, or not UTF-8).
    pub fn cmdline(&self) -> &str {
        let n = (self.cmdline_len as usize).min(CMDLINE_MAX);
        core::str::from_utf8(&self.cmdline[..n]).unwrap_or("")
    }

    pub fn regions(&self) -> &[Region] {
        &self.regions[..(self.region_count as usize).min(MAX_REGIONS)]
    }

    pub fn usable_bytes(&self) -> u64 {
        self.regions()
            .iter()
            .filter(|r| r.kind() == Some(Kind::Usable))
            .fold(0u64, |a, r| a.saturating_add(r.bytes()))
    }

    /// Rebuilds the region list from a memory map (ascending addresses, as UEFI returns it;
    /// neighbours of the same kind are merged). Starts over each call, so a retried
    /// `ExitBootServices` can call it again.
    pub fn fill_regions(
        &mut self,
        map: impl IntoIterator<Item = MemDesc>,
    ) -> Result<(), InfoError> {
        self.region_count = 0;
        let mut n = 0usize;
        for d in map {
            let Some(kind) = classify(&d) else { continue };
            if d.pages == 0 {
                continue;
            }
            if n > 0 {
                let last = &mut self.regions[n - 1];
                if last.kind == kind as u32 && last.end() == d.start {
                    last.pages = last.pages.saturating_add(d.pages);
                    continue;
                }
            }
            if n == MAX_REGIONS {
                return Err(InfoError::TooManyRegions);
            }
            self.regions[n] = Region {
                start: d.start,
                pages: d.pages,
                kind: kind as u32,
                _pad: 0,
            };
            n += 1;
        }
        self.region_count = n as u32;
        Ok(())
    }

    /// Validates the block the loader passed.
    ///
    /// # Safety
    /// `p` must be null or point to memory readable for `size_of::<BootInfo>()` bytes that stays
    /// unchanged for `'a`.
    pub unsafe fn from_ptr<'a>(p: *const BootInfo) -> Result<&'a BootInfo, InfoError> {
        if p.is_null() {
            return Err(InfoError::Null);
        }
        if !(p as usize).is_multiple_of(core::mem::align_of::<BootInfo>()) {
            return Err(InfoError::Misaligned);
        }
        // SAFETY: the caller guarantees readability; every field is plain integers, so any bit
        // pattern is a valid value and the checks below decide whether it is meaningful.
        let b = unsafe { &*p };
        if b.magic != MAGIC {
            return Err(InfoError::Magic);
        }
        if b.version != VERSION {
            return Err(InfoError::Version);
        }
        if b.size as usize != core::mem::size_of::<BootInfo>() {
            return Err(InfoError::Size);
        }
        if b.region_count as usize > MAX_REGIONS {
            return Err(InfoError::Count);
        }
        Ok(b)
    }
}
