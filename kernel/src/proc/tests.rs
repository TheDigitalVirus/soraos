//! Self-tests for the ELF loader, process address spaces and user-pointer validation.

use alloc::vec;
use alloc::vec::Vec;

use sora_abi::{limits, vm as prot};

use super::elf::{self, Image};
use super::usercopy::check_range;
use super::vm::{FaultKind, GUARD, MMAP_BASE, UNMAP_STEP_PAGES, Vm};
use crate::arch::mmu::PAGE_SIZE;
use crate::object::vmo::Vmo;
use crate::object::{Error, KResult};
use crate::sync::irqwatch;
use crate::{kprint, ktest};

fn put16(b: &mut [u8], o: usize, v: u16) {
    b[o..o + 2].copy_from_slice(&v.to_le_bytes());
}
fn put32(b: &mut [u8], o: usize, v: u32) {
    b[o..o + 4].copy_from_slice(&v.to_le_bytes());
}
fn put64(b: &mut [u8], o: usize, v: u64) {
    b[o..o + 8].copy_from_slice(&v.to_le_bytes());
}

/// A minimal valid static executable: RX text page + RW data with .bss. The entry's word is an
/// aarch64 `b .`, never run.
fn tiny_elf() -> Vec<u8> {
    let mut f = vec![0u8; 0x2008];
    f[0..4].copy_from_slice(b"\x7fELF");
    f[4] = 2;
    f[5] = 1;
    f[6] = 1;
    put16(&mut f, 0x10, 2);
    put16(&mut f, 0x12, crate::arch::ELF_MACHINE);
    put32(&mut f, 0x14, 1);
    put64(&mut f, 0x18, 0x20_1000);
    put64(&mut f, 0x20, 64);
    put16(&mut f, 0x34, 64);
    put16(&mut f, 0x36, 56);
    put16(&mut f, 0x38, 2);
    let ph = |f: &mut Vec<u8>, i: usize, flags: u32, off: u64, va: u64, fs: u64, ms: u64| {
        let o = 64 + i * 56;
        put32(f, o, 1);
        put32(f, o + 4, flags);
        put64(f, o + 8, off);
        put64(f, o + 16, va);
        put64(f, o + 24, va);
        put64(f, o + 32, fs);
        put64(f, o + 40, ms);
        put64(f, o + 48, 0x1000);
    };
    ph(&mut f, 0, 5, 0x1000, 0x20_1000, 0x10, 0x10);
    ph(&mut f, 1, 6, 0x2000, 0x20_2000, 8, 0x3000);
    // `b .` at the entry; data word.
    put32(&mut f, 0x1000, 0x1400_0000);
    put64(&mut f, 0x2000, 0x1122_3344_5566_7788);
    f
}

fn parse_bytes(b: &[u8]) -> KResult<elf::Parsed> {
    let read = |off: usize, buf: &mut [u8]| -> KResult<()> {
        let src = b.get(off..off + buf.len()).ok_or(Error::BAD_ELF)?;
        buf.copy_from_slice(src);
        Ok(())
    };
    elf::parse(&read, b.len())
}

ktest!(
    fn elf_accepts_valid() {
        let p = parse_bytes(&tiny_elf()).unwrap();
        assert_eq!(p.entry, 0x20_1000);
        assert_eq!(p.segments.len(), 2);
    }
);

