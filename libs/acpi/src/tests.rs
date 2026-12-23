extern crate std;
use std::vec;
use std::vec::Vec;

use super::*;

/// A flat buffer standing for physical memory starting at `BASE`.
struct Mem {
    data: Vec<u8>,
}
const BASE: u64 = 0x10_0000;

impl Memory for Mem {
    fn slice(&self, addr: u64, len: usize) -> Option<&[u8]> {
        let o = addr.checked_sub(BASE)? as usize;
        self.data.get(o..o.checked_add(len)?)
    }
}

fn fix_checksum(t: &mut [u8], at: usize) {
    t[at] = 0;
    let s = t.iter().fold(0u8, |a, &x| a.wrapping_add(x));
    t[at] = 0u8.wrapping_sub(s);
}

fn sdt(sig: &[u8; 4], body: &[u8]) -> Vec<u8> {
    let mut t = Vec::new();
    t.extend_from_slice(sig);
    t.extend_from_slice(&((36 + body.len()) as u32).to_le_bytes());
    t.extend_from_slice(&[1, 0]);
    t.extend_from_slice(b"SORAOS");
    t.extend_from_slice(&[0; 20]);
    assert_eq!(t.len(), 36);
    t.extend_from_slice(body);
    fix_checksum(&mut t, 9);
    t
}

fn madt_body() -> Vec<u8> {
    let mut b = Vec::new();
    b.extend_from_slice(&0xfee0_0000u32.to_le_bytes());
    b.extend_from_slice(&1u32.to_le_bytes());
    // two enabled CPUs, one online-capable only, one disabled
    for (uid, id, fl) in [(0u8, 0u8, 1u32), (1, 1, 1), (2, 2, 2), (3, 3, 0)] {
        b.extend_from_slice(&[0, 8, uid, id]);
        b.extend_from_slice(&fl.to_le_bytes());
    }
    // I/O APIC 0 at 0xfec00000
    b.extend_from_slice(&[1, 12, 0, 0]);
    b.extend_from_slice(&0xfec0_0000u32.to_le_bytes());
    b.extend_from_slice(&0u32.to_le_bytes());
    // IRQ0 -> GSI 2, IRQ9 -> GSI 9 level/low
    for (src, gsi, fl) in [(0u8, 2u32, 0u16), (9, 9, 0xd)] {
        b.extend_from_slice(&[2, 10, 0, src]);
        b.extend_from_slice(&gsi.to_le_bytes());
        b.extend_from_slice(&fl.to_le_bytes());
    }
    // an unknown entry kind, skipped
    b.extend_from_slice(&[0x80, 4, 0, 0]);
    b
}

fn mcfg_body() -> Vec<u8> {
    let mut b = vec![0u8; 8];
    b.extend_from_slice(&0xb000_0000u64.to_le_bytes());
    b.extend_from_slice(&[0, 0, 0, 255, 0, 0, 0, 0]);
    b
}

/// RSDP at BASE, XSDT after it, then MADT and MCFG; optionally a v1-only RSDP using the RSDT.
fn machine(v2: bool, madt: Vec<u8>) -> (Mem, u64) {
    let mut m = vec![0u8; 0x1000];
    let tables = [sdt(b"APIC", &madt), sdt(b"MCFG", &mcfg_body())];
    let mut addrs = Vec::new();
    let mut at = 0x200usize;
    for t in &tables {
        m[at..at + t.len()].copy_from_slice(t);
        addrs.push(BASE + at as u64);
        at += t.len().next_multiple_of(16);
    }
    let mut root = Vec::new();
    for a in &addrs {
        if v2 {
            root.extend_from_slice(&a.to_le_bytes());
        } else {
            root.extend_from_slice(&(*a as u32).to_le_bytes());
        }
    }
    let root_t = sdt(if v2 { b"XSDT" } else { b"RSDT" }, &root);
    let root_at = 0x800usize;
    m[root_at..root_at + root_t.len()].copy_from_slice(&root_t);
    let root_addr = BASE + root_at as u64;

    let mut r = Vec::new();
    r.extend_from_slice(b"RSD PTR ");
    r.extend_from_slice(&[0]);
    r.extend_from_slice(b"SORAOS");
    r.push(if v2 { 2 } else { 0 });
    r.extend_from_slice(&(if v2 { 0 } else { root_addr as u32 }).to_le_bytes());
    if v2 {
        fix_checksum(&mut r, 8);
        r.extend_from_slice(&36u32.to_le_bytes());
        r.extend_from_slice(&root_addr.to_le_bytes());
        r.extend_from_slice(&[0, 0, 0, 0]);
        fix_checksum(&mut r, 32);
    } else {
        fix_checksum(&mut r, 8);
    }
    m[0x40..0x40 + r.len()].copy_from_slice(&r);
    (Mem { data: m }, BASE + 0x40)
}

