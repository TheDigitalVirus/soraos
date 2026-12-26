//! Every bit of the sector that says where all of a volume is, changed by itself: what is read
//! is right, or it ends with an error. `SORA_VALUES=1` tries every value of each byte.

mod common;
use common::*;

use std::collections::BTreeSet;
use std::ops::Range;

use sora_foreign::{Error, Options, Result, Source, Volume};

/// A volume with one byte changed.
struct Changed<'a> {
    bytes: &'a [u8],
    at: usize,
    to: u8,
}

impl Source for Changed<'_> {
    fn size(&self) -> u64 {
        self.bytes.len() as u64
    }
    fn read_at(&self, at: u64, buf: &mut [u8]) -> Result<()> {
        let from = usize::try_from(at).map_err(|_| Error::Io)?;
        let end = from.checked_add(buf.len()).ok_or(Error::Io)?;
        buf.copy_from_slice(self.bytes.get(from..end).ok_or(Error::Io)?);
        if let Some(b) = self.at.checked_sub(from).and_then(|i| buf.get_mut(i)) {
            *b = self.to;
        }
        Ok(())
    }
}

/// Folders and files of all parts of a volume: of each of the four groups of `ext4-groups`.
const FOLDERS: [&str; 3] = ["", "many", "a/b"];
const FILES: [&str; 9] = [
    "readme.txt",
    "file042.txt", // of `files_in_root`
    "Important Documents/note.txt",
    "data/big.bin",
    "a/b/c/d/deep.txt",
    "many/file000.txt",
    "many/file100.txt",
    "many/file200.txt",
    "many/file299.txt",
];

/// What each of them holds; none if there was an error. That one is not there is no error: a
/// folder that lost names without a word is what this looks for.
fn read(v: &Volume<Changed>) -> Vec<Option<Vec<u8>>> {
    let folder = |path: &str| {
        let all = v.resolve(&split(path)).and_then(|dir| list(v, &dir));
        all.map(|all| {
            let line = |e: &sora_foreign::Entry| format!("{} {:?} {}\n", e.name, e.kind, e.size);
            all.iter().map(line).collect::<String>().into_bytes()
        })
    };
    let all = FOLDERS.iter().map(|p| folder(p));
    let all = all.chain(FILES.iter().map(|p| read_path(v, p)));
    all.map(|r| match r {
        Err(Error::NotFound) => Some(b"not there".to_vec()),
        r => r.ok(),
    })
    .collect()
}

/// The changes to the bytes `range` of the volume that nobody is told of: where, to what, and
/// what is another.
fn silent(bytes: &[u8], range: Range<usize>) -> Vec<(usize, u8, &'static str)> {
    let open = |at: usize, to: u8| Volume::open(Changed { bytes, at, to }, Options::default());
    let good = read(&open(0, bytes[0]).unwrap());
    assert!(good.iter().all(|f| f.is_some()), "it is all right as it is");
    let every_value = std::env::var("SORA_VALUES").is_ok();
    let mut out = Vec::new();
    for at in range {
        let to: Vec<u8> = match every_value {
            true => (0..=255).filter(|v| *v != bytes[at]).collect(),
            false => (0..8).map(|bit| bytes[at] ^ 1 << bit).collect(),
        };
        for to in to {
            let Ok(v) = open(at, to) else { continue };
            let names = FOLDERS.iter().chain(&FILES);
            let other = read(&v).into_iter().zip(&good).zip(names);
            let mut other = other.filter(|((now, good), _)| now.is_some() && now != *good);
            if let Some((_, name)) = other.next() {
                out.push((at, to, *name));
            }
        }
    }
    out
}

/// Changes the numbers of `n` bytes at `at` to `v`, of each `(at, n, v)`.
fn with(mut b: Vec<u8>, what: &[(usize, usize, u64)]) -> Vec<u8> {
    for &(at, n, v) in what {
        b[at..at + n].copy_from_slice(&v.to_le_bytes()[..n]);
    }
    b
}

