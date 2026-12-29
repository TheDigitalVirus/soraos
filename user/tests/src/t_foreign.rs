//! The disks of other systems, below `/disks`: volumes made by their own tools (what they hold
//! is in `libs/foreign/fixtures/make.sh`; `cargo xtask test` attaches them and says so with
//! `otherdisks` on the command line). Every file is read whole and compared, a bad sector and a
//! damaged folder cost only what is in them and are told, and nothing can be changed.

use alloc::format;
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;

use sora_rt::fs::{self, DISKS, File, SeekFrom, path::join};
use sora_rt::process::Command;
use sora_rt::session::capture;
use sora_rt::time::{Duration, Instant};
use sora_rt::{Error, println, sysinfo};

use crate::{Test, check, check_eq};

pub static TESTS: &[Test] = &[
    Test {
        name: "foreign::volumes",
        f: volumes,
    },
    Test {
        name: "foreign::every_file",
        f: every_file,
    },
    Test {
        name: "foreign::links_and_refusals",
        f: links_and_refusals,
    },
    Test {
        name: "foreign::names_that_look_the_same",
        f: names_that_look_the_same,
    },
    Test {
        name: "foreign::bad_sector",
        f: bad_sector,
    },
    Test {
        name: "foreign::damaged_folder",
        f: damaged_folder,
    },
    Test {
        name: "foreign::lost_block",
        f: lost_block,
    },
    Test {
        name: "foreign::copy_to_a_full_disk",
        f: copy_to_a_full_disk,
    },
    Test {
        name: "foreign::copy_over_a_good_file",
        f: copy_over_a_good_file,
    },
    Test {
        name: "foreign::nothing_can_change",
        f: nothing_can_change,
    },
    Test {
        name: "foreign::shell",
        f: shell,
    },
];

/// When every file was changed: 2026-01-02 03:04:06 UTC.
const STAMP: u64 = 1_767_323_046_000_000_000;

const LABELS: [&str; 6] = [
    "SORAFAT12",
    "SORAFAT16",
    "SORAFAT32",
    "SORAEXT2",
    "SORAEXT4",
    "SORANTFS",
];

/// The rest of the word of the kernel's command line that starts so.
fn option(start: &str) -> Option<String> {
    let line = sysinfo::cmdline().ok()?;
    let mut words = line.split_whitespace();
    words.find_map(|w| w.strip_prefix(start)).map(String::from)
}

/// When the files of the volume labelled so were changed. FAT keeps local times.
fn stamp(label: &str) -> u64 {
    let tz: i64 = option("tz=").map_or(0, |v| v.parse().expect("tz"));
    match label.contains("FAT") {
        true => STAMP.wrapping_add_signed(tz * -60_000_000_000),
        false => STAMP,
    }
}

/// Whether the disks are there: a run that attaches them says so.
fn attached() -> bool {
    let there = option("otherdisks").is_some();
    if !there {
        println!("  (no disks of other systems: skipped)");
    }
    there
}

/// The rows of `volumes.txt`: device, type, label and state.
fn table() -> Vec<[String; 4]> {
    let text = fs::read_to_string(&join(DISKS, "volumes.txt")).expect("volumes.txt");
    check!(text.starts_with("DEVICE "), "{text}");
    let rows = text.lines().skip(1).map(|l| {
        let column = |from: usize, len: usize| {
            let s: String = l.chars().skip(from).take(len).collect();
            String::from(s.trim())
        };
        [
            column(0, 12),
            column(24, 9),
            column(34, 16),
            column(51, 999),
        ]
    });
    rows.collect()
}

/// The path at the start of the state of a volume.
fn path_in(state: &str) -> &str {
    state.split(" (").next().unwrap_or(state)
}

/// Where the volume labelled so is mounted.
fn volume(label: &str) -> String {
    let t = table();
    let row = t.iter().find(|r| r[2] == label);
    let row = row.unwrap_or_else(|| panic!("no volume {label} in {t:?}"));
    String::from(path_in(&row[3]))
}