ktest!(
    fn elf_rejects_garbage() {
        let good = tiny_elf();
        let bad = |f: &dyn Fn(&mut Vec<u8>)| {
            let mut e = good.clone();
            f(&mut e);
            assert_eq!(parse_bytes(&e).err(), Some(Error::BAD_ELF));
        };
        assert_eq!(parse_bytes(&[]).err(), Some(Error::BAD_ELF));
        assert_eq!(parse_bytes(&good[..63]).err(), Some(Error::BAD_ELF));
        assert_eq!(parse_bytes(&good[..0x1800]).err(), Some(Error::BAD_ELF));
        bad(&|e| e[0] = 0);
        bad(&|e| e[4] = 1); // 32-bit
        bad(&|e| e[5] = 2); // big endian
        bad(&|e| put16(e, 0x10, 3)); // ET_DYN
        bad(&|e| put16(e, 0x12, 243)); // another machine (RISC-V)
        bad(&|e| put16(e, 0x36, 32)); // phentsize
        bad(&|e| put16(e, 0x38, 0)); // no headers
        bad(&|e| put16(e, 0x38, 1000)); // too many headers
        bad(&|e| put64(e, 0x20, u64::MAX - 8)); // phoff overflow
        bad(&|e| put64(e, 0x18, 0x20_2000)); // entry in data
        bad(&|e| put64(e, 0x18, 0x9999_0000)); // entry nowhere
        bad(&|e| put32(e, 64 + 4, 7)); // W+X text
        bad(&|e| put64(e, 64 + 32, 0x100_0000)); // filesz past EOF
        bad(&|e| put64(e, 64 + 40, 0x8)); // memsz < filesz
        bad(&|e| put64(e, 64 + 16, 0x1000)); // below USER_MIN
        bad(&|e| put64(e, 64 + 16, 0xffff_0000_0000_1000)); // kernel half
        bad(&|e| put64(e, 64 + 16, !0xfff)); // wraps
        bad(&|e| put64(e, 64 + 16, 0x20_1800)); // not congruent with offset
        bad(&|e| put64(e, 120 + 16, 0x20_1000)); // overlapping segments
        bad(&|e| put64(e, 120 + 40, u64::MAX)); // memsz overflow
        // Random garbage never parses (and never panics).
        let mut seed = 0x1234_5678_9abc_def1u64;
        for _ in 0..200 {
            let mut g = good.clone();
            for _ in 0..8 {
                seed ^= seed << 13;
                seed ^= seed >> 7;
                seed ^= seed << 17;
                let i = (seed as usize) % 184;
                g[i] = (seed >> 32) as u8;
            }
            let _ = parse_bytes(&g);
        }
    }
);

fn elf_load_body() {
    {
        let vm = Vm::new().unwrap();
        let f = tiny_elf();
        let read = |off: usize, buf: &mut [u8]| -> KResult<()> {
            buf.copy_from_slice(&f[off..off + buf.len()]);
            Ok(())
        };
        let entry = elf::load(
            &vm,
            &Image {
                data: &read,
                size: f.len(),
                vmo: None,
            },
        )
        .unwrap();
        assert_eq!(entry, 0x20_1000);
        assert_eq!(vm.region_count(), 2);
        // Lazy: data page is committed by the loader (it has file contents); bss is not.
        assert_eq!(vm.fault(0x20_2000, true, false), Ok(()));
        assert_eq!(vm.fault(0x20_3000, true, false), Ok(()));
        assert_eq!(vm.fault(0x20_1000, false, true), Ok(()));
        assert_eq!(vm.fault(0x20_1000, true, false), Err(FaultKind::Protection));
        assert_eq!(vm.fault(0x20_2000, false, true), Err(FaultKind::Protection));
        assert_eq!(vm.fault(0x40_0000, false, false), Err(FaultKind::Unmapped));
        assert_eq!(vm.fault(0x20_5000, false, false), Err(FaultKind::Unmapped));
        assert_eq!(vm.resident_pages(), 3);
        // Same fault twice (another thread won the race): fine.
        assert_eq!(vm.fault(0x20_2000, true, false), Ok(()));
        assert_eq!(vm.resident_pages(), 3);
    }
}

/// Runs `f` once to warm up kernel heap slabs, then checks a second run frees every frame.
fn no_frame_leak(f: fn(), what: &str) {
    f();
    let base = crate::test::settled_free_bytes();
    f();
    crate::test::expect_free_back(base, 0, what);
}

ktest!(
    fn elf_load_and_vm_faults() {
        no_frame_leak(elf_load_body, "ELF load + address space teardown");
    }
);

ktest!(
    fn vm_map_unmap_protect() {
        no_frame_leak(vm_body, "VM map/unmap/protect");
    }
);

