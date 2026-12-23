use sora_fdt::Fdt;
use sora_fdt::tree::{Tree, cells, reg};

use crate::*;

const QEMU_VIRT: &[u8] = include_bytes!("../../fdt/testdata/qemu-virt.dtb");

#[test]
fn list_is_bounded() {
    let mut l: List<u32, 2> = List::new();
    assert!(l.is_empty());
    assert_eq!(l.push(1), Ok(()));
    assert_eq!(l.push(2), Ok(()));
    assert_eq!(l.push(3), Err(3));
    assert_eq!(l.iter().copied().collect::<std::vec::Vec<_>>(), [1, 2]);
    assert_eq!(l.len(), 2);
}

#[test]
fn range_edges() {
    let r = Range { base: 10, size: 5 };
    assert!(r.contains(10) && r.contains(14));
    assert!(!r.contains(9) && !r.contains(15));
    let top = Range {
        base: u64::MAX - 1,
        size: 100,
    };
    assert_eq!(top.end(), u64::MAX);
}

#[test]
fn cmdline_is_cut_on_a_char_boundary() {
    let mut p = Platform::new();
    assert_eq!(p.cmdline(), "");
    p.set_cmdline("scale=150");
    assert_eq!(p.cmdline(), "scale=150");
    // 'é' is two bytes: a cut in the middle must back off, never split it.
    let long: std::string::String = "é".repeat(CMDLINE_CAP);
    p.set_cmdline(&long);
    assert_eq!(p.cmdline().len(), CMDLINE_CAP);
    assert!(p.cmdline().chars().all(|c| c == 'é'));
    let odd: std::string::String = std::format!("a{}", "é".repeat(CMDLINE_CAP));
    p.set_cmdline(&odd);
    // Boundaries fall on odd offsets here, so the cut backs off by one byte.
    assert_eq!(p.cmdline().len(), CMDLINE_CAP - 1);
}

#[test]
fn qemu_virt_platform() {
    let fdt = Fdt::new(QEMU_VIRT).unwrap();
    let p = from_fdt(&fdt);
    // Same RAM the FDT reports.
    let want: std::vec::Vec<_> = fdt.memory_regions().collect();
    let got: std::vec::Vec<_> = p.ram.iter().map(|r| (r.base, r.size)).collect();
    assert_eq!(got, want);
    assert!(!p.ram.is_empty());
    assert!(p.is_ram(p.ram.iter().next().unwrap().base));
    assert!(!p.is_ram(0));
    // `virt` has at least one CPU, enabled through PSCI.
    assert!(!p.cpus.is_empty());
    assert!(p.cpus.iter().all(|c| c.enable == CpuEnable::Psci));
    // And a generic ECAM host bridge.
    let e = p.ecam.iter().next().expect("ecam window");
    assert!(e.range.size > 0 && e.first_bus <= e.last_bus);
    assert_eq!(p.cmdline(), fdt.bootargs());
}

#[test]
fn synthetic_tree() {
    let mut t = Tree::new();
    t.reservations.push((0x4000_0000, 0x1000));
    let mem = t.ensure("/memory@40000000");
    mem.set_str("device_type", "memory");
    mem.set_prop("reg", &reg(2, 2, &[(0x4000_0000, 0x2000_0000)]));
    let cpus = t.ensure("/cpus");
    cpus.set_u32("#address-cells", 1);
    cpus.set_u32("#size-cells", 0);
    for (name, id, method) in [("cpu@0", 0u64, "psci"), ("cpu@1", 1, "spin-table")] {
        let c = cpus.child_or_insert(name);
        c.set_str("device_type", "cpu");
        c.set_prop("reg", &reg(1, 0, &[(id, 0)]));
        c.set_str("enable-method", method);
    }
    let pci = t.ensure("/pcie@10000000");
    pci.set_str("compatible", "pci-host-ecam-generic");
    pci.set_prop("reg", &reg(2, 2, &[(0x10_0000_0000, 0x1000_0000)]));
    pci.set_prop("bus-range", &cells(&[0, 0x3f]));
    let ch = t.ensure("/chosen");
    ch.set_str("bootargs", "nosmp");
    ch.set_u64("linux,initrd-start", 0x4800_0000);
    ch.set_u64("linux,initrd-end", 0x4900_0000);
    let blob = t.to_blob();
    let fdt = Fdt::new(&blob).unwrap();
    let p = from_fdt(&fdt);

    assert_eq!(
        p.reserved.iter().next(),
        Some(&Range {
            base: 0x4000_0000,
            size: 0x1000
        })
    );
    let cpus: std::vec::Vec<_> = p.cpus.iter().copied().collect();
    assert_eq!(
        cpus,
        [
            Cpu {
                id: 0,
                enable: CpuEnable::Psci
            },
            Cpu {
                id: 1,
                enable: CpuEnable::Unknown
            },
        ]
    );
    let e = p.ecam.iter().next().unwrap();
    assert_eq!((e.first_bus, e.last_bus), (0, 0x3f));
    assert_eq!(e.range.base, 0x10_0000_0000);
    assert_eq!(
        p.initrd,
        Some(Range {
            base: 0x4800_0000,
            size: 0x100_0000
        })
    );
    assert_eq!(p.cmdline(), "nosmp");
}