fn volumes() {
    if !attached() {
        return;
    }
    // Nobody looked at the disks yet, if this test runs alone: listing them does.
    let t0 = Instant::now();
    let first = fs::read_dir(DISKS).expect("/disks").count();
    let t = table();
    println!("  {} rows, {} us", t.len(), t0.elapsed().as_micros());
    check!(fs::metadata(DISKS).is_ok_and(|m| m.is_dir() && m.read_only()));
    for (label, fs) in LABELS
        .iter()
        .zip(["fat12", "fat16", "fat32", "ext2", "ext4", "ntfs"])
    {
        let row = t.iter().find(|r| r[2] == *label).expect("a row");
        check_eq!(row[1], fs, "{label}");
        let path = format!("{DISKS}/{}-{label}", row[0]);
        // `xtask` marked this one as in use.
        let note = match *label {
            "SORAFAT12" => " (not shut down cleanly: its last changes may be missing)",
            _ => "",
        };
        check_eq!(row[3], format!("{path}{note}"));
        let s = fs::statfs(&path).expect("statfs");
        check!(
            s.read_only() && s.name == format!("{fs} {}", row[0]),
            "{s:?}"
        );
        check!(s.free_blocks > 0 && s.free_blocks < s.total_blocks, "{s:?}");
    }
    // What cannot be read is listed with the reason, and the disk with /data is there.
    let locked = t
        .iter()
        .find(|r| r[1] == "bitlocker")
        .expect("the locked one");
    check_eq!(locked[3], "SORAOS cannot read this type");
    let empty = t.iter().find(|r| r[0] == "sda").expect("a test disk");
    check_eq!(empty[1..], ["-", "-", "nothing SORAOS knows"]);
    check!(!fs::exists(&join(DISKS, &locked[0])));
    check!(
        t.iter().any(|r| r[0] == "vdc" && r[1] == "sora-fs"),
        "{t:?}"
    );
    // The directory lists the ones that can be read, and that file.
    let mut names: Vec<String> = Vec::new();
    for e in fs::read_dir(DISKS).expect("/disks") {
        let e = e.expect("entry");
        check_eq!(e.is_dir(), e.name != "volumes.txt", "{}", e.name);
        names.push(e.name);
    }
    names.sort();
    let mut want: Vec<String> = t
        .iter()
        .filter_map(|r| path_in(&r[3]).strip_prefix(DISKS)?.strip_prefix('/'))
        .map(String::from)
        .collect();
    want.push(String::from("volumes.txt"));
    want.sort();
    check_eq!(names, want);
    check_eq!(first, names.len());
}

fn pattern(n: usize) -> Vec<u8> {
    (0..n).map(|i| (i % 251) as u8).collect()
}

/// The files that every volume has.
fn tree() -> Vec<(String, Vec<u8>)> {
    let mut t: Vec<(String, Vec<u8>)> = Vec::new();
    for (p, d) in [
        ("readme.txt", &b"a test volume\n"[..]),
        (
            "Important Documents/note.txt",
            b"hello from the test volume\n",
        ),
        (
            "Important Documents/relat\u{f3}rio.txt",
            "acentua\u{e7}\u{e3}o: \u{e7}\u{e3}o\n".as_bytes(),
        ),
        ("data/empty", b""),
        ("a/b/c/d/deep.txt", b"deep\n"),
    ] {
        t.push((String::from(p), d.to_vec()));
    }
    t.push((String::from("data/big.bin"), pattern(300_000)));
    for i in 0..300 {
        t.push((
            format!("many/file{i:03}.txt"),
            format!("file {i:03}\n").into_bytes(),
        ));
    }
    t
}

