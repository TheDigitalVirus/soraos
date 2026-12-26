//! Damaged volumes: whatever their structures say, nothing panics, everything ends without
//! reading the disk over and over, and every name is safe to use. `SORA_ROUNDS=n` runs longer.

mod common;
use common::*;

use std::collections::BTreeSet;
use std::sync::{Arc, Mutex};

use sora_foreign::{Hint, Kind, Options, Result, Source, Volume, name};

/// The sectors with structures: what opening, listing and looking up read.
fn structures(name: &str) -> Vec<u64> {
    let v = open(name);
    let _ = v.free_blocks();
    let mut folders = vec![v.root().unwrap()];
    while let Some(dir) = folders.pop() {
        for e in list(&v, &dir).unwrap() {
            let o = v.lookup(&dir, &e.name).unwrap();
            // The first byte finds the first blocks of the block tree.
            let _ = v.read(&o, &mut Hint::default(), 0, &mut [0]);
            if o.kind == Kind::Dir {
                folders.push(o);
            }
        }
    }
    let reads = v.source().reads.take();
    let sectors = reads
        .iter()
        .flat_map(|&(at, n)| at / 512..(at + n as u64).div_ceil(512));
    sectors.collect::<BTreeSet<_>>().into_iter().collect()
}

fn damage(b: &mut [u8], sectors: &[u64], rng: &mut Rng) {
    let place = |rng: &mut Rng| sectors[rng.below(sectors.len())] as usize * 512 + rng.below(512);
    for _ in 0..1 + rng.below(4) {
        let at = place(rng).min(b.len() - 64);
        match rng.below(6) {
            0 => b[at] = rng.next() as u8,
            1 => b[at] ^= 1 << rng.below(8),
            2 => {
                // A number at a limit, of 2, 4 or 8 bytes, where one may be.
                let n = 2usize << rng.below(3);
                let at = at & !(n - 1);
                let v = [
                    0,
                    1,
                    u64::MAX,
                    u64::MAX >> 1,
                    1 << 63,
                    1 << 31,
                    0xffff_fff0,
                    0x8000,
                ][rng.below(8)];
                b[at..at + n].copy_from_slice(&v.to_le_bytes()[..n]);
            }
            3 => {
                let at = at & !3;
                let v = u32::from_le_bytes(b[at..at + 4].try_into().unwrap());
                let v = v.wrapping_add([1, u32::MAX, 0x1_0000, 1000][rng.below(4)]);
                b[at..at + 4].copy_from_slice(&v.to_le_bytes());
            }
            4 => {
                // A piece of some other structure.
                let (from, n) = (place(rng).min(b.len() - 64), 1 + rng.below(64));
                b.copy_within(from..from + n, at);
            }
            _ => b[at & !511..][..512].fill(rng.next() as u8 & 1),
        }
    }
}

/// Goes through all of a volume the way programs do: listings in parts, files by their paths.
fn use_all<S: Source>(v: &Volume<S>, rng: &mut Rng) -> Result<u64> {
    let _ = (v.info(), v.free_blocks());
    let (mut left, mut seen) = (vec![String::new()], 0u64);
    let mut buf = vec![0u8; 70_000];
    while let Some(path) = left.pop() {
        let Ok(dir) = v.resolve(&split(&path)) else {
            continue;
        };
        let mut at = 0;
        loop {
            let (mut n, mut found) = (0, Vec::new());
            let r = v.read_dir(&dir, at, &mut |e, next| {
                assert!(next > at, "{path}: the listing goes back");
                (at, n) = (next, n + 1);
                found.push(e);
                n < 100
            });
            for e in found {
                assert!(!matches!(&e.name[..], "" | "." | "..") && e.name.len() <= name::MAX);
                assert!(!e.name.contains(|c: char| c == '/' || c.is_control()));
                seen += 1;
                if seen > 2000 {
                    return Ok(seen);
                }
                let path = format!("{path}/{}", e.name);
                let Ok(o) = v.resolve(&split(&path)) else {
                    continue;
                };
                let mut hint = Hint::default();
                for at in [0, o.size.saturating_sub(1000), rng.next() % o.size.max(1)] {
                    match v.read(&o, &mut hint, at, &mut buf) {
                        Ok(n) => assert!(n <= buf.len() && (n > 0 || at >= o.size)),
                        Err(_) => break,
                    }
                }
                if o.kind == Kind::Dir && path.len() < 4096 {
                    left.push(path);
                }
            }
            if r.is_err() || n == 0 {
                break;
            }
        }
    }
    Ok(seen)
}

