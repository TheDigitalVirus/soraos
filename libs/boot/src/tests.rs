use crate::*;

fn d(ty: u32, start: u64, pages: u64) -> MemDesc {
    MemDesc { ty, start, pages }
}

#[test]
fn memory_map_summary() {
    let map = [
        d(mem::CONVENTIONAL, 0x10_0000, 256),        // 1 MiB
        d(mem::BOOT_SERVICES_DATA, 0x20_0000, 16),   // 64 KiB, free after exit
        d(mem::RUNTIME_SERVICES_CODE, 0x30_0000, 8), // 32 KiB reserved
        d(mem::ACPI_RECLAIM, 0x40_0000, 4),          // 16 KiB reserved
        d(mem::MMIO, 0xfee0_0000, 1),                // not counted as RAM
        d(mem::CONVENTIONAL, 0x1_0000_0000, 1024),   // 4 MiB above 4 GiB
    ];
    let s = summarize(map);
    assert_eq!(s.descriptors, 6);
    assert_eq!(s.usable, (256 + 16 + 1024) * PAGE);
    assert_eq!(s.reserved, (8 + 4) * PAGE);
    assert_eq!(s.mmio, PAGE);
    assert_eq!(s.ram_top, 0x1_0000_0000 + 1024 * PAGE);
}

#[test]
fn empty_and_huge_maps_do_not_overflow() {
    assert_eq!(summarize([]), MemSummary::default());
    let s = summarize([d(mem::CONVENTIONAL, u64::MAX - 10, u64::MAX)]);
    assert_eq!(s.usable, u64::MAX);
    assert_eq!(s.ram_top, u64::MAX);
}

fn rsdp_v2() -> [u8; 36] {
    let mut b = [0u8; 36];
    b[..8].copy_from_slice(b"RSD PTR ");
    b[15] = 2;
    b[16..20].copy_from_slice(&0x1234_5678u32.to_le_bytes());
    b[20..24].copy_from_slice(&36u32.to_le_bytes());
    b[24..32].copy_from_slice(&0xdead_beef_0000u64.to_le_bytes());
    // checksums: byte 8 for the first 20 bytes, byte 32 for the whole structure
    b[8] = 0u8.wrapping_sub(sum(&b[..20]));
    b[32] = 0u8.wrapping_sub(sum(&b));
    b
}

#[test]
fn rsdp_revision_2() {
    let b = rsdp_v2();
    let r = parse_rsdp(&b).unwrap();
    assert_eq!(r.revision, 2);
    assert_eq!(r.rsdt, 0x1234_5678);
    assert_eq!(r.xsdt, 0xdead_beef_0000);
    assert_eq!(rsdp_len(&b), Some(36));
}

#[test]
fn rsdp_revision_0() {
    let mut b = [0u8; 20];
    b[..8].copy_from_slice(b"RSD PTR ");
    b[16..20].copy_from_slice(&0x1000u32.to_le_bytes());
    b[8] = 0u8.wrapping_sub(sum(&b));
    let r = parse_rsdp(&b).unwrap();
    assert_eq!((r.revision, r.rsdt, r.xsdt), (0, 0x1000, 0));
}

#[test]
fn rsdp_rejects_damage() {
    let good = rsdp_v2();
    assert_eq!(parse_rsdp(&good[..10]), Err(RsdpError::TooShort));
    let mut b = good;
    b[0] = b'X';
    assert_eq!(parse_rsdp(&b), Err(RsdpError::Signature));
    let mut b = good;
    b[16] ^= 1;
    assert_eq!(parse_rsdp(&b), Err(RsdpError::Checksum));
    let mut b = good;
    b[30] ^= 1; // inside the XSDT address: only the extended checksum sees it
    assert_eq!(parse_rsdp(&b), Err(RsdpError::ExtendedChecksum));
    // A revision 2 structure cut short.
    assert_eq!(parse_rsdp(&good[..30]), Err(RsdpError::TooShort));
    // A hostile `length` field.
    let mut b = good;
    b[20..24].copy_from_slice(&u32::MAX.to_le_bytes());
    b[8] = 0;
    b[8] = 0u8.wrapping_sub(sum(&b[..20]));
    assert_eq!(parse_rsdp(&b), Err(RsdpError::ExtendedChecksum));
    assert_eq!(rsdp_len(&b), None);
    assert_eq!(rsdp_len(&b[..10]), None);
}