#[test]
fn xsdt_machine_parses() {
    let (mem, rsdp_at) = machine(true, madt_body());
    let rsdp = parse_rsdp(&mem, rsdp_at).unwrap();
    assert_eq!(rsdp.revision, 2);
    let mut n = 0;
    for_each_table(&mem, &rsdp, |_, _| n += 1).unwrap();
    assert_eq!(n, 2);

    let madt = parse_madt(find_table(&mem, &rsdp, *b"APIC").unwrap().unwrap()).unwrap();
    assert_eq!(madt.lapic_addr, 0xfee0_0000);
    assert_eq!(madt.cpus.len(), 4);
    assert!(madt.cpus.as_slice()[0].enabled && madt.cpus.as_slice()[1].enabled);
    assert!(!madt.cpus.as_slice()[2].enabled && madt.cpus.as_slice()[2].online_capable);
    assert!(!madt.cpus.as_slice()[3].enabled && !madt.cpus.as_slice()[3].online_capable);
    assert_eq!(madt.ioapics.as_slice()[0].addr, 0xfec0_0000);
    assert_eq!(madt.overrides.len(), 2);
    assert_eq!(madt.overrides.as_slice()[1].gsi, 9);
    assert_eq!(madt.overrides.as_slice()[1].flags, 0xd);

    let mcfg = parse_mcfg(find_table(&mem, &rsdp, *b"MCFG").unwrap().unwrap()).unwrap();
    assert_eq!(mcfg.len(), 1);
    assert_eq!(mcfg.as_slice()[0].base, 0xb000_0000);
    assert_eq!(mcfg.as_slice()[0].size(), 256 << 20);
    assert_eq!(find_table(&mem, &rsdp, *b"HPET").unwrap(), None);
}

#[test]
fn rsdt_machine_parses() {
    let (mem, rsdp_at) = machine(false, madt_body());
    let rsdp = parse_rsdp(&mem, rsdp_at).unwrap();
    assert_eq!((rsdp.revision, rsdp.xsdt), (0, 0));
    assert!(find_table(&mem, &rsdp, *b"APIC").unwrap().is_some());
}

#[test]
fn local_apic_address_override() {
    let mut b = madt_body();
    b.extend_from_slice(&[5, 12, 0, 0]);
    b.extend_from_slice(&0x1_fee0_0000u64.to_le_bytes());
    let (mem, at) = machine(true, b);
    let rsdp = parse_rsdp(&mem, at).unwrap();
    let madt = parse_madt(find_table(&mem, &rsdp, *b"APIC").unwrap().unwrap()).unwrap();
    assert_eq!(madt.lapic_addr, 0x1_fee0_0000);
}

#[test]
fn x2apic_entry() {
    let mut b = Vec::new();
    b.extend_from_slice(&0xfee0_0000u32.to_le_bytes());
    b.extend_from_slice(&0u32.to_le_bytes());
    b.extend_from_slice(&[9, 16, 0, 0]);
    b.extend_from_slice(&300u32.to_le_bytes());
    b.extend_from_slice(&1u32.to_le_bytes());
    b.extend_from_slice(&7u32.to_le_bytes());
    let madt = parse_madt(&sdt(b"APIC", &b)).unwrap();
    let c = madt.cpus.as_slice()[0];
    assert!(c.x2apic && c.enabled && c.apic_id == 300 && c.uid == 7);
}

#[test]
fn bad_rsdp_is_refused() {
    let (mut mem, at) = machine(true, madt_body());
    assert!(parse_rsdp(&mem, at).is_ok());
    mem.data[0x40 + 15] = 9; // revision byte: the checksum no longer adds up
    assert_eq!(parse_rsdp(&mem, at), Err(Error::BadRsdp));
    mem.data[0x40] = b'X';
    assert_eq!(parse_rsdp(&mem, at), Err(Error::BadRsdp));
    assert_eq!(parse_rsdp(&mem, 0x5000), Err(Error::Unreachable(0x5000)));
}

#[test]
fn bad_table_checksum_and_length_are_refused() {
    let (mut mem, at) = machine(true, madt_body());
    let rsdp = parse_rsdp(&mem, at).unwrap();
    // flip a byte in the MADT body
    mem.data[0x200 + 40] ^= 0xff;
    assert_eq!(
        find_table(&mem, &rsdp, *b"APIC"),
        Err(Error::BadChecksum(*b"APIC"))
    );
    // a length that runs past the buffer
    let (mut mem, at) = machine(true, madt_body());
    let rsdp = parse_rsdp(&mem, at).unwrap();
    mem.data[0x200 + 4..0x200 + 8].copy_from_slice(&0x00ff_0000u32.to_le_bytes());
    assert_eq!(
        find_table(&mem, &rsdp, *b"APIC"),
        Err(Error::Unreachable(BASE + 0x200))
    );
    // a length smaller than the header
    mem.data[0x200 + 4..0x200 + 8].copy_from_slice(&8u32.to_le_bytes());
    assert_eq!(find_table(&mem, &rsdp, *b"APIC"), Err(Error::Truncated));
}