/// Without the folder that is the first there, and in the first cluster: only files are left, which
/// do not know where they are.
fn only_files() -> Vec<u8> {
    let mut b = files_in_root();
    let entry = b.windows(8).position(|w| w == b"IMPORT~1").unwrap();
    let place = (4 + 2 * 40 + 32) * 512;
    assert!(b[place..].starts_with(b".          "));
    for piece in 0..3 {
        b[entry - piece * 32] = 0xe5;
    }
    b[place..place + 2048].fill(0);
    b
}

/// A volume of FAT16 with the folder `many` behind all of its files. Read as FAT12, the table
/// says there that the folder ends with its first cluster: it is where the files have theirs, of
/// one cluster each.
fn long_folder_at_the_end() -> Vec<u8> {
    let mut b = image("fat16");
    let (tables, len, data) = (4 * 512, 32 * 512, (4 + 2 * 32 + 32) * 512);
    let place = |c: usize| data + (c - 2) * 2048;
    let old = [189, 490, 491, 492, 493];
    for (from, to) in old.into_iter().zip(600..) {
        b.copy_within(place(from)..place(from) + 2048, place(to));
        let next = if from == 493 { 0xffff } else { to as u64 + 1 };
        for t in [tables, tables + len] {
            b = with(b, &[(t + 2 * from, 2, 0), (t + 2 * to, 2, next)]);
        }
    }
    let entry = b.windows(11).position(|w| w == b"MANY       ").unwrap();
    with(b, &[(entry + 26, 2, 600), (place(600) + 26, 2, 600)])
}

#[test]
fn fat() {
    for name in ["fat12", "fat12-4k", "fat16", "fat32", "fat32-4k"] {
        assert_eq!(silent(&image(name), 0..90), [], "{name}");
    }
    assert_eq!(silent(&files_in_root(), 0..90), [], "a folder and files");
    // The number of its slots says where the clusters are, and another byte how large they are: only
    // folders could deny it.
    let found = silent(&only_files(), 0..90);
    let limit = found.iter().all(|f| [13, 17, 18].contains(&f.0));
    assert!(limit, "only files: {found:?}");
    // After its files, a text to be taken for a root folder with other names.
    let text = |b: &mut [u8]| {
        let text = (0..).flat_map(|i| format!("line {i:26}\n").into_bytes());
        b.iter_mut().zip(text).for_each(|(b, t)| *b = t);
    };
    let mut b = one_table();
    text(&mut b[400 * 512..]);
    assert_eq!(silent(&b, 22..24), [], "the length of the only table");
    // And ones before it, to be taken for tables where all files have one cluster.
    let mut b = only_files();
    let [tables, root] = [4, 4 + 2 * 40].map(|at| (8 * 256 + at) * 512);
    b[tables..root].fill(0xff);
    text(&mut b[root..]);
    assert_eq!(silent(&b, 14..16), [], "the place of the tables");
    // Of a number of sectors with several bits, one less leaves so few that it would be FAT12.
    // Some tools do not say which kind it is.
    let small = [(19, 2, 0x7c00)];
    let large = [(19, 2, 0), (32, 4, 0x7c00)];
    let untold = [(19, 2, 0x7c00), (54, 8, 0)];
    for what in [&small[..], &large, &untold] {
        let b = with(long_folder_at_the_end(), what);
        assert_eq!(silent(&b, 0..90), [], "{what:?}");
    }
}

#[test]
fn ext() {
    let v = open("ext4-groups");
    let id = |f: &&str| v.resolve(&split(f)).ok().map(|o| o.id);
    let groups: BTreeSet<u64> = FILES
        .iter()
        .filter_map(id)
        .map(|id| (id - 1) / 88)
        .collect();
    assert_eq!(groups, (0..4).collect());
    for name in ["ext2", "ext2-old", "ext4", "ext4-1k", "ext4-groups"] {
        let mut b = image(name);
        without_sums(&mut b);
        assert_eq!(silent(&b, 1024..2048), [], "{name}");
    }
}

#[test]
fn ntfs() {
    assert_eq!(silent(&image("ntfs"), 0..90), []);
}