// ---- ELF ------------------------------------------------------------------------------------

use crate::elf::{self, ElfError};

/// A minimal ELF64 x86_64 executable with the given PT_LOAD segments `(offset, paddr, filesz,
/// memsz)` and `len` bytes in total.
fn elf_with(entry: u64, segs: &[(u64, u64, u64, u64)], len: usize) -> std::vec::Vec<u8> {
    let mut b = std::vec![0u8; len];
    b[..4].copy_from_slice(&[0x7f, b'E', b'L', b'F']);
    b[4] = 2;
    b[5] = 1;
    b[6] = 1;
    b[16..18].copy_from_slice(&2u16.to_le_bytes());
    b[18..20].copy_from_slice(&62u16.to_le_bytes());
    b[24..32].copy_from_slice(&entry.to_le_bytes());
    b[32..40].copy_from_slice(&64u64.to_le_bytes());
    b[54..56].copy_from_slice(&56u16.to_le_bytes());
    b[56..58].copy_from_slice(&(segs.len() as u16).to_le_bytes());
    for (i, (off, pa, fsz, msz)) in segs.iter().enumerate() {
        let o = 64 + i * 56;
        b[o..o + 4].copy_from_slice(&1u32.to_le_bytes());
        b[o + 8..o + 16].copy_from_slice(&off.to_le_bytes());
        b[o + 16..o + 24].copy_from_slice(&pa.to_le_bytes());
        b[o + 24..o + 32].copy_from_slice(&pa.to_le_bytes());
        b[o + 32..o + 40].copy_from_slice(&fsz.to_le_bytes());
        b[o + 40..o + 48].copy_from_slice(&msz.to_le_bytes());
    }
    b
}

#[test]
fn elf_two_segments_and_span() {
    let b = elf_with(
        0x100_0010,
        &[
            (0x1000, 0x100_0000, 0x800, 0x800),
            (0x2000, 0x100_1000, 0x100, 0x3000),
        ],
        0x3000,
    );
    let e = elf::parse(&b).unwrap();
    assert_eq!(e.count, 2);
    assert_eq!(e.entry, 0x100_0010);
    assert_eq!(e.span(), (0x100_0000, 0x100_4000));
}

#[test]
fn elf_rejects_damage() {
    let good = elf_with(0x100_0000, &[(0x1000, 0x100_0000, 0x100, 0x200)], 0x2000);
    assert!(elf::parse(&good).is_ok());
    assert_eq!(elf::parse(&good[..10]), Err(ElfError::TooShort));
    let mut b = good.clone();
    b[0] = 0;
    assert_eq!(elf::parse(&b), Err(ElfError::NotElf64));
    let mut b = good.clone();
    b[18] = 183; // aarch64
    assert_eq!(elf::parse(&b), Err(ElfError::NotX86_64));
    let mut b = good.clone();
    b[16] = 3; // ET_DYN
    assert_eq!(elf::parse(&b), Err(ElfError::NotExecutable));
    // Program headers past the end of the file.
    let mut b = good.clone();
    b[32..40].copy_from_slice(&u64::MAX.to_le_bytes());
    assert_eq!(elf::parse(&b), Err(ElfError::BadProgramHeaders));
    // Segment data past the end of the file.
    let b = elf_with(0x100_0000, &[(0x1f00, 0x100_0000, 0x400, 0x400)], 0x2000);
    assert_eq!(elf::parse(&b), Err(ElfError::SegmentOutOfFile));
    // filesz > memsz, offset overflow.
    let b = elf_with(0x100_0000, &[(0x1000, 0x100_0000, 0x400, 0x100)], 0x2000);
    assert_eq!(elf::parse(&b), Err(ElfError::SegmentOutOfFile));
    let b = elf_with(0x100_0000, &[(u64::MAX, 0x100_0000, 0x10, 0x10)], 0x2000);
    assert_eq!(elf::parse(&b), Err(ElfError::SegmentOutOfFile));
    // Below 1 MiB, overflowing address.
    let b = elf_with(0x8000, &[(0x1000, 0x8000, 0x10, 0x10)], 0x2000);
    assert_eq!(elf::parse(&b), Err(ElfError::SegmentAddress));
    let b = elf_with(0, &[(0x1000, u64::MAX - 4, 0x10, 0x10)], 0x2000);
    assert_eq!(elf::parse(&b), Err(ElfError::SegmentAddress));
    // Overlap, huge span, entry outside, nothing to load.
    let b = elf_with(
        0x100_0000,
        &[
            (0x1000, 0x100_0000, 0x10, 0x2000),
            (0x1000, 0x100_1000, 0x10, 0x10),
        ],
        0x2000,
    );
    assert_eq!(elf::parse(&b), Err(ElfError::SegmentsOverlap));
    let b = elf_with(
        0x100_0000,
        &[(0x1000, 0x100_0000, 0x10, 0x4000_0000)],
        0x2000,
    );
    assert_eq!(elf::parse(&b), Err(ElfError::SpanTooBig));
    let b = elf_with(0x200_0000, &[(0x1000, 0x100_0000, 0x10, 0x10)], 0x2000);
    assert_eq!(elf::parse(&b), Err(ElfError::EntryOutsideImage));
    let b = elf_with(0x100_0000, &[], 0x2000);
    assert_eq!(elf::parse(&b), Err(ElfError::BadProgramHeaders));
}