fn every_file() {
    if !attached() {
        return;
    }
    let tree = tree();
    for label in LABELS {
        let v = volume(label);
        let t0 = Instant::now();
        for (p, data) in &tree {
            let p = join(&v, p);
            if label == "SORAFAT16" && p.ends_with("big.bin") {
                continue; // the bad sector
            }
            let m = fs::metadata(&p).unwrap_or_else(|e| panic!("{p}: {e:?}"));
            check!(m.is_file() && m.read_only(), "{p}");
            let want = (data.len() as u64, stamp(label));
            check_eq!((m.size, m.mtime), want, "{p}");
            check!(fs::read(&p).as_ref() == Ok(data), "{p}: wrong contents");
        }
        let us = t0.elapsed().as_micros();
        // The listing agrees, whatever the size of the caller's batches.
        let mut names = Vec::new();
        for e in fs::read_dir(&join(&v, "many")).expect("many") {
            let e = e.expect("entry");
            check!(
                e.is_file() && e.size == 9 && e.mtime == stamp(label),
                "{label}: {e:?}"
            );
            names.push(e.name);
        }
        names.sort();
        let want: Vec<String> = (0..300).map(|i| format!("file{i:03}.txt")).collect();
        check_eq!(names, want, "{label}");
        println!("  {label}: {} files in {us} us", tree.len());
    }
}

/// Checks what the file at `p` holds, or why it cannot be read.
fn holds(p: &str, want: Result<&[u8], Error>) {
    let got = fs::read(p);
    let ok = got.as_deref() == want.as_ref().map(|w| *w);
    check!(ok, "{p}: {:?}", got.map(|g| g.len()));
}

fn links_and_refusals() {
    if !attached() {
        return;
    }
    for label in ["SORAEXT2", "SORAEXT4"] {
        let v = volume(label);
        for p in ["links/file", "links/self/self/self/file"] {
            holds(&join(&v, p), Ok(b"a test volume\n"));
        }
        let note = join(&v, "links/folder/note.txt");
        holds(&note, Ok(b"hello from the test volume\n"));
        holds(&join(&v, "links/absolute"), Ok(&pattern(300_000)));
        holds(&join(&v, "links/caf\u{e9}.txt"), Ok(b"old name\n"));
        holds(&join(&v, "links/loop"), Err(Error::LIMIT));
        holds(&join(&v, "links/broken"), Err(Error::NOT_FOUND));
        // Listed, a link is a link; asked about, it is what it leads to.
        let entries = fs::read_dir(&join(&v, "links")).expect("links");
        let entries = entries.map(|e| e.expect("entry"));
        let links: Vec<String> = entries.filter(|e| e.is_link()).map(|e| e.name).collect();
        check_eq!(links.len(), 8, "{label}: {links:?}");
        check!(fs::metadata(&join(&v, "links/folder")).is_ok_and(|m| m.is_dir()));
        // 70 MiB of hole cost no memory and little time.
        let f = File::open(&join(&v, "data/far.bin")).expect("far.bin");
        let mut b = [1u8; 16];
        check_eq!(f.seek(SeekFrom::End(-12)), Ok((70 << 20) - 3));
        check_eq!(f.read(&mut b), Ok(12));
        check_eq!(b[..12], *b"\0\0\0far away\n");
    }
    let refused = Err(Error::UNSUPPORTED);
    holds(&join(&volume("SORAEXT4"), "encrypted"), refused);

    let v = volume("SORANTFS");
    let packed = fs::read(&join(&v, "packed/mixed.bin")).expect("a compressed file");
    let line = b"the same line again and again\n";
    check!(
        packed.chunks(line.len()).take(2184).all(|l| l == line),
        "compressed"
    );
    check!(packed.ends_with(b"\0\0\0\0the end\n") && packed.len() == 196_616);
    let sparse = fs::read(&join(&v, "data/sparse.bin")).expect("a sparse file");
    check!(sparse.len() == (1 << 20) + 15 && sparse.ends_with(b"\0after the hole\n"));
    // Case does not matter.
    holds(&join(&v, "README.TXT"), Ok(b"a test volume\n"));
    holds(&join(&v, "cloud here.txt"), Ok(b"kept on this disk too\n"));
    // Never zeros in the place of data that is not here.
    for p in [
        "cloud.txt",
        "offline.txt",
        "compact.exe",
        "symlink",
        "junction/big.bin",
    ] {
        holds(&join(&v, p), refused);
    }
}

