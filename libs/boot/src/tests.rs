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