fn vm_body() {
    {
        let vm = Vm::new().unwrap();
        let rw = prot::READ | prot::WRITE;
        let v = Vmo::new_anon(16 * 4096).unwrap();
        let a = vm.map(v.clone(), 0, 16 * 4096, rw, rw, None, true).unwrap();
        assert!(a >= MMAP_BASE);
        let b = vm
            .map(v.clone(), 0, 4096, prot::READ, rw, None, false)
            .unwrap();
        assert!(b >= a + 16 * 4096 + GUARD, "guard gap between mappings");
        // Stack guard detection.
        assert_eq!(vm.fault(a - 8, true, false), Err(FaultKind::StackOverflow));
        // Rights and W^X.
        assert_eq!(
            vm.map(v.clone(), 0, 4096, rw | prot::EXEC, 7, None, false),
            Err(Error::ACCESS)
        );
        assert_eq!(
            vm.map(v.clone(), 0, 4096, rw, prot::READ, None, false),
            Err(Error::ACCESS)
        );
        assert_eq!(
            vm.map(v.clone(), 4096, 16 * 4096, rw, rw, None, false),
            Err(Error::OUT_OF_RANGE)
        );
        assert_eq!(
            vm.map(v.clone(), 0, 4096, rw, rw, Some(a + 4096), false),
            Err(Error::ALREADY_EXISTS)
        );
        assert_eq!(
            vm.map(v.clone(), 0, 4096, rw, rw, Some(0x1000), false),
            Err(Error::INVALID)
        );
        assert_eq!(
            vm.map(
                v.clone(),
                0,
                8192,
                rw,
                rw,
                Some(limits::USER_END - 4096),
                false
            ),
            Err(Error::INVALID)
        );
        // Populate, punch a hole, check the rest still resolves.
        for i in 0..16 {
            vm.fault(a + i * 4096, true, false).unwrap();
        }
        assert_eq!(vm.resident_pages(), 16);
        vm.unmap(a + 4 * 4096, 4 * 4096).unwrap();
        assert_eq!(vm.resident_pages(), 12);
        assert_eq!(vm.region_count(), 3);
        // (Reported as a stack overflow: the hole is right below a stack piece.)
        assert!(vm.fault(a + 5 * 4096, false, false).is_err());
        // Protect across the split pieces fails on the hole, works on a piece.
        assert_eq!(vm.protect(a, 16 * 4096, prot::READ), Err(Error::NOT_FOUND));
        vm.protect(a, 4 * 4096, prot::READ).unwrap();
        assert_eq!(vm.fault(a + 4096, true, false), Err(FaultKind::Protection));
        assert_eq!(vm.protect(a, 4096, rw | prot::EXEC), Err(Error::ACCESS));
        vm.unmap(MMAP_BASE, 1 << 40).unwrap();
        assert_eq!(vm.region_count(), 0);
        assert_eq!(vm.resident_pages(), 0);
        // The VMO still holds its pages until dropped.
        assert_eq!(v.committed(), 16);
    }
}

// Unmapping used to hold the address space's lock, so mask interrupts, for the whole range (11.7 ms
// of instructions for thousands of regions under TCG), and cutting a region counted its pages one
// by one (3.5 ms for 128 MiB). As in `test::irqoff`, a host stall counts as masked time, so a case
// fails only if all of its attempts exceed the bound.
ktest!(
    fn unmap_keeps_interrupts_open() {
        const BOUND_NS: u64 = 500_000;
        const ATTEMPTS: usize = 3;
        const BIG: usize = 128 << 20;
        const BIG_PAGES: usize = BIG / PAGE_SIZE;
        const MANY: usize = limits::MAPPINGS_PER_PROCESS;
        let rw = prot::READ | prot::WRITE;
        let big = || {
            let vm = Vm::new().unwrap();
            let v = Vmo::new_anon(BIG).unwrap();
            vm.map(v, 0, BIG, rw, rw, Some(MMAP_BASE), false).unwrap();
            for i in 0..BIG_PAGES {
                vm.fault(MMAP_BASE + i * PAGE_SIZE, true, false).unwrap();
            }
            vm
        };
        let many = || {
            let vm = Vm::new().unwrap();
            let v = Vmo::new_anon(PAGE_SIZE).unwrap();
            for i in 0..MANY {
                let at = MMAP_BASE + 2 * i * PAGE_SIZE;
                vm.map(v.clone(), 0, PAGE_SIZE, rw, rw, Some(at), false)
                    .unwrap();
                vm.fault(at, true, false).unwrap();
            }
            vm
        };
        // What to unmap, in pages from `MMAP_BASE`, and how many mapped pages that leaves.
        type Case<'a> = (&'a str, &'a dyn Fn() -> Vm, usize, usize, usize);
        let cases: [Case; 4] = [
            ("128 MiB in one region", &big, 0, BIG_PAGES, 0),
            (
                "the last page of 128 MiB",
                &big,
                BIG_PAGES - 1,
                1,
                BIG_PAGES - 1,
            ),
            (
                "a page inside 128 MiB",
                &big,
                BIG_PAGES / 2 + 7,
                1,
                BIG_PAGES - 1,
            ),
            ("4096 regions", &many, 0, 2 * MANY, 0),
        ];
        for (what, make, first, pages, left) in cases {
            let mut best = u64::MAX;
            for _ in 0..ATTEMPTS {
                let vm = make();
                irqwatch::take_worst();
                vm.unmap(MMAP_BASE + first * PAGE_SIZE, pages * PAGE_SIZE)
                    .unwrap();
                best = best.min(irqwatch::take_worst().0);
                assert_eq!(vm.resident_pages(), left);
                if best < BOUND_NS {
                    break;
                }
            }
            kprint!(
                "  unmapping {}: IRQs masked at most {} us\n",
                what,
                best / 1000
            );
            assert!(
                best < BOUND_NS,
                "unmapping {what} masked IRQs for {} us at best of {ATTEMPTS}",
                best / 1000
            );
        }
    }
);