#[test]
fn damaged_volumes() {
    let rounds = std::env::var("SORA_ROUNDS").map_or(60, |n| n.parse().unwrap());
    let seed = std::env::var("SORA_SEED").map_or(1, |n| n.parse().unwrap());
    let run = |name: &'static str| {
        let (sectors, clean) = (structures(name), image(name));
        let (mut opened, mut most) = (0, 0);
        for round in 0..rounds {
            let mut rng = Rng((seed << 32 | round) * 2 + 1);
            let mut disk = Disk::of(clean.clone());
            if round % 8 > 0 {
                without_sums(&mut disk.bytes); // or little would go further than those
            }
            damage(&mut disk.bytes, &sectors, &mut rng);
            let start = std::time::Instant::now();
            if let Ok(v) = Volume::open(disk, Options::default()) {
                opened += 1;
                use_all(&v, &mut rng).unwrap();
                most = most.max(v.source().read());
            }
            let took = start.elapsed();
            assert!(took.as_secs() < 20, "{name}: round {round} took {took:?}");
        }
        println!(
            "{name}: {opened} of {rounds} opened, at most {} MiB read",
            most >> 20
        );
        // Most damage leaves most of the volume readable.
        assert!(opened > rounds / 2, "{name}: {opened}");
        assert!(most < 1 << 30, "{name}: {most} bytes read");
    };
    std::thread::scope(|s| {
        for (name, _) in IMAGES {
            s.spawn(move || run(name));
        }
    });
}

#[test]
fn volumes_cut_short() {
    for (name, _) in IMAGES {
        let mut disk = Disk::new(name);
        let mut rng = Rng(3);
        while disk.bytes.len() > 100 {
            let n = disk.bytes.len();
            disk.bytes.truncate(n - n / 3);
            if let Ok(v) = Volume::open(Disk::of(disk.bytes.clone()), Options::default()) {
                use_all(&v, &mut rng).unwrap();
            }
        }
    }
}

/// A disk that somebody changes a byte of at a time, and that notes what is read.
#[derive(Clone, Default)]
struct Shared(Arc<Mutex<(Vec<u8>, BTreeSet<usize>)>>);

impl Source for Shared {
    fn size(&self) -> u64 {
        self.0.lock().unwrap().0.len() as u64
    }
    fn read_at(&self, at: u64, buf: &mut [u8]) -> Result<()> {
        let mut disk = self.0.lock().unwrap();
        let range = at as usize..at as usize + buf.len();
        buf.copy_from_slice(disk.0.get(range.clone()).ok_or(sora_foreign::Error::Io)?);
        if disk.1.len() < 1 << 20 {
            disk.1.extend(range);
        }
        Ok(())
    }
}

/// Whatever byte changes of all that is read to list a folder, there are as many names as before,
/// or an error. FAT has one that says that a file was deleted, and nothing to tell by that it was
/// not; ext2 has more of them, and is not here.
#[test]
fn no_name_vanishes_without_an_error() {
    let run = |name: &'static str, path: &str| {
        let disk = Shared::default();
        disk.0.lock().unwrap().0 = image(name);
        let count = || {
            let v = Volume::open(disk.clone(), Options::default()).ok()?;
            let dir = v.resolve(&split(path)).ok()?;
            let mut n = 0;
            let whole = v.read_dir(&dir, 0, &mut |_, _| {
                n += 1;
                true
            });
            whole.is_ok().then_some(n)
        };
        let all = count();
        assert!(all > Some(1), "{name}");
        let read = std::mem::take(&mut disk.0.lock().unwrap().1);
        // Enough of them for what comes to be not noted any more.
        disk.0.lock().unwrap().1 = (0..1 << 20).collect();
        for at in read {
            let old = {
                let b = &disk.0.lock().unwrap().0;
                let near = &b[at & !15..][..16];
                if near.iter().all(|&n| n == b[at]) {
                    continue; // nothing is there
                }
                b[at]
            };
            // What a bit of memory or of a cable does, and numbers at a limit or near.
            let bits = (0..8).map(|i| old ^ 1 << i);
            for new in bits.chain([0, 1, 0xff, old.wrapping_add(8)]) {
                if new == old || new == 0xe5 {
                    continue;
                }
                disk.0.lock().unwrap().0[at] = new;
                let left = count();
                let place = format!("{name}: {at:#x}: {old:#x} -> {new:#x}");
                assert!(
                    left.is_none() || left >= all,
                    "{place}: {left:?} of {all:?}"
                );
            }
            disk.0.lock().unwrap().0[at] = old;
        }
    };
    std::thread::scope(|s| {
        for name in ["fat12", "fat16", "fat32", "ext4", "ext4-1k", "ntfs"] {
            s.spawn(move || run(name, "Important Documents"));
        }
        // With parts, and with a list of its attributes.
        s.spawn(move || run("ntfs", "names"));
    });
}