/// The contents of the files in a directory, sorted.
fn contents(dir: &str) -> Vec<String> {
    let files = fs::read_dir(dir).unwrap_or_else(|e| panic!("{dir}: {e:?}"));
    let files = files.map(|e| join(dir, &e.expect("entry").name));
    let mut v: Vec<String> = files
        .map(|p| fs::read_to_string(&p).unwrap_or_else(|e| panic!("{p}: {e:?}")))
        .collect();
    v.sort();
    v
}

/// Names that differ only in what cannot be shown (Latin-1 next to UTF-8, control characters):
/// a copy of the folder has all the files.
fn names_that_look_the_same() {
    if !attached() {
        return;
    }
    const TO: &str = "/data/foreign-names";
    let _ = fs::remove_dir_all(TO);
    // Of ext, with three links to files, which are copied as those files.
    let (l, u, two) = ("in Latin-1\n", "in UTF-8\n", "two\n");
    for (dir, want) in [
        ("SORAEXT2/names", &[l, l, u, u, "one\n", two, two][..]),
        ("SORAEXT4/names", &[l, l, u, u, "one\n", two, two]),
        ("SORANTFS/odd", &["high\n", "low\n", "one\n", two]),
    ] {
        let (label, folder) = dir.split_once('/').expect("a folder");
        let from = join(&volume(label), folder);
        check_eq!(contents(&from), want, "{dir}");
        let (code, out) = sh(&format!("cp -r {from} {TO}"));
        check!(code == 0 && out.is_empty(), "{out}");
        check_eq!(contents(TO), want, "the copy of {dir}");
        fs::remove_dir_all(TO).expect("clean up");
    }
}

/// `xtask` made a sector bad 100 KiB into this file.
fn bad_sector() {
    if !attached() {
        return;
    }
    let whole = pattern(300_000);
    let p = join(&volume("SORAFAT16"), "data/big.bin");
    let f = File::open(&p).expect("big.bin");
    check_eq!(f.metadata().map(|m| m.size), Ok(300_000));
    let mut got = Vec::new();
    let mut buf = vec![0u8; 300_000];
    let error = loop {
        match f.read(&mut buf) {
            Ok(0) => panic!("the bad sector did not show"),
            Ok(n) => got.extend_from_slice(&buf[..n]),
            Err(e) => break e,
        }
    };
    check_eq!(error, Error::IO);
    check!(
        got.len() > 90_000 && got.len() <= 102_400,
        "{} bytes",
        got.len()
    );
    check!(got == whole[..got.len()], "what came before it");
    // Past it, the file goes on.
    let after = got.len() + 8192;
    check_eq!(f.seek(SeekFrom::Start(after as u64)), Ok(after as u64));
    let mut rest = Vec::new();
    f.read_to_end(&mut rest).expect("the rest");
    check!(rest == whole[after..], "what comes after it");
}