ktest!(
    fn unmap_in_steps_keeps_neighbours() {
        no_frame_leak(unmap_steps_body, "unmap in steps");
    }
);

fn unmap_steps_body() {
    const PAGES: usize = 3 * UNMAP_STEP_PAGES + 10;
    let rw = prot::READ | prot::WRITE;
    let vm = Vm::new().unwrap();
    let v = Vmo::new_anon(PAGES * PAGE_SIZE).unwrap();
    let a = vm
        .map(v, 0, PAGES * PAGE_SIZE, rw, rw, None, false)
        .unwrap();
    let last = a + (PAGES - 1) * PAGE_SIZE;
    for i in 0..PAGES {
        vm.fault(a + i * PAGE_SIZE, true, false).unwrap();
    }
    let (first_pa, last_pa) = (vm.translate(a), vm.translate(last));
    vm.unmap(a + PAGE_SIZE, (PAGES - 2) * PAGE_SIZE).unwrap();
    assert_eq!((vm.region_count(), vm.resident_pages()), (2, 2));
    assert!(vm.translate(a) == first_pa && vm.translate(last) == last_pa);
    for i in 1..PAGES - 1 {
        let at = a + i * PAGE_SIZE;
        assert!(vm.translate(at).is_none(), "page {i} still mapped");
        assert_eq!(vm.fault(at, false, false), Err(FaultKind::Unmapped));
    }
    // What is left still names the right page of the VMO.
    vm.protect(last, PAGE_SIZE, 0).unwrap();
    vm.protect(last, PAGE_SIZE, rw).unwrap();
    vm.fault(last, true, false).unwrap();
    assert!(vm.translate(last) == last_pa);
}

// Cutting a region shares its count of mapped pages out between the pieces, some of it taken from
// the page tables' own counts: holes, whole tables and both unaligned ends. A page counted in the
// wrong piece does not change their sum, so each piece is looked at without the other.
ktest!(
    fn cutting_a_region_counts_its_pages() {
        const PAGES: usize = 4 * UNMAP_STEP_PAGES;
        // Not at the start of a table.
        const FIRST: usize = 5;
        let rw = prot::READ | prot::WRITE;
        let a = MMAP_BASE + FIRST * PAGE_SIZE;
        // Every third page, but for more than one table's worth left empty.
        let mapped = |i: usize| i.is_multiple_of(3) && !(600..1200).contains(&i);
        let v = Vmo::new_anon(PAGES * PAGE_SIZE).unwrap();
        for cut in [
            1,
            UNMAP_STEP_PAGES - FIRST,
            900,
            3 * UNMAP_STEP_PAGES,
            1800,
            PAGES - 3,
        ] {
            for (kept, gone) in [(0..cut, cut..PAGES), (cut..PAGES, 0..cut)] {
                let vm = Vm::new().unwrap();
                vm.map(v.clone(), 0, PAGES * PAGE_SIZE, rw, rw, Some(a), false)
                    .unwrap();
                for i in (0..PAGES).filter(|&i| mapped(i)) {
                    vm.fault(a + i * PAGE_SIZE, true, false).unwrap();
                }
                vm.protect(a, cut * PAGE_SIZE, prot::READ).unwrap();
                assert_eq!(vm.region_count(), 2);
                vm.unmap(a + gone.start * PAGE_SIZE, gone.len() * PAGE_SIZE)
                    .unwrap();
                let expect = kept.clone().filter(|&i| mapped(i)).count();
                assert_eq!(vm.resident_pages(), expect, "cut at {cut}, {kept:?} kept");
                assert_eq!(
                    vm.mem_stats().private,
                    (expect * PAGE_SIZE) as u64,
                    "the piece's own count: cut at {cut}, {kept:?} kept"
                );
            }
        }
    }
);