/// What of the volume `b` tells where the file `entry` is, how long it is or how much of it was
/// written, and has nothing to be compared with: byte `at` is of that.
fn is_a_limit(name: &str, b: &[u8], file: &str, at: usize) -> bool {
    if name.starts_with("fat") {
        // The first cluster and the size, in the entry of the folder.
        let short = match file {
            "frag.bin" => b"FRAG    BIN",
            _ => b"NOTE    TXT",
        };
        let entry = b.windows(11).position(|w| w == short).unwrap();
        return (entry + 20..entry + 22).contains(&at) || (entry + 26..entry + 32).contains(&at);
    }
    if name != "ntfs" {
        return false; // there are checksums of all of it
    }
    // In the attribute with the data: the size, the part that was written and the clusters, or
    // the size of those that are in the record.
    let text: Vec<u8> = file
        .rsplit('/')
        .next()
        .unwrap()
        .encode_utf16()
        .flat_map(u16::to_le_bytes)
        .collect();
    let number = |at: usize, n: usize| (0..n).rev().fold(0, |v, i| v << 8 | usize::from(b[at + i]));
    let records = (0..b.len())
        .step_by(1024)
        .filter(|&r| b[r..].starts_with(b"FILE"));
    let mut records = records.filter(|&r| b[r..r + 1024].windows(text.len()).any(|w| w == text));
    let record = records.next().unwrap();
    let mut data = record + number(record + 20, 2);
    while number(data, 4) != 0x80 {
        data += number(data + 4, 4);
    }
    match b[data + 8] {
        0 => (data + 16..data + 20).contains(&at),
        _ => (data + 48..data + number(data + 4, 4)).contains(&at),
    }
}

/// Whatever byte changes of all that is read to get to a file and to read it, its content is as
/// before, or there is an error: but for the few fields that nothing else says ([`is_a_limit`]), and
/// the content itself.
#[test]
fn no_file_changes_without_an_error() {
    let run = |name: &'static str, file: &str| {
        let disk = Shared::default();
        let clean = image(name);
        disk.0.lock().unwrap().0 = clean.clone();
        let read = || {
            let v = Volume::open(disk.clone(), Options::default()).ok()?;
            read_path(&v, file).ok()
        };
        let good = read().unwrap();
        let places = std::mem::take(&mut disk.0.lock().unwrap().1);
        disk.0.lock().unwrap().1 = (0..1 << 20).collect();
        let content: BTreeSet<&[u8]> = good.chunks_exact(512).collect();
        for at in places {
            if content.contains(&clean[at & !511..][..512]) {
                continue;
            }
            let old = clean[at];
            if clean[at & !15..][..16].iter().all(|&n| n == old)
                || is_a_limit(name, &clean, file, at)
            {
                continue;
            }
            for new in (0..8).map(|i| old ^ 1 << i).chain([0, 0xff]) {
                disk.0.lock().unwrap().0[at] = new;
                let Some(got) = read().filter(|got| *got != good) else {
                    continue;
                };
                let mut other = got.iter().zip(&good).filter(|(a, b)| a != b);
                let itself = got.len() == good.len()
                    && other.next().is_some_and(|(a, b)| (*a, *b) == (new, old))
                    && other.next().is_none();
                assert!(itself, "{name}: {file}: {at:#x}: {old:#x} -> {new:#x}");
            }
            disk.0.lock().unwrap().0[at] = old;
        }
    };
    std::thread::scope(|s| {
        for name in ["fat12", "fat16", "fat32", "ext4", "ext4-1k", "ntfs"] {
            s.spawn(move || run(name, "Important Documents/note.txt"));
        }
        // One in many pieces.
        for name in ["fat12", "fat16", "fat32", "ntfs"] {
            s.spawn(move || run(name, "frag.bin"));
        }
    });
}