/// `xtask` damaged this folder of 150 files: a part of it cannot be read, and two of the names
/// are the same. Whoever goes through it gets the rest, and is told.
fn damaged_folder() {
    if !attached() {
        return;
    }
    const TO: &str = "/data/foreign-photos";
    let _ = fs::remove_dir_all(TO);
    let dir = join(&volume("SORAEXT2"), "photos");
    let (mut names, mut errors) = (Vec::new(), Vec::new());
    for e in fs::read_dir(&dir).expect("photos") {
        match e {
            Ok(e) => names.push(e.name),
            Err(e) => errors.push(e),
        }
    }
    check_eq!((names.len(), &errors[..]), (119, &[Error::IO][..]));
    names.sort();
    let twice = names.windows(2).find(|w| w[0] == w[1]);
    let twice = join(&dir, &twice.expect("a name that is there twice")[0]);
    names.dedup();
    let holds_photo = |p: &str| {
        let number = &p[p.len() - 7..p.len() - 4];
        holds(p, Ok(format!("photo {number}\n").as_bytes()));
    };
    names.iter().for_each(|n| holds_photo(&join(&dir, n)));
    // Whether a name that was not seen is there cannot be told.
    let lost = (0..150).map(|i| format!("photo{i:03}.jpg"));
    let lost = lost.filter(|n| !names.contains(n)).map(|n| join(&dir, &n));
    let lost: Vec<String> = lost.collect();
    check_eq!(lost.len(), 32);
    check_eq!(fs::metadata(&lost[0]).err(), Some(Error::IO));

    // Every program that goes through a folder says that this one has more.
    let missing = format!("{dir}: some of it is missing: I/O error\n");
    let twice = format!("{twice}: there twice, only one of them can be read\n");
    for (line, status, said) in [
        (format!("cp -r {dir} {TO}"), 1, &[&twice, &missing][..]),
        (format!("ls {dir}"), 1, &[&missing]),
        (format!("echo {dir}/*"), 0, &[&missing]),
        (format!("tar -cf {TO}/tar {dir}"), 1, &[&twice]),
        (format!("find {dir}"), 1, &[]),
        (format!("grep -r 7 {dir}"), 2, &[]),
        (format!("diff -r {dir} {TO}"), 2, &[]),
    ] {
        let (code, out) = sh(&line);
        check_eq!(code, status, "{line}: {out}");
        let told = |l: &str| l.ends_with(": I/O error") || l.ends_with(": IO");
        let told = out.lines().any(|l| l.contains("/photos: ") && told(l));
        check!(told, "{line}: {out}");
        for s in said {
            check!(out.contains(&s[..]), "{line}: no {s:?} in {out}");
        }
    }
    fs::remove_file(&join(TO, "tar")).expect("clean up");
    let mut copied: Vec<String> = Vec::new();
    for e in fs::read_dir(TO).expect("the copy") {
        copied.push(e.expect("entry").name);
    }
    copied.sort();
    check_eq!(copied, names);
    names.iter().for_each(|n| holds_photo(&join(TO, n)));
    fs::remove_dir_all(TO).expect("clean up");
    // Moved to another disk, it stays where it is: it does not even try to remove it.
    let (code, out) = sh(&format!("mv {dir} {TO}"));
    let kept = format!("mv: {dir}: kept, as not all of it was copied\n");
    check!(code == 1 && out.ends_with(&kept), "{out}");
    check!(
        out.contains(&missing) && !out.contains("read-only"),
        "{out}"
    );
    check!(fs::exists(&join(TO, &names[0])));
    fs::remove_dir_all(TO).expect("clean up");
    // A whole one is copied, and then cannot be removed there.
    let file = join(&volume("SORAEXT2"), "readme.txt");
    let kept = format!("mv: {file}: read-only filesystem\n");
    check_eq!(sh(&format!("mv {file} {TO}")), (1, kept));
    holds(TO, Ok(b"a test volume\n"));
    fs::remove_file(TO).expect("clean up");
}

