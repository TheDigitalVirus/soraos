//! Self-test of the physical disk drivers (NVMe, SATA) on the scratch disks the gates give QEMU.
//! It writes, so it only touches disks whose serial number says that they are for it: never
//! another disk of the machine, whatever its name.

use alloc::sync::Arc;
use alloc::vec;
use alloc::vec::Vec;

use crate::drivers::block::{self, BlockDevice, BlockError};
use crate::mm::PAGE_SIZE;
use crate::time::Instant;
use crate::{kprint, sched};

/// How the serial numbers of the test disks start (`disk::TEST_SERIAL` in `xtask`).
const SERIAL: &str = "sora-test";
/// Left in the last 4 KiB of each, where `xtask` looks for it (`disk::TEST_MARK`).
const MARK: &[u8] = b"sora-disk-mark\n\0";

fn byte(at: usize, salt: u8) -> u8 {
    (at as u8).wrapping_mul(31) ^ (at >> 8) as u8 ^ (at >> 16) as u8 ^ salt
}

fn fill(buf: &mut [u8], at: usize, salt: u8) {
    for (i, x) in buf.iter_mut().enumerate() {
        *x = byte(at + i, salt);
    }
}

fn check(buf: &[u8], at: usize, salt: u8) {
    for (i, x) in buf.iter().enumerate() {
        assert_eq!(*x, byte(at + i, salt), "byte {} of the disk", at + i);
    }
}

/// Every access to this byte's sector fails (`disk::BAD_BYTE` in `xtask`).
const BAD_BYTE: usize = 12 << 20;

/// A bad sector fails the request that touches it, and only that one: the disk goes on.
fn errors_are_reported(dev: &dyn BlockDevice) {
    let bs = dev.block_size();
    let bad = (BAD_BYTE / bs) as u64;
    let near = (BAD_BYTE + 64 * 1024) / bs;
    let mut buf = vec![0u8; 16 * bs];
    for round in 0..3 {
        fill(&mut buf, near, round);
        dev.write_blocks(near as u64, &buf).expect("write nearby");
        assert_eq!(dev.read_blocks(bad, &mut buf[..bs]), Err(BlockError::Io));
        dev.read_blocks(near as u64, &mut buf)
            .expect("read after an error");
        check(&buf, near, round);
        assert_eq!(dev.write_blocks(bad, &buf[..bs]), Err(BlockError::Io));
    }
}

/// Several threads, each on its own 1 MiB, in requests of many sizes, some above the
/// largest transfer; then buffers that start anywhere. At the end, a mark in the last
/// 4 KiB, which `xtask` looks for in the image file.
fn write_read_verify(dev: Arc<dyn BlockDevice>) {
    let bs = dev.block_size();
    // A machine's own disk: never formatted behind the user's back.
    assert!(!dev.may_format());
    assert!(
        dev.num_blocks() as usize * bs >= 8 << 20,
        "test disk too small"
    );
    const REGION: usize = 1 << 20;
    let handles: Vec<_> = (0..4usize)
        .map(|t| {
            let dev = dev.clone();
            sched::spawn("disk-test", move || {
                let (base, salt) = (t * REGION, t as u8 * 41);
                let sizes = [1, 3, 8, 9, 16, 63, 256, 300, 2];
                let mut at = 0;
                for n in sizes.iter().cycle() {
                    if at == REGION {
                        break;
                    }
                    let len = (n * bs).min(REGION - at);
                    let mut buf = vec![0u8; len];
                    fill(&mut buf, base + at, salt);
                    let lba = ((base + at) / bs) as u64;
                    dev.write_blocks(lba, &buf).expect("write");
                    at += len;
                }
                let mut all = vec![0u8; REGION];
                dev.read_blocks((base / bs) as u64, &mut all).expect("read");
                check(&all, base, salt);
            })
            .expect("spawn")
        })
        .collect();
    for h in handles {
        assert_eq!(h.join(), 0);
    }
    // Buffers at an odd address (bounced) and at a dword within a page (a segment
    // list that starts mid-page), of one page, two and many.
    let mut heap = vec![0u8; 256 * 1024 + PAGE_SIZE];
    for off in [1, 3, 4, 512, 4092] {
        for len in [bs, 2 * PAGE_SIZE, 200 * 1024] {
            let at = 5 * REGION + off / 4 * bs;
            let buf = &mut heap[off..off + len];
            fill(buf, at, off as u8);
            dev.write_blocks((at / bs) as u64, buf).expect("write");
            buf.fill(0);
            dev.read_blocks((at / bs) as u64, buf).expect("read");
            check(buf, at, off as u8);
        }
    }
    let mut mark = vec![0u8; 4096];
    for (i, x) in mark.iter_mut().enumerate() {
        *x = MARK[i % MARK.len()];
    }
    let last = dev.num_blocks() - (4096 / bs) as u64;
    dev.write_blocks(last, &mark).expect("write the mark");
    dev.flush().expect("flush");
    let n = dev.num_blocks();
    assert_eq!(
        dev.read_blocks(n, &mut mark[..bs]),
        Err(BlockError::OutOfRange)
    );
    assert_eq!(
        dev.write_blocks(last + 1, &mark),
        Err(BlockError::OutOfRange)
    );
    assert_eq!(
        dev.read_blocks(0, &mut mark[..bs - 1]),
        Err(BlockError::Unaligned)
    );
}

crate::ktest!(
    fn physical_disks_write_read_verify() {
        let mut found = 0;
        for dev in block::devices() {
            if !dev.serial().starts_with(SERIAL) {
                continue;
            }
            found += 1;
            let t = Instant::now();
            errors_are_reported(&*dev);
            write_read_verify(dev.clone());
            kprint!(
                "  {} ({} B blocks): ok in {} ms\n",
                dev.name(),
                dev.block_size(),
                t.elapsed().as_millis()
            );
        }
        if found == 0 {
            kprint!("  no test disk, skipped\n");
        }
    }
);

crate::ktest!(
    fn disk_letters() {
        for (n, want) in [
            (0, "sda"),
            (25, "sdz"),
            (26, "sdaa"),
            (701, "sdzz"),
            (702, "sdaaa"),
        ] {
            assert_eq!(block::letters("sd", n), want);
        }
    }
);