#[test]
fn elf_never_panics_on_corruption() {
    let good = elf_with(
        0x100_0000,
        &[
            (0x1000, 0x100_0000, 0x100, 0x200),
            (0x1100, 0x100_1000, 0x10, 0x10),
        ],
        0x2000,
    );
    let mut seed = 0x1234_5678u32;
    for _ in 0..5000 {
        let mut b = good.clone();
        for _ in 0..4 {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            let i = (seed >> 8) as usize % 200;
            b[i] = (seed >> 24) as u8;
        }
        let _ = elf::parse(&b);
    }
}

// ---- BootInfo -------------------------------------------------------------------------------

use crate::info::{self, BootInfo, InfoError, Kind};

#[test]
fn bootinfo_regions_classified_and_merged() {
    let mut bi = BootInfo::empty();
    bi.fill_regions([
        d(mem::CONVENTIONAL, 0x10_0000, 16),
        d(mem::BOOT_SERVICES_DATA, 0x11_0000, 16), // same kind, adjacent: merged
        d(info::KERNEL_MEM_TYPE, 0x100_0000, 8),
        d(info::BOOTINFO_MEM_TYPE, 0x100_8000, 2),
        d(mem::ACPI_RECLAIM, 0x200_0000, 4),
        d(mem::MMIO, 0xfee0_0000, 1), // left out
        d(mem::RUNTIME_SERVICES_DATA, 0x300_0000, 4),
        d(mem::CONVENTIONAL, 0x400_0000, 0), // empty: skipped
    ])
    .unwrap();
    let r = bi.regions();
    assert_eq!(r.len(), 5);
    assert_eq!(
        (r[0].start, r[0].pages, r[0].kind()),
        (0x10_0000, 32, Some(Kind::Usable))
    );
    assert_eq!(r[1].kind(), Some(Kind::Kernel));
    assert_eq!(r[2].kind(), Some(Kind::BootInfo));
    assert_eq!(r[3].kind(), Some(Kind::AcpiReclaim));
    assert_eq!(r[4].kind(), Some(Kind::Reserved));
    assert_eq!(bi.usable_bytes(), 32 * PAGE);
    // Starting over: a second call replaces the first result.
    bi.fill_regions([d(mem::CONVENTIONAL, 0x10_0000, 1)])
        .unwrap();
    assert_eq!(bi.regions().len(), 1);
}

#[test]
fn bootinfo_overflow_is_an_error() {
    let mut bi = BootInfo::empty();
    // Alternating kinds never merge.
    let map = (0..(info::MAX_REGIONS as u64 + 1)).map(|i| {
        d(
            if i % 2 == 0 {
                mem::CONVENTIONAL
            } else {
                mem::RUNTIME_SERVICES_DATA
            },
            i * 0x2000,
            1,
        )
    });
    assert_eq!(bi.fill_regions(map), Err(InfoError::TooManyRegions));
}