#[test]
fn hostile_blob_does_not_panic() {
    // Truncated and bit-flipped copies of a real blob: building a Platform must never panic.
    let mut seed = 0x9e37_79b9_7f4a_7c15u64;
    let mut next = || {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        seed
    };
    for _ in 0..200 {
        let mut b = QEMU_VIRT.to_vec();
        for _ in 0..8 {
            let i = (next() as usize) % b.len();
            b[i] ^= 1 << (next() % 8);
        }
        if let Ok(fdt) = Fdt::new(&b) {
            let _ = from_fdt(&fdt);
        }
    }
}

// ---- from_bootinfo --------------------------------------------------------------------------

#[test]
fn bootinfo_to_platform() {
    use sora_boot::info::{BOOTINFO_MEM_TYPE, BootInfo, KERNEL_MEM_TYPE};
    use sora_boot::{MemDesc, mem};
    let d = |ty, start, pages| MemDesc { ty, start, pages };
    let mut bi = BootInfo::empty();
    bi.fill_regions([
        d(mem::CONVENTIONAL, 0x0, 0xa0),        // 640 KiB
        d(mem::RESERVED, 0xa0000, 0x60),        // legacy hole: reserved, not RAM
        d(mem::CONVENTIONAL, 0x10_0000, 0x100), // 1 MiB
        d(KERNEL_MEM_TYPE, 0x20_0000, 4),       // follows the usable range: RAM merges
        d(BOOTINFO_MEM_TYPE, 0x20_4000, 2),
        d(mem::ACPI_RECLAIM, 0x30_0000, 8),
        d(mem::RUNTIME_SERVICES_DATA, 0x40_0000, 8), // reserved, not RAM
        d(mem::MMIO, 0xfee0_0000, 1),
    ])
    .unwrap();
    bi.rsdp = 0xfb7_e014;
    bi.framebuffer = sora_boot::info::Framebuffer {
        base: 0x8000_0000,
        size: 0x3e8000,
        width: 1280,
        height: 800,
        stride: 1280,
        format: 1,
    };
    let p = from_bootinfo(&bi).unwrap();
    let ram: std::vec::Vec<_> = p.ram.iter().map(|r| (r.base, r.size)).collect();
    // 0..640K, then 1 MiB..2 MiB+24K merged with kernel and BootInfo, then the ACPI tables.
    assert_eq!(
        ram,
        [
            (0, 0xa0 * 4096),
            (0x10_0000, 0x100_000 + 6 * 4096),
            (0x30_0000, 8 * 4096)
        ]
    );
    let res: std::vec::Vec<_> = p.reserved.iter().map(|r| (r.base, r.size)).collect();
    assert_eq!(
        res,
        [
            (0xa0000, 0x60 * 4096),
            (0x20_0000, 6 * 4096),
            (0x30_0000, 8 * 4096),
            (0x40_0000, 8 * 4096)
        ]
    );
    assert!(p.is_ram(0x20_0000) && !p.is_ram(0xa0000) && !p.is_ram(0x40_0000));
    assert_eq!(p.rsdp, Some(0xfb7_e014));
    let fb = p.framebuffer.unwrap();
    assert_eq!(
        (fb.width, fb.height, fb.range.base),
        (1280, 800, 0x8000_0000)
    );
    assert!(p.cpus.is_empty());
    assert_eq!(p.ram_bytes(), (0xa0 + 0x100 + 6 + 8) * 4096);
}

#[test]
fn bootinfo_system_image_and_command_line() {
    use sora_boot::info::{BootInfo, SYSIMG_MEM_TYPE};
    use sora_boot::{MemDesc, mem};
    let d = |ty, start, pages| MemDesc { ty, start, pages };
    let mut bi = BootInfo::empty();
    bi.fill_regions([
        d(mem::CONVENTIONAL, 0x10_0000, 0x10),
        d(SYSIMG_MEM_TYPE, 0x11_0000, 4),
    ])
    .unwrap();
    bi.sysimg = sora_boot::info::Blob {
        base: 0x11_0000,
        size: 3 * 4096 + 1,
    };
    bi.set_cmdline(b"nogui kbd=fr\n");
    let p = from_bootinfo(&bi).unwrap();
    // RAM, one range with its neighbour; kept through `initrd`, not `reserved`.
    assert_eq!(p.ram_bytes(), 0x14 * 4096);
    assert_eq!(p.ram.len(), 1);
    assert!(p.reserved.is_empty());
    let r = p.initrd.unwrap();
    assert_eq!((r.base, r.size), (0x11_0000, 3 * 4096 + 1));
    assert_eq!(p.cmdline(), "nogui kbd=fr");
}

#[test]
fn bootinfo_without_rsdp_or_framebuffer() {
    use sora_boot::info::BootInfo;
    let p = from_bootinfo(&BootInfo::empty()).unwrap();
    assert_eq!((p.rsdp, p.framebuffer, p.ram.len()), (None, None, 0));
    assert!(p.initrd.is_none() && p.cmdline().is_empty());
}

#[test]
fn bootinfo_unknown_kind_and_overflow() {
    use sora_boot::info::BootInfo;
    let mut bi = BootInfo::empty();
    bi.region_count = 1;
    bi.regions[0].pages = 1;
    bi.regions[0].kind = 99;
    assert_eq!(from_bootinfo(&bi).err(), Some(BootInfoError::UnknownKind));
    // 17 separate RAM islands do not fit MAX_RAM = 16.
    let mut bi = BootInfo::empty();
    bi.region_count = 17;
    for i in 0..17 {
        bi.regions[i].start = (i as u64 + 1) * 0x10_0000;
        bi.regions[i].pages = 1;
        bi.regions[i].kind = 0;
    }
    assert_eq!(from_bootinfo(&bi).err(), Some(BootInfoError::TooManyRam));
}
