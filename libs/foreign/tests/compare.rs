//! A volume as this crate reads it, against the same one mounted by Linux, file by file: for
//! disks larger and odder than those of `fixtures`. Needs an image and where it is mounted:
//!
//! ```text
//! sudo mount -o ro,loop disk.img /mnt      # NTFS: sudo ntfs-3g -o ro disk.img /mnt
//! SORA_IMAGE=disk.img SORA_DIR=/mnt \
//!     cargo test -p sora-foreign --release --test compare -- --ignored --nocapture
//! ```

mod common;
use common::read_all;

use std::collections::BTreeMap;
use std::fs::{self, File};
use std::os::unix::fs::{FileExt, MetadataExt};
use std::path::Path;

use sora_foreign::{Entry, Error, Kind, Object, Options, Result, Source, Volume};

struct Image(File, u64);

impl Source for Image {
    fn size(&self) -> u64 {
        self.1
    }
    fn read_at(&self, at: u64, buf: &mut [u8]) -> Result<()> {
        self.0.read_exact_at(buf, at).map_err(|_| Error::Io)
    }
}

#[derive(Default)]
struct Found {
    files: u64,
    bytes: u64,
    /// Files that this crate says it cannot read, and that Linux cannot either.
    refused: u64,
    damaged: u64,
    /// Those whose name is not shown as it is.
    marked: u64,
    wrong: Vec<String>,
}

fn compare(v: &Volume<Image>, dir: &Object, linux: &Path, found: &mut Found) {
    let mut ours: BTreeMap<String, Entry> = BTreeMap::new();
    let r = v.read_dir(dir, 0, &mut |e, _| {
        if let Some(e) = ours.insert(e.name.clone(), e) {
            found.wrong.push(format!("{linux:?}: {:?} twice", e.name));
        }
        true
    });
    if let Err(e) = r {
        found.wrong.push(format!("{linux:?}: {e:?}"));
    }
    let mut odd = 0;
    for e in fs::read_dir(linux).unwrap() {
        let path = e.unwrap().path();
        let name = path.file_name().unwrap().to_str();
        let Some(e) = name.and_then(|n| ours.remove(n)) else {
            odd += 1;
            continue;
        };
        let wrong = match v.lookup(dir, &e.name) {
            Err(e) => Some(format!("{e:?}")),
            Ok(o) => file(v, &o, &path, found),
        };
        found.wrong.extend(wrong.map(|w| format!("{path:?}: {w}")));
    }
    // Those whose names are not shown as they are: as many, with a mark or not in ASCII.
    found.marked += odd;
    if ours.len() as u64 != odd || ours.keys().any(|n| n.is_ascii()) {
        let more: Vec<_> = ours.keys().collect();
        found
            .wrong
            .push(format!("{linux:?}: {odd} names of Linux are {more:?}"));
    }
}

/// What is wrong with one file or folder.
fn file(v: &Volume<Image>, o: &Object, path: &Path, found: &mut Found) -> Option<String> {
    let m = path.symlink_metadata().unwrap();
    if m.is_dir() {
        compare(v, o, path, found);
        return None;
    }
    if !m.is_file() {
        // ntfs-3g shows what it cannot read as links.
        return (o.kind == Kind::Dir).then(|| "is no folder".into());
    }
    found.files += 1;
    found.bytes += m.size();
    let time = m.mtime() * 1_000_000_000 + m.mtime_nsec();
    if (o.size, o.links) != (m.size(), m.nlink() as u32) {
        return Some(format!("{} bytes, {} names; {m:?}", o.size, o.links));
    }
    // FAT counts in two seconds.
    if (o.modified as i64 - time).abs() > 2_000_000_000 {
        return Some(format!("changed at {}, not {time}", o.modified));
    }
    let want = fs::read(path);
    match (read_all(v, o, 100_003), want) {
        (Err(Error::Unsupported(_)), _) => found.refused += 1,
        (Err(_), Err(_)) => found.damaged += 1,
        (Err(e), Ok(_)) => return Some(format!("{e:?}")),
        (Ok(_), Err(e)) => return Some(format!("Linux cannot read it: {e}")),
        (Ok(got), Ok(want)) if got != want => {
            let at = got.iter().zip(&want).take_while(|(a, b)| a == b).count();
            return Some(format!("differs at byte {at} of {}", want.len()));
        }
        _ => {}
    }
    None
}

#[test]
#[ignore = "needs an image and where Linux mounts it"]
fn as_linux_reads_it() {
    let var = |n: &str| std::env::var(n).unwrap_or_else(|_| panic!("{n} is not set"));
    let image = File::open(var("SORA_IMAGE")).unwrap();
    let size = image.metadata().unwrap().len();
    let v = Volume::open(Image(image, size), Options::default()).unwrap();
    let mut found = Found::default();
    compare(
        &v,
        &v.root().unwrap(),
        Path::new(&var("SORA_DIR")),
        &mut found,
    );
    println!("{:?}, {:?} blocks free", v.info(), v.free_blocks());
    println!(
        "{} files, {} MiB; {} refused, {} damaged, {} with another name",
        found.files,
        found.bytes >> 20,
        found.refused,
        found.damaged,
        found.marked
    );
    for w in found.wrong.iter().take(20) {
        println!("{w}");
    }
    assert!(found.wrong.is_empty(), "{} differ", found.wrong.len());
}