#[test]
fn bootinfo_validation() {
    let bi = BootInfo::empty();
    // SAFETY: a live, aligned BootInfo.
    assert!(unsafe { BootInfo::from_ptr(&bi) }.is_ok());
    assert_eq!(
        unsafe { BootInfo::from_ptr(core::ptr::null()) }.err(),
        Some(InfoError::Null)
    );
    let mut b = BootInfo::empty();
    b.magic ^= 1;
    assert_eq!(
        unsafe { BootInfo::from_ptr(&b) }.err(),
        Some(InfoError::Magic)
    );
    let mut b = BootInfo::empty();
    b.version += 1;
    assert_eq!(
        unsafe { BootInfo::from_ptr(&b) }.err(),
        Some(InfoError::Version)
    );
    let mut b = BootInfo::empty();
    b.size += 8;
    assert_eq!(
        unsafe { BootInfo::from_ptr(&b) }.err(),
        Some(InfoError::Size)
    );
    let mut b = BootInfo::empty();
    b.region_count = 10_000;
    assert_eq!(
        unsafe { BootInfo::from_ptr(&b) }.err(),
        Some(InfoError::Count)
    );
    assert!(core::mem::size_of::<BootInfo>() < 2 * PAGE as usize);
}

/// With `SORA_TEST_ELF=<path to a real kernel image>`, the parser accepts what the linker made.
#[test]
fn elf_real_kernel_when_given() {
    let Some(p) = std::env::var_os("SORA_TEST_ELF") else {
        return;
    };
    let b = std::fs::read(p).unwrap();
    let e = elf::parse(&b).unwrap();
    assert_eq!(e.entry, 0x20_0000);
    assert_eq!(e.span().0, 0x20_0000);
}

#[test]
fn a_system_image_allocation_has_its_own_kind() {
    let mut bi = BootInfo::empty();
    bi.fill_regions([
        d(info::SYSIMG_MEM_TYPE, 0x20_0000, 4),
        d(info::SYSIMG_MEM_TYPE, 0x20_4000, 4),
    ])
    .unwrap();
    assert_eq!(bi.regions().len(), 1);
    assert_eq!(bi.regions()[0].kind(), Some(Kind::SysImg));
    assert_eq!(bi.usable_bytes(), 0);
}

#[test]
fn the_command_line_is_one_trimmed_line_cut_at_a_character() {
    let mut bi = BootInfo::empty();
    assert_eq!(bi.cmdline(), "");
    bi.set_cmdline("\u{feff} nogui\tkbd=fr\r\ntest \r\n".as_bytes());
    assert_eq!(bi.cmdline(), "nogui kbd=fr  test");
    // Cut before the character that does not fit whole.
    let mut long = [b'a'; info::CMDLINE_MAX + 1];
    long[info::CMDLINE_MAX - 1..].copy_from_slice("é".as_bytes());
    bi.set_cmdline(&long);
    assert_eq!(bi.cmdline().len(), info::CMDLINE_MAX - 1);
    bi.set_cmdline(b"ok\xffrest");
    assert_eq!(bi.cmdline(), "ok");
    // A length the loader could not have written reads as far as the block goes.
    bi.cmdline_len = u32::MAX;
    assert!(bi.cmdline().len() <= info::CMDLINE_MAX);
}

#[test]
fn owned_ranges_are_cut_out_of_the_firmware_map() {
    let owned = [
        d(info::SYSIMG_MEM_TYPE, 0x10_6000, 2),
        d(info::KERNEL_MEM_TYPE, 0x10_2000, 2),
    ];
    let mut bi = BootInfo::empty();
    bi.fill_regions(info::retype([d(mem::LOADER_DATA, 0x10_0000, 10)], &owned))
        .unwrap();
    let got: std::vec::Vec<_> = bi
        .regions()
        .iter()
        .map(|r| (r.start, r.pages, r.kind().unwrap()))
        .collect();
    assert_eq!(
        got,
        [
            (0x10_0000, 2, Kind::Usable),
            (0x10_2000, 2, Kind::Kernel),
            (0x10_4000, 2, Kind::Usable),
            (0x10_6000, 2, Kind::SysImg),
            (0x10_8000, 2, Kind::Usable),
        ]
    );
}