/// `xtask` took a block out of this file. It reads as zeros, as holes do, but the disk says that
/// there is more: whoever reads all of it is told after the last byte.
fn lost_block() {
    if !attached() {
        return;
    }
    const TO: &str = "/data/foreign-lost";
    let from = join(&volume("SORAEXT2"), "data/holes.bin");
    let mut want = vec![0u8; 39 * 32768 + 16384];
    for i in 0..40 {
        want[i * 32768..][..16384].fill(i as u8 + 1);
    }
    want[3 * 1024..][..1024].fill(0);
    let (f, mut buf) = (File::open(&from).expect("holes.bin"), vec![0u8; 100_000]);
    let mut got = Vec::new();
    let end = loop {
        match f.read(&mut buf) {
            Ok(0) => break None,
            Ok(n) => got.extend_from_slice(&buf[..n]),
            Err(e) => break Some(e),
        }
    };
    check!(got == want, "{} bytes", got.len());
    check_eq!(end, Some(Error::IO));
    // A copy in memory has nowhere to say so: there is none.
    check_eq!(f.vmo().err(), Some(Error::IO));

    let folder = from.trim_end_matches("/holes.bin");
    for (line, who, said) in [
        (format!("cp {from} {TO}"), "cp", "all of it was copied"),
        (
            format!("tar -cf {TO}.tar -C {folder} holes.bin"),
            "tar",
            "all of it is in the archive",
        ),
    ] {
        let want = format!("{who}: {from}: I/O error; {said}, but it may be damaged\n");
        check_eq!(sh(&line), (1, want), "{line}");
    }
    check!(fs::read(TO).as_ref() == Ok(&want), "the copy");
    // What is at the destination stays if nothing can be read of the source.
    let locked = join(&volume("SORAEXT4"), "encrypted");
    let refused = format!("cp: {locked}: not supported\n");
    check_eq!(sh(&format!("cp {locked} {TO}")), (1, refused));
    check!(fs::read(TO).as_ref() == Ok(&want), "what was there");
    for p in [String::from(TO), format!("{TO}.tar")] {
        fs::remove_file(&p).expect("clean up");
    }
}

/// The names in a directory, sorted.
fn names_in(dir: &str) -> Vec<String> {
    let entries = fs::read_dir(dir).expect("read_dir");
    let mut names: Vec<String> = entries.map(|e| e.expect("entry").name).collect();
    names.sort();
    names
}

/// `far.bin` is larger than the disk with /data: that ends the copy, there is no use in trying
/// the files after it and in saying the same of each. What it would have replaced is there.
fn copy_to_a_full_disk() {
    if !attached() {
        return;
    }
    const TO: &str = "/data/foreign-full";
    let _ = fs::remove_dir_all(TO);
    let v = volume("SORAEXT4");
    let data = join(&join(TO, fs::path::file_name(&v)), "data");
    let old = join(&data, "far.bin");
    fs::create_dir_all(&data).expect("mkdir");
    fs::write(&old, "a good one").expect("write");
    let (code, out) = sh(&format!("cp -r {v} {TO}"));
    let full = format!("cp: {v}: no space left on the filesystem\n");
    check!(code == 1 && out.ends_with(&full), "{out}");
    check_eq!(out.matches("no space").count(), 1, "{out}");
    holds(&old, Ok(b"a good one"));
    let names = names_in(&data);
    check!(!names.iter().any(|n| n.contains("(2)")), "{names:?}");
    fs::remove_dir_all(TO).expect("clean up");
}

/// What is where a copy goes stays until the copy is whole. One that is not, or may not be, is
/// beside it.
fn copy_over_a_good_file() {
    if !attached() {
        return;
    }
    const DIR: &str = "/data/foreign-over";
    let _ = fs::remove_dir_all(DIR);
    fs::create_dir(DIR).expect("mkdir");
    let good = pattern(300_000);
    let (to, copy) = (join(DIR, "big.bin"), join(DIR, "big (2).bin"));
    fs::write(&to, &good).expect("write");
    // One with a bad sector, and one that lost a block.
    let cut = join(&volume("SORAFAT16"), "data/big.bin");
    let doubtful = join(&volume("SORAEXT2"), "data/holes.bin");
    let there = format!("; the copy is {copy}, and {to} was not changed\n");
    for (command, from, said, len) in [
        ("cp", &cut, "only its first ", 90_000..102_401),
        ("mv", &cut, "only its first ", 90_000..102_401),
        (
            "mv",
            &doubtful,
            "all of it was copied",
            1_294_336..1_294_337,
        ),
    ] {
        let (code, out) = sh(&format!("{command} {from} {to}"));
        let start = format!("{command}: {from}: I/O error; {said}");
        check!(out.starts_with(&start) && out.contains(&there), "{out}");
        check!(code == 1 && out.contains("kept") == (command == "mv"));
        check!(fs::read(&to).as_ref() == Ok(&good), "{command} {from}");
        let got = fs::read(&copy).expect("the copy").len();
        check!(len.contains(&got), "{command} {from}: {got} bytes");
        fs::remove_file(&copy).expect("clean up");
    }
    // A whole one takes its place, and that of a folder in one that is there already.
    let from = join(&volume("SORAFAT16"), "readme.txt");
    check_eq!(sh(&format!("cp {from} {to}")), (0, String::new()));
    holds(&to, Ok(b"a test volume\n"));
    let (code, out) = sh(&format!("cp -r {} {DIR}", join(&volume("SORAEXT4"), "a")));
    check!(code == 0 && out.is_empty(), "{out}");
    let (code, out) = sh(&format!("cp -r {} {DIR}", join(&volume("SORAEXT2"), "a")));
    check!(code == 0 && out.is_empty(), "{out}");
    check_eq!(names_in(DIR), ["a", "big.bin"]);
    check_eq!(names_in(&join(DIR, "a/b/c/d")).len(), 2);
    fs::remove_dir_all(DIR).expect("clean up");
}