// Between two steps another thread may map memory, in what is already free or in a hole ahead:
// the rest of the unmap leaves that alone.
ktest!(
    fn unmap_spares_what_is_mapped_meanwhile() {
        const PAGES: usize = 2 * UNMAP_STEP_PAGES;
        const LEN: usize = PAGES * PAGE_SIZE;
        const GAP: usize = 20;
        let rw = prot::READ | prot::WRITE;
        let v = Vmo::new_anon(LEN).unwrap();

        // Behind the steps, where one large region was.
        let vm = Vm::new().unwrap();
        vm.map(v.clone(), 0, LEN, rw, rw, Some(MMAP_BASE), false)
            .unwrap();
        let mut steps = 0;
        vm.unmap_with(MMAP_BASE, LEN, || {
            steps += 1;
            if steps == 1 {
                vm.map(v.clone(), 0, PAGE_SIZE, rw, rw, Some(MMAP_BASE), false)
                    .unwrap();
                vm.fault(MMAP_BASE, true, false).unwrap();
            }
        })
        .unwrap();
        assert_eq!((steps, vm.region_count(), vm.resident_pages()), (1, 1, 1));

        // From what is free into the hole ahead of the next step (`pick` finds that place), and
        // in a hole further on.
        let vm = Vm::new().unwrap();
        let every = (GAP + 1) * PAGE_SIZE;
        for i in 0..32 {
            let at = MMAP_BASE + i * every;
            vm.map(v.clone(), 0, PAGE_SIZE, rw, rw, Some(at), false)
                .unwrap();
        }
        let far = MMAP_BASE + 30 * every + 3 * PAGE_SIZE;
        let mut new = None;
        vm.unmap_with(MMAP_BASE, 32 * every, || {
            if new.is_none() {
                let next = (0..32)
                    .map(|i| MMAP_BASE + i * every)
                    .find(|&at| vm.mapped_at(at))
                    .unwrap();
                let len = next - GUARD - MMAP_BASE;
                let at = vm.map(v.clone(), 0, len, rw, rw, None, false).unwrap();
                assert_eq!(at, MMAP_BASE);
                vm.map(v.clone(), 0, 3 * PAGE_SIZE, rw, rw, Some(far), false)
                    .unwrap();
                for page in (at..at + len).step_by(PAGE_SIZE) {
                    vm.fault(page, true, false).unwrap();
                }
                // Cut in two: both pieces are as new as the whole was.
                vm.unmap(far + PAGE_SIZE, PAGE_SIZE).unwrap();
                vm.fault(far + 2 * PAGE_SIZE, true, false).unwrap();
                new = Some(len / PAGE_SIZE);
            }
        })
        .unwrap();
        let new = new.expect("one step took everything");
        assert_eq!((vm.region_count(), vm.resident_pages()), (3, new + 1));
        // A later unmap takes those too.
        vm.unmap(MMAP_BASE, 32 * every).unwrap();
        assert_eq!((vm.region_count(), vm.resident_pages()), (0, 0));

        // The process torn down half way: nothing left to do.
        let vm = Vm::new().unwrap();
        vm.map(v, 0, LEN, rw, rw, Some(MMAP_BASE), false).unwrap();
        assert_eq!(vm.unmap_with(MMAP_BASE, LEN, || vm.teardown()), Ok(()));
    }
);

ktest!(
    fn user_range_validation() {
        assert!(check_range(0, 0).is_ok());
        assert!(check_range(usize::MAX, 0).is_ok());
        assert!(check_range(limits::USER_MIN, 4096).is_ok());
        assert!(check_range(limits::USER_END - 8, 8).is_ok());
        assert_eq!(check_range(limits::USER_END - 8, 9), Err(Error::FAULT));
        assert_eq!(check_range(0, 1), Err(Error::FAULT));
        assert_eq!(check_range(limits::USER_MIN - 1, 1), Err(Error::FAULT));
        assert_eq!(check_range(usize::MAX - 3, 8), Err(Error::FAULT));
        assert_eq!(check_range(0xffff_0000_0000_0000, 8), Err(Error::FAULT));
        // Kernel threads have no user memory: copies to user space fault cleanly.
        let mut b = [0u8; 8];
        assert_eq!(
            super::usercopy::copy_from_user(&mut b, 0x1000_0000),
            Err(Error::FAULT)
        );
        assert_eq!(
            super::usercopy::copy_to_user(0x1000_0000, &b),
            Err(Error::FAULT)
        );
        assert_eq!(
            super::usercopy::load_user_u32(0x1000_0000),
            Err(Error::FAULT)
        );
    }
);