#[test]
fn corrupt_madt_entries_are_refused() {
    let mut b = Vec::new();
    b.extend_from_slice(&0xfee0_0000u32.to_le_bytes());
    b.extend_from_slice(&0u32.to_le_bytes());
    b.extend_from_slice(&[0, 0]); // length 0: would loop forever
    assert_eq!(parse_madt(&sdt(b"APIC", &b)).unwrap_err(), Error::BadEntry);
    let mut b = b[..8].to_vec();
    b.extend_from_slice(&[0, 20, 0, 0]); // runs past the table
    assert_eq!(parse_madt(&sdt(b"APIC", &b)).unwrap_err(), Error::BadEntry);
    let mut b = b[..8].to_vec();
    b.extend_from_slice(&[1, 8, 0, 0, 0, 0, 0, 0]); // I/O APIC with the wrong length
    assert_eq!(parse_madt(&sdt(b"APIC", &b)).unwrap_err(), Error::BadEntry);
}

#[test]
fn too_many_cpus_are_counted_not_lost_silently() {
    let mut b = Vec::new();
    b.extend_from_slice(&0xfee0_0000u32.to_le_bytes());
    b.extend_from_slice(&0u32.to_le_bytes());
    for i in 0..(MAX_CPUS + 3) {
        b.extend_from_slice(&[0, 8, 0, i as u8, 1, 0, 0, 0]);
    }
    let madt = parse_madt(&sdt(b"APIC", &b)).unwrap();
    assert_eq!((madt.cpus.len(), madt.dropped), (MAX_CPUS, 3));
}

#[test]
fn mcfg_rejects_backwards_bus_range() {
    let mut b = vec![0u8; 8];
    b.extend_from_slice(&0xb000_0000u64.to_le_bytes());
    b.extend_from_slice(&[0, 0, 9, 3, 0, 0, 0, 0]);
    assert_eq!(parse_mcfg(&sdt(b"MCFG", &b)).unwrap_err(), Error::BadEntry);
}

/// A machine with an RSDT that lists `fadt`, and `dsdt` where the FADT points.
fn power_machine(flags: u32, dsdt_aml: &[u8]) -> (Mem, u64) {
    let (mut mem, rsdp) = machine(false, madt_body());
    let dsdt = sdt(b"DSDT", dsdt_aml);
    let dsdt_at = 0xa00usize;
    mem.data[dsdt_at..dsdt_at + dsdt.len()].copy_from_slice(&dsdt);
    // Offsets are those of the whole table, 36 bytes of header included.
    let mut body = vec![0u8; 129 - 36];
    let mut put = |at: usize, v: &[u8]| body[at - 36..at - 36 + v.len()].copy_from_slice(v);
    put(40, &((BASE as usize + dsdt_at) as u32).to_le_bytes());
    put(48, &0xb2u32.to_le_bytes());
    put(52, &[0xf1]);
    put(64, &0x604u32.to_le_bytes());
    put(112, &flags.to_le_bytes());
    put(116, &[1, 8, 0, 1]);
    put(120, &0xcf9u64.to_le_bytes());
    put(128, &[0x0f]);
    let fadt = sdt(b"FACP", &body);
    let fadt_at = 0xc00usize;
    mem.data[fadt_at..fadt_at + fadt.len()].copy_from_slice(&fadt);
    let root = sdt(b"RSDT", &((BASE as usize + fadt_at) as u32).to_le_bytes());
    mem.data[0x800..0x800 + root.len()].copy_from_slice(&root);
    (mem, rsdp)
}

#[test]
fn power_off_and_reset_come_from_the_fadt_and_the_dsdt() {
    // A decoy (a reference, not a `Name`), then `Name (\_S5, Package (4) { 5, 0, 0, 0 })`.
    let mut aml = b"XXXX_S5_".to_vec();
    aml.extend_from_slice(&[0x08, b'\\']);
    aml.extend_from_slice(b"_S5_");
    aml.extend_from_slice(&[0x12, 0x07, 0x04, 0x0a, 0x05, 0x00, 0x00, 0x00]);
    let (mem, rsdp) = power_machine(1 << 10, &aml);
    let rsdp = parse_rsdp(&mem, rsdp).unwrap();
    assert_eq!(
        power(&mem, &rsdp),
        Ok(Power {
            pm1a_cnt: 0x604,
            pm1b_cnt: 0,
            s5: Some((5, 0)),
            smi_cmd: 0xb2,
            acpi_enable: 0xf1,
            reset: Some((0xcf9, 0x0f)),
        })
    );
}

#[test]
fn a_dsdt_without_s5_and_a_fadt_without_a_reset_register() {
    // Truncated after the package opcode: no panic, no state.
    let aml = b"\x08_S5_\x12";
    let (mem, rsdp) = power_machine(0, aml);
    let rsdp = parse_rsdp(&mem, rsdp).unwrap();
    let p = power(&mem, &rsdp).unwrap();
    assert_eq!((p.s5, p.reset), (None, None));
}