fn nothing_can_change() {
    if !attached() {
        return;
    }
    let mut dirs: Vec<String> = LABELS.iter().map(|l| volume(l)).collect();
    dirs.push(String::from(DISKS));
    let ro = Some(Error::READ_ONLY);
    for v in dirs {
        let (new, old) = (join(&v, "new"), join(&v, "readme.txt"));
        check_eq!(fs::write(&new, "x").err(), ro, "{v}");
        check_eq!(fs::create_dir(&new).err(), ro, "{v}");
        check_eq!(fs::remove_file(&old).err(), ro, "{v}");
        check_eq!(fs::remove_dir(&join(&v, "many")).err(), ro, "{v}");
        check_eq!(fs::rename(&old, &new).err(), ro, "{v}");
        if v != DISKS {
            for o in [
                File::options().write(true).open(&old),
                File::options().append(true).open(&old),
                File::options().write(true).truncate(true).open(&old),
            ] {
                check_eq!(o.err(), ro, "{v}");
            }
            // A mount point cannot be removed or renamed either, nor a file moved to it.
            check_eq!(fs::remove_dir(&v).err(), Some(Error::BUSY), "{v}");
            check_eq!(fs::rename(&v, &new).err(), Some(Error::BUSY), "{v}");
            // A file opened to read refuses writes; its private copy does not change it.
            let f = File::open(&old).expect("readme.txt");
            check!(f.write(b"x").is_err() && f.set_len(0).is_err() && f.touch().is_err());
            check!(f.vmo().is_ok(), "{v}: a copy in memory");
        }
        check!(!fs::exists(&new), "{v}");
    }
}

fn sh(line: &str) -> (i64, String) {
    let deadline = Instant::now() + Duration::from_secs(60);
    let cmd = Command::new("/bin/sh").arg("-c").arg(line);
    let r = capture(cmd, b"", 64 * 1024, Some(deadline)).expect("run /bin/sh");
    (r.code, String::from_utf8_lossy(&r.output).into_owned())
}

fn shell() {
    if !attached() {
        return;
    }
    const TO: &str = "/data/foreign-test";
    let _ = fs::remove_dir_all(TO);
    // Everything that can be is copied, and what is left out is told: then the status is 1.
    let v = volume("SORAEXT4");
    let (code, out) = sh(&format!(
        "mkdir -p {TO}/data; cd {v}; cp data/big.bin data/empty {TO}/data
         cp -r a many links encrypted 'Important Documents' readme.txt {TO}"
    ));
    check_eq!(code, 1, "{out}");
    let mut left: Vec<&str> = out.lines().collect();
    left.sort_unstable();
    let folder = "a link to a directory, not copied";
    let want = [
        format!("cp: {v}/links/broken: no such file or directory"),
        format!("cp: {v}/links/folder: {folder}"),
        format!("cp: {v}/links/loop: a limit was reached"),
        format!("cp: {v}/links/self: {folder}"),
        String::from("cp: encrypted: not supported"),
    ];
    check_eq!(left, want);
    for (p, data) in tree() {
        holds(&join(TO, &p), Ok(&data));
    }
    for p in [
        "links/file",
        "links/caf\u{e9}.txt",
        "links/old",
        "links/long",
    ] {
        check!(fs::metadata(&join(TO, p)).is_ok_and(|m| m.is_file()), "{p}");
    }
    check!(!fs::exists(&join(TO, "links/self")));
    fs::remove_dir_all(TO).expect("clean up");
    // A file with a bad sector is told, and what comes before it is there; one that can be read
    // is copied with no message.
    let v = volume("SORAFAT16");
    let (code, out) = sh(&format!("cp -r {v}/data {TO}"));
    let copy = fs::read(&join(TO, "big.bin")).expect("the start of big.bin");
    let n = copy.len();
    let want = format!("cp: {v}/data/big.bin: I/O error; only its first {n} bytes were copied\n");
    check_eq!((code, &out), (1, &want));
    check!(n > 90_000 && copy == pattern(300_000)[..n], "{n} bytes");
    check!(fs::exists(&join(TO, "empty")));
    fs::remove_dir_all(TO).expect("clean up");

    // The programs that go down a tree do not follow the links to folders, which lead back up.
    let v = volume("SORAEXT4");
    let (code, out) = sh(&format!("cd {v}; find links; grep -rl name links"));
    check_eq!(code, 2, "a link leads nowhere: {out}");
    let all = "absolute broken caf\u{e9}.txt file folder long loop old self";
    let mut want: Vec<String> = vec![String::from("links")];
    want.extend(all.split(' ').map(|n| format!("links/{n}")));
    want.push(String::from("grep: links/broken: NOT_FOUND"));
    want.push(String::from("links/caf\u{e9}.txt"));
    want.push(String::from("grep: links/loop: LIMIT"));
    want.push(String::from("links/old"));
    check_eq!(out.lines().collect::<Vec<_>>(), want);
    let (code, out) = sh(&format!(
        "cd {v}; tar -cf {TO} links; echo $?; tar -tf {TO}"
    ));
    check_eq!(code, 0, "{out}");
    let stored = |n: &str| out.lines().any(|l| l == format!("links/{n}"));
    check!(
        stored("file") && stored("caf\u{e9}.txt") && stored("long"),
        "{out}"
    );
    check!(
        !stored("self") && !stored("folder") && !stored("self/"),
        "{out}"
    );
    check!(
        out.contains("links/self: a link to a directory; not stored\n"),
        "{out}"
    );
    fs::remove_file(TO).expect("clean up");
    // An archive of a damaged file has its size, and says what is missing, once.
    let v = volume("SORAFAT16");
    let (code, out) = sh(&format!("tar -cf {TO} -C {v} data; echo $?; tar -tvf {TO}"));
    check!(
        code == 0 && out.contains("300000") && out.contains("data/empty"),
        "{out}"
    );
    check_eq!(out.matches("data/big.bin: I/O error").count(), 1, "{out}");
    fs::remove_file(TO).expect("clean up");

    let (code, out) = sh(&format!("df; ls -l {v} {v}/links", v = volume("SORAEXT4")));
    check_eq!(code, 0, "{out}");
    for label in LABELS {
        let v = volume(label);
        check!(
            out.lines()
                .any(|l| l.ends_with(&format!("{v} (read-only)"))),
            "{v}: {out}"
        );
    }
    for want in ["d - many/", "l 22 folder@", "- 14 readme.txt"] {
        let mut w = want.split(' ');
        let (kind, size, name) = (w.next(), w.next(), w.next());
        let row = out.lines().map(|l| l.split_whitespace());
        // Kind and mode, owner, group, size, date, time, name.
        let hit = |mut l: core::str::SplitWhitespace| {
            let first = l.next().and_then(|m| m.get(..1));
            (first, l.nth(2), l.next_back()) == (kind, size, name)
        };
        check!(row.into_iter().any(hit), "{want}: {out}");
    }
}
