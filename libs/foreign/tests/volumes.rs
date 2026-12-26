//! Volumes made by other people's tools are read whole and right.

mod common;
use common::*;

use sora_foreign::{Error, Hint, Info, Kind, Options, Volume, identify};

#[test]
fn what_each_volume_says() {
    let info = |fs, label: &str, block, blocks| Info {
        fs,
        label: label.into(),
        block,
        blocks,
        dirty: false,
    };
    // The numbers are those of fsck.vfat, dumpe2fs and ntfsinfo.
    for (name, want, free) in [
        ("fat12", info("fat12", "SORAFAT12", 512, 2847), 2847 - 1033),
        (
            "fat12-4k",
            info("fat12", "SORAFAT4K", 4096, 1017),
            1017 - 402,
        ),
        ("fat16", info("fat16", "SORAFAT16", 2048, 8167), 8167 - 492),
        (
            "fat32",
            info("fat32", "SORAFAT32", 512, 68528),
            68528 - 1034,
        ),
        ("fat32-4k", info("fat32", "SORA32-4K", 4096, 990), 990 - 403),
        ("ext2", info("ext2", "SORAEXT2", 1024, 6144), 6144 - 4669),
        ("ext2-old", info("ext2", "SORAOLD", 1024, 2048), 2048 - 694),
        ("ext4", info("ext4", "SORAEXT4", 4096, 3072), 3072 - 2641),
        (
            "ext4-1k",
            info("ext4", "SORAEXT4K", 1024, 10240),
            10240 - 8096,
        ),
        (
            "ext4-groups",
            info("ext4", "SORAGROUPS", 1024, 12288),
            12288 - 2759,
        ),
        ("ntfs", info("ntfs", "SORANTFS", 4096, 3071), 1431),
    ] {
        let v = open(name);
        assert_eq!(*v.info(), want);
        assert_eq!(v.free_blocks(), Ok(free), "{name}");
    }
}

#[test]
fn every_file_is_there_and_right() {
    for (name, _) in IMAGES {
        let v = open(name);
        let found = walk(&v);
        for (path, data) in tree() {
            let got = found
                .get(&path)
                .unwrap_or_else(|| panic!("{name}: no {path}"));
            assert!(got.as_ref() == Some(&data), "{name}: {path}");
            let o = v.resolve(&split(&path)).unwrap();
            assert_eq!(o.modified, STAMP, "{name}: {path}");
        }
        // Nothing else but the folders and what the tests below know of.
        let mut known: Vec<String> = [
            "Important Documents",
            "data",
            "a",
            "a/b",
            "a/b/c",
            "a/b/c/d",
            "many",
        ]
        .map(String::from)
        .into();
        let own: &[&str] = match name {
            "ext2" | "ext4" => &[
                "lost+found",
                "fifo",
                "encrypted",
                "a/b/c/d/up",
                "data/holes.bin",
                "data/pieces.bin",
                "data/far.bin",
                "links",
                "links/file",
                "links/folder",
                "links/absolute",
                "links/loop",
                "links/self",
                "links/broken",
                "links/long",
                "links/café.txt",
                "links/old",
                "names",
                "names/café.txt",
                "names/new",
                "names/old",
                "names/two",
                "photos",
            ],
            "ext2-old" | "ext4-groups" => &["lost+found"],
            "ext4-1k" => &["lost+found", "data/pieces.bin"],
            "ntfs" => &[
                "frag.bin",
                "other.bin",
                "data/sparse.bin",
                "data/pieces.bin",
                "packed",
                "packed/mixed.bin",
                "packed/partly.bin",
                "names",
                "names/original.txt",
                "junction",
                "symlink",
                "compact.exe",
                "cloud here.txt",
                "cloud.txt",
                "offline.txt",
                "dedup.bin",
                "archived.dat",
                "Case.txt",
                "case.txt",
                "odd",
                "a long name, with a short one too.txt",
                "shrunk",
            ],
            _ => &["frag.bin"],
        };
        known.extend(own.iter().map(|p| p.to_string()));
        if name == "ntfs" {
            known.extend((1..31).map(|i| {
                format!("names/a rather long name, number {i:02}, to fill the record.txt")
            }));
            known.push("n".repeat(251) + ".txt");
            known.extend(
                (0..200)
                    .step_by(20)
                    .map(|i| format!("shrunk/kept{i:03}.txt")),
            );
        }
        if EXT.contains(&name) {
            known.extend((0..150).map(|i| format!("photos/photo{i:03}.jpg")));
        }
        // Names that cannot be shown as they are (`names_that_look_the_same`).
        let marked = found.keys().filter(|p| p.contains('~')).cloned();
        known.extend(marked);
        for path in tree().keys() {
            known.push(path.clone());
        }
        known.sort();
        assert_eq!(found.keys().cloned().collect::<Vec<_>>(), known, "{name}");
    }
}

#[test]
fn files_in_pieces() {
    for name in ["fat12", "fat12-4k", "fat16", "fat32", "ntfs"] {
        let v = open(name);
        assert!(read_path(&v, "frag.bin").unwrap() == fragmented(), "{name}");
    }
    // The places of these take five records of NTFS, and trees of one and two levels of ext4.
    for name in WITH_PIECES {
        let got = read_path(&open(name), "data/pieces.bin").unwrap();
        assert!(got == pieces(name), "{name}");
    }
    let mut holes = vec![0u8; 39 * 32768 + 16384];
    for i in 0..40 {
        holes[i * 32768..][..16384].fill(i as u8 + 1);
    }
    for name in EXT {
        let v = open(name);
        assert!(read_path(&v, "data/holes.bin").unwrap() == holes, "{name}");
        let far = v.resolve(&["data", "far.bin"]).unwrap();
        assert_eq!(far.size, (70 << 20) + 9);
        let mut buf = [1u8; 100];
        let at = (70 << 20) - 50;
        assert_eq!(v.read(&far, &mut Hint::default(), at, &mut buf), Ok(59));
        assert!(
            buf[..50] == [0; 50] && &buf[50..59] == b"far away\n",
            "{name}"
        );
        // The hole does not cost reads.
        v.source().read();
        assert_eq!(read_all(&v, &far, 1 << 20).unwrap().len(), (70 << 20) + 9);
        assert!(v.source().read() < 2 << 20, "{name}");
    }
}

#[test]
fn reading_anywhere() {
    let mut rng = Rng(1);
    for (name, _) in IMAGES {
        let v = open(name);
        let mut files = vec![("data/big.bin", pattern(300_000))];
        match name {
            "ext2" | "ext4" => {
                files.push(("data/holes.bin", read_path(&v, "data/holes.bin").unwrap()))
            }
            "ext2-old" | "ext4-1k" | "ext4-groups" => {}
            _ => files.push(("frag.bin", fragmented())),
        }
        if name == "ntfs" {
            files.push(("packed/mixed.bin", mixed()));
            files.push(("packed/partly.bin", partly()));
        }
        if WITH_PIECES.contains(&name) {
            files.push(("data/pieces.bin", pieces(name)));
        }
        // One hint for all of them: it may be another file's.
        let mut hint = Hint::default();
        for _ in 0..500 {
            let (path, data) = &files[rng.below(files.len())];
            let o = v.resolve(&split(path)).unwrap();
            let at = rng.below(data.len() + 10);
            let mut buf = vec![0x55u8; 1 + rng.below(100_000)];
            let n = v.read(&o, &mut hint, at as u64, &mut buf).unwrap();
            assert_eq!(
                n,
                buf.len().min(data.len().saturating_sub(at)),
                "{name}: {path} at {at}"
            );
            assert!(
                n == 0 || buf[..n] == data[at..at + n],
                "{name}: {path} at {at}"
            );
        }
    }
}

/// Reading on from where the last read ended does not go through the file again.
#[test]
fn reading_in_small_steps_is_cheap() {
    for (name, _) in IMAGES {
        let v = open(name);
        let file = v.resolve(&["data", "big.bin"]).unwrap();
        let whole = pattern(300_000);
        for step in [100usize, 700, 5000] {
            let (mut hint, mut at, mut buf) = (Hint::default(), 0, vec![0u8; step]);
            v.source().read();
            while at < whole.len() {
                let n = v.read(&file, &mut hint, at as u64, &mut buf).unwrap();
                assert!(n > 0 && buf[..n] == whole[at..at + n], "{name}");
                at += n;
            }
            // The data once, and a few numbers of the structures for each read (ext2 reads a
            // block of them).
            let reads = whole.len().div_ceil(step) as u64;
            let more = v.source().read() - whole.len() as u64;
            let each = if name.starts_with("ext2") {
                1200
            } else {
                5000 / step as u64 + 40
            };
            assert!(
                more / reads <= each,
                "{name} by {step}: {} bytes more",
                more / reads
            );
        }
    }
}

#[test]
fn listing_in_parts() {
    for (name, _) in IMAGES {
        let v = open(name);
        let dir = v.resolve(&["many"]).unwrap();
        let whole: Vec<String> = list(&v, &dir)
            .unwrap()
            .into_iter()
            .map(|e| e.name)
            .collect();
        assert_eq!(whole.len(), 300);
        for step in [1, 7, 299, 300, 301] {
            let (mut names, mut at) = (Vec::new(), 0);
            loop {
                let before = names.len();
                v.read_dir(&dir, at, &mut |e, next| {
                    assert!(next > at, "{name}");
                    names.push(e.name);
                    at = next;
                    names.len() < before + step
                })
                .unwrap();
                if names.len() == before {
                    break;
                }
            }
            assert_eq!(names, whole, "{name} by {step}");
        }
    }
}

/// Copying a folder asks about each file and then opens it, in the order they are listed: that
/// must not go through the whole folder for each.
#[test]
fn opening_what_was_listed_is_cheap() {
    for (name, _) in IMAGES {
        let v = open(name);
        let dir = v.resolve(&["many"]).unwrap();
        let names = list(&v, &dir).unwrap();
        v.source().read();
        for e in &names {
            v.lookup(&dir, &e.name).unwrap();
            v.lookup(&dir, &e.name).unwrap();
        }
        // In bytes; the folder has 9 KiB (FAT) to 36 KiB (NTFS).
        let each = v.source().read() / 600;
        assert!(each < 7000, "{name}: {each} bytes read for each");
        // In any other order they are found too.
        for e in names.iter().rev().step_by(7) {
            v.lookup(&dir, &e.name).unwrap();
        }
        assert_eq!(v.lookup(&dir, "file300.txt").err(), Some(Error::NotFound));
    }
}

#[test]
fn case_matters_only_on_ext() {
    for (name, _) in IMAGES {
        let v = open(name);
        let got = read_path(&v, "IMPORTANT DOCUMENTS/RELATÓRIO.TXT");
        match name.starts_with("ext") {
            true => assert_eq!(got, Err(Error::NotFound)),
            false => assert_eq!(got.unwrap(), "acentuação: ção\n".as_bytes(), "{name}"),
        }
    }
    // Linux tools leave names on NTFS that differ only in case: the exact one wins, wherever
    // the last search ended.
    let v = open("ntfs");
    for _ in 0..2 {
        assert_eq!(read_path(&v, "Case.txt").unwrap(), b"upper\n");
        assert_eq!(read_path(&v, "case.txt").unwrap(), b"lower\n");
        assert!(read_path(&v, "CASE.TXT").is_ok());
    }
}

#[test]
fn paths() {
    for (name, _) in IMAGES {
        let v = open(name);
        let kind = |p: &str| v.resolve(&split(p)).map(|o| o.kind);
        assert_eq!(kind(""), Ok(Kind::Dir));
        assert_eq!(kind("/./a//b/../b/c/"), Ok(Kind::Dir));
        assert_eq!(
            kind("../../../readme.txt"),
            Ok(Kind::File),
            "{name}: there is nothing above"
        );
        assert_eq!(kind("nothing"), Err(Error::NotFound));
        assert_eq!(kind("readme.txt/x"), Err(Error::NotDir));
        assert_eq!(kind(&"a/../".repeat(3000)), Err(Error::Loop));
        let (file, dir) = (
            v.resolve(&["readme.txt"]).unwrap(),
            v.resolve(&["a"]).unwrap(),
        );
        assert_eq!(
            v.read(&dir, &mut Hint::default(), 0, &mut [0; 9]),
            Err(Error::IsDir)
        );
        assert_eq!(v.read_dir(&file, 0, &mut |_, _| true), Err(Error::NotDir));
        assert_eq!(
            v.read(&file, &mut Hint::default(), u64::MAX, &mut [0; 9]),
            Ok(0)
        );
    }
}

/// What the files of folder `dir` hold, by the name each is listed with.
fn contents(v: &Volume<Disk>, dir: &str) -> Vec<(String, Vec<u8>)> {
    let folder = v.resolve(&split(dir)).unwrap();
    let files = list(v, &folder).unwrap().into_iter();
    files
        .filter(|e| e.kind == Kind::File)
        .map(|e| {
            let data = read_path(v, &format!("{dir}/{}", e.name)).unwrap();
            (e.name, data)
        })
        .collect()
}

/// Files whose names would come out equal are told apart: a program that copies the folder must
/// not lose one of them.
#[test]
fn names_that_look_the_same() {
    let ends = [&b"one\n"[..], b"two\n"];
    for name in EXT {
        let v = open(name);
        let mut files = contents(&v, "names");
        files.sort_by(|a, b| a.1.cmp(&b.1));
        let (names, data): (Vec<_>, Vec<_>) = files.into_iter().unzip();
        assert_eq!(
            data,
            [b"in Latin-1\n", &b"in UTF-8\n"[..], ends[0], ends[1]]
        );
        assert_eq!(names[1], "café.txt");
        assert!(names[0].starts_with("café~") && names[0].ends_with(".txt"));
        assert!(names[2].starts_with("nota\u{fffd}~") && names[2] != names[3]);
        // A link leads to the one it names.
        assert_eq!(read_path(&v, "names/new").unwrap(), data[1], "{name}");
        assert_eq!(read_path(&v, "names/old").unwrap(), data[0], "{name}");
        assert_eq!(read_path(&v, "names/two").unwrap(), data[3], "{name}");
        // Where nothing else reads the same, a name in Latin-1 is shown as it was meant.
        assert_eq!(contents(&v, "links")[0].0, "café.txt", "{name}");
    }
    let mut files = contents(&open("ntfs"), "odd");
    files.sort_by(|a, b| a.1.cmp(&b.1));
    let data: Vec<_> = files.iter().map(|f| &f.1[..]).collect();
    assert_eq!(data, [b"high\n", &b"low\n"[..], ends[0], ends[1]]);
    assert!(files[0].0.starts_with("half\u{fffd}~") && files[0].0 != files[1].0);
    assert!(files[2].0.starts_with("nota\u{fffd}~") && files[2].0 != files[3].0);
}

#[test]
fn links_stay_in_the_volume() {
    for name in EXT {
        let v = open(name);
        for p in [
            "links/file",
            "links/self/self/self/file",
            "links/folder/../readme.txt",
            "a/b/c/d/up",
        ] {
            assert_eq!(read_path(&v, p).unwrap(), b"a test volume\n", "{name}: {p}");
        }
        assert_eq!(
            read_path(&v, "links/folder/note.txt").unwrap(),
            b"hello from the test volume\n"
        );
        assert!(read_path(&v, "links/absolute").unwrap() == pattern(300_000));
        assert!(read_path(&v, "links/long").unwrap() == pattern(300_000));
        assert_eq!(read_path(&v, "links/café.txt").unwrap(), b"old name\n");
        assert_eq!(read_path(&v, "links/old").unwrap(), b"old name\n");
        for (p, why) in [
            ("links/loop", Error::Loop),
            ("links/broken", Error::NotFound),
            ("fifo", Error::Unsupported("not a regular file")),
        ] {
            assert_eq!(read_path(&v, p), Err(why), "{name}: {p}");
        }
        // Looked up by itself, or listed, a link is a link.
        let links = v.resolve(&["links"]).unwrap();
        assert_eq!(v.lookup(&links, "folder").unwrap().kind, Kind::Link);
        let listed = list(&v, &links).unwrap();
        assert_eq!(listed.iter().filter(|e| e.kind == Kind::Link).count(), 8);
    }
    assert_eq!(
        read_path(&open("ext4"), "encrypted"),
        Err(Error::Unsupported("an encrypted file"))
    );
    assert_eq!(read_path(&open("ext2"), "encrypted").unwrap(), b"locked\n");
}

/// The first `n` bytes of what does not compress.
fn noise(n: usize) -> impl Iterator<Item = u8> {
    let mut x = 12345u64;
    (0..n).map(move |_| {
        x = (x * 1_103_515_245 + 12345) & 0x7fff_ffff;
        (x >> 16) as u8
    })
}

/// What `make.sh` wrote into a folder that compresses.
fn mixed() -> Vec<u8> {
    let mut out = b"the same line again and again\n".repeat(2184);
    out.extend([0; 16]);
    out.extend(noise(65536));
    out.extend([0; 65536]);
    out.extend(b"the end\n");
    out
}

/// The same, a file of which only a part of the first unit compresses.
fn partly() -> Vec<u8> {
    let line = b"compresses well\n";
    let mut out = line.repeat(1280);
    out.extend(noise(20000));
    out.extend(line.repeat(1000));
    out
}

#[test]
fn ntfs_compressed_and_sparse() {
    let v = open("ntfs");
    let got = read_path(&v, "packed/mixed.bin").unwrap();
    assert_eq!(got.len(), mixed().len());
    assert!(got == mixed());
    assert!(read_path(&v, "packed/partly.bin").unwrap() == partly());
    let mut sparse = vec![0u8; 1 << 20];
    sparse.extend(b"after the hole\n");
    assert!(read_path(&v, "data/sparse.bin").unwrap() == sparse);
}

#[test]
fn ntfs_names() {
    let v = open("ntfs");
    let names = v.resolve(&["names"]).unwrap();
    let all = list(&v, &names).unwrap();
    assert_eq!(all.len(), 31);
    let first = v.lookup(&names, &all[0].name).unwrap();
    for e in &all {
        // One file, whose attributes no longer fit one record.
        let o = v.lookup(&names, &e.name).unwrap();
        assert_eq!((o.id, o.links), (first.id, 31));
        assert_eq!(read_all(&v, &o, 100).unwrap(), b"many names\n");
    }
    assert_eq!(
        read_path(&v, &format!("{}.txt", "n".repeat(251))).unwrap(),
        b"long\n"
    );
    // 124 characters of three bytes do not fit 255 bytes: the name is cut, and found by that.
    let root = list(&v, &v.root().unwrap()).unwrap();
    let japanese = root.iter().find(|e| e.name.starts_with("日本語")).unwrap();
    assert!(japanese.name.len() <= 255 && japanese.name.ends_with(".txt"));
    assert_eq!(read_path(&v, &japanese.name).unwrap(), b"japanese\n");
    // Neither the files of NTFS itself are listed nor the short name that Windows gives to a
    // file with a long one.
    assert!(
        root.iter()
            .all(|e| !e.name.starts_with('$') && !e.name.contains('~') || e == japanese)
    );
    let long = "a long name, with a short one too.txt";
    assert_eq!(read_path(&v, long).unwrap(), b"two names\n");
    assert_eq!(read_path(&v, "ALONGN~1.TXT"), Err(Error::NotFound));
}

#[test]
fn ntfs_data_kept_elsewhere() {
    let v = open("ntfs");
    let cloud = Error::Unsupported("a file kept in the cloud");
    for (path, want) in [
        ("cloud here.txt", Ok(b"kept on this disk too\n".to_vec())),
        ("cloud.txt", Err(cloud)),
        ("offline.txt", Err(cloud)),
        (
            "compact.exe",
            Err(Error::Unsupported("a file compressed by Windows (compact)")),
        ),
        ("dedup.bin", Err(Error::Unsupported("a deduplicated file"))),
        (
            "archived.dat",
            Err(Error::Unsupported("a file whose data is kept elsewhere")),
        ),
        ("symlink", Err(Error::Unsupported("a link of Windows"))),
        (
            "junction/big.bin",
            Err(Error::Unsupported("a link of Windows")),
        ),
    ] {
        assert_eq!(read_path(&v, path), want, "{path}");
    }
    let root = list(&v, &v.root().unwrap()).unwrap();
    let kind = |n: &str| root.iter().find(|e| e.name == n).unwrap().kind;
    assert_eq!([kind("junction"), kind("symlink")], [Kind::Link; 2]);
    assert_eq!([kind("cloud.txt"), kind("compact.exe")], [Kind::File; 2]);
}

/// What was deleted from a folder is still in the parts of its index that are not used.
#[test]
fn ntfs_folder_that_was_larger() {
    let mut files = contents(&open("ntfs"), "shrunk");
    files.sort();
    let want = (0..200).step_by(20).map(|i| format!("kept{i:03}.txt"));
    assert_eq!(
        files.into_iter().map(|f| f.0).collect::<Vec<_>>(),
        want.collect::<Vec<_>>()
    );
}

/// A bad sector costs what is in it, not the file.
#[test]
fn bad_sectors() {
    for (name, _) in IMAGES {
        let v = open(name);
        let big = v.resolve(&["data", "big.bin"]).unwrap();
        v.source().read();
        read_all(&v, &big, 300_000).unwrap();
        // One in the middle of the file's largest stretch.
        let (at, len) = *v
            .source()
            .reads
            .borrow()
            .iter()
            .max_by_key(|r| r.1)
            .unwrap();
        let mut disk = Disk::new(name);
        disk.bad = vec![(at + len as u64 / 2) / 512];
        let v = Volume::open(disk, Options::default()).unwrap();
        let big = v.resolve(&["data", "big.bin"]).unwrap();
        let (mut buf, mut hint) = (vec![0u8; 300_000], Hint::default());
        let got = v.read(&big, &mut hint, 0, &mut buf).unwrap();
        assert!(got > 100_000 && got < 300_000, "{name}: {got}");
        assert!(buf[..got] == pattern(300_000)[..got], "{name}");
        // The next read says why, and past the sector the file goes on.
        assert_eq!(
            v.read(&big, &mut hint, got as u64, &mut buf),
            Err(Error::Io),
            "{name}"
        );
        let mut lost = Vec::new();
        for i in 0..8 {
            let at = got + i * 512;
            match v.read(&big, &mut hint, at as u64, &mut buf[..512]) {
                Ok(n) => assert!(
                    n == 512 && buf[..512] == pattern(300_000)[at..at + 512],
                    "{name}"
                ),
                Err(e) => lost.push(e),
            }
        }
        assert_eq!(lost, [Error::Io], "{name}");
        let after = got + 4096;
        assert_eq!(
            v.read(&big, &mut hint, after as u64, &mut buf),
            Ok(300_000 - after),
            "{name}"
        );
        assert!(
            buf[..300_000 - after] == pattern(300_000)[after..],
            "{name}"
        );
    }
}

#[test]
fn a_damaged_part_of_a_folder_does_not_hide_the_rest() {
    for (name, _) in IMAGES {
        let v = open(name);
        let dir = v.resolve(&["many"]).unwrap();
        v.source().read();
        list(&v, &dir).unwrap();
        // The folder's own blocks, not the records of the files in it.
        let reads = v.source().reads.take();
        let own: Vec<u64> = reads
            .iter()
            .filter(|(at, n)| {
                let b = &v.source().bytes[*at as usize..*at as usize + n];
                *n >= 512
                    && !b.starts_with(b"FILE0\0")
                    && [&b"file1"[..], b"FILE1", b"f\0i\0l\0e\x001\0"]
                        .iter()
                        .any(|w| b.windows(w.len()).any(|x| x == *w))
            })
            .map(|r| r.0 / 512)
            .collect();
        assert!(own.len() >= 2, "{name}: {own:?}");
        let mut disk = Disk::new(name);
        disk.bad = vec![own[own.len() / 2]];
        let v = Volume::open(disk, Options::default()).unwrap();
        let dir = v.resolve(&["many"]).unwrap();
        let mut names = Vec::new();
        // In one go, and in parts: the error comes at the end either way.
        let error = v.read_dir(&dir, 0, &mut |e, _| {
            names.push(e.name);
            true
        });
        assert!(
            error.is_err() && names.len() > 20 && names.len() < 300,
            "{name}: {}",
            names.len()
        );
        let (mut again, mut at) = (Vec::new(), 0);
        let error = loop {
            let before = again.len();
            let r = v.read_dir(&dir, at, &mut |e, next| {
                again.push(e.name);
                at = next;
                again.len() < before + 10
            });
            if r.is_err() || again.len() == before {
                break r;
            }
        };
        assert!(error.is_err(), "{name}");
        // Those that came along with the error of the last part count too.
        assert_eq!(again, names, "{name}");
        for n in &names {
            v.lookup(&dir, n)
                .unwrap_or_else(|e| panic!("{name}: {n}: {e:?}"));
        }
        // Whether it exists cannot be told.
        assert!(
            !matches!(v.lookup(&dir, "nothing"), Ok(_) | Err(Error::NotFound)),
            "{name}"
        );
    }
}

#[test]
fn local_times_of_fat() {
    let disk = Disk::new("fat32");
    let v = Volume::open(disk, Options { tz_minutes: -180 }).unwrap();
    let o = v.resolve(&["readme.txt"]).unwrap();
    assert_eq!(o.modified, STAMP + 3 * 3600 * 1_000_000_000);
}

/// FAT32 keeps a count of its free clusters, which may be missing.
#[test]
fn free_space_of_fat32_is_counted_if_it_does_not_say() {
    let mut disk = Disk::new("fat32");
    disk.bytes[512 + 488..512 + 492].fill(0xff);
    let v = Volume::open(disk, Options::default()).unwrap();
    assert_eq!(v.free_blocks(), Ok(68528 - 1034));
}

#[test]
fn volumes_in_use() {
    // ext4 with a journal to replay; ext2 never unmounted, or with errors; FAT marked by Windows.
    for (name, at, value) in [
        ("ext4", 1024 + 96, 0x4u8),
        ("ext2", 1024 + 58, 0),
        ("ext2", 1024 + 58, 3),
        ("fat32", 65, 1),
    ] {
        let mut disk = Disk::new(name);
        without_sums(&mut disk.bytes);
        disk.bytes[at] = if value == 4 {
            disk.bytes[at] | 4
        } else {
            value
        };
        assert!(
            Volume::open(disk, Options::default()).unwrap().info().dirty,
            "{name}"
        );
    }
}

#[test]
fn other_disks_are_told_apart() {
    for (name, _) in IMAGES {
        assert_eq!(
            identify(&Disk::new(name)),
            (name.starts_with("ext")).then_some("a damaged ext")
        );
    }
    let disk = |at: usize, magic: &[u8]| {
        let mut d = Disk::of(vec![0; 1 << 20]);
        d.bytes[at..at + magic.len()].copy_from_slice(magic);
        d
    };
    for (at, magic, want) in [
        (3, &b"-FVE-FS-"[..], Some("bitlocker")),
        (3, b"EXFAT   ", Some("exfat")),
        (0, b"LUKS\xba\xbe\0\x02", Some("luks")),
        (0, b"\xfc\x4e\x2b\xa9\x01", Some("raid")),
        (4096, b"\xfc\x4e\x2b\xa9\x01", Some("raid")),
        (0x10040, b"_BHRfS_M", Some("btrfs")),
        (9, b"nothing", None),
    ] {
        let d = disk(at, magic);
        assert_eq!(identify(&d), want);
        assert_eq!(
            Volume::open(d, Options::default()).err(),
            Some(Error::Unknown)
        );
    }
    // A pendrive with BitLocker starts like one with FAT32.
    let mut d = Disk::new("fat32");
    d.bytes[424..440]
        .copy_from_slice(b"\x3b\xd6\x67\x49\x29\x2e\xd8\x4a\x83\x99\xf6\xa3\x39\xe3\xd0\x01");
    assert_eq!(identify(&d), Some("bitlocker"));
    assert_eq!(
        Volume::open(d, Options::default()).err(),
        Some(Error::Unknown)
    );
    // Features this crate does not know are not read as if they were not there.
    let mut d = Disk::new("ext4");
    without_sums(&mut d.bytes);
    d.bytes[1024 + 96 + 3] |= 0x40;
    let e = Volume::open(d, Options::default()).err();
    assert_eq!(
        e,
        Some(Error::Unsupported("ext4 with features unknown here"))
    );
    for n in [0, 1, 511, 512, 2047, 2048] {
        let d = Disk::of(vec![0; n]);
        assert_eq!(identify(&d), None);
        assert_eq!(
            Volume::open(d, Options::default()).err(),
            Some(Error::Unknown)
        );
    }
}

/// Where record `n` of the master file table is, and its attribute `ty`'s value.
fn ntfs_record(b: &[u8], n: usize, ty: u32) -> (usize, usize) {
    let u32_at = |at: usize| u32::from_le_bytes(b[at..at + 4].try_into().unwrap());
    let record = u32_at(48) as usize * 4096 + n * 1024;
    assert_eq!(&b[record..record + 4], b"FILE");
    let mut at = record + b[record + 20] as usize;
    while u32_at(at) != ty {
        at += u32_at(at + 4) as usize;
    }
    (record, at + b[at + 20] as usize)
}

#[test]
fn ntfs_in_use() {
    let dirty = |b: Vec<u8>| open_disk(Disk::of(b)).info().dirty;
    // Flagged by Windows for checking.
    let mut b = image("ntfs");
    let (_, value) = ntfs_record(&b, 3, 0x70);
    b[value + 10] |= 1;
    assert!(dirty(b));
    // Turned off, or hibernated: the journal has a user, and is not marked clean.
    let v = open("ntfs");
    let page = v.source().reads.take().into_iter().find(|r| {
        r.1 == 4096
            && v.source().bytes[r.0 as usize..][..4096]
                .iter()
                .all(|&b| b == 0xff)
    });
    let page = page.expect("the page of the journal").0 as usize;
    let write = |b: &mut [u8], page: usize, age: u8, users: u16, flags: u16| {
        let p = &mut b[page..][..4096];
        p.fill(0);
        p[..8].copy_from_slice(&[b'R', b'S', b'T', b'R', 30, 0, 9, 0]);
        p[24] = 48;
        p[48] = age;
        p[60..62].copy_from_slice(&users.to_le_bytes());
        p[62..64].copy_from_slice(&flags.to_le_bytes());
    };
    let (used, clean, none) = ((0, 0), (0, 2), (u16::MAX, 0));
    // The page that is newer counts, whichever of the two it is.
    for (first, second, want) in [
        ((5, used), None, true),
        ((5, clean), None, false),
        ((5, none), None, false),
        ((5, used), Some((6, clean)), false),
        ((5, clean), Some((6, used)), true),
        ((7, clean), Some((6, used)), false),
        ((7, used), Some((6, none)), true),
    ] {
        let mut b = image("ntfs");
        write(&mut b, page, first.0, first.1.0, first.1.1);
        if let Some((age, (users, flags))) = second {
            write(&mut b, page + 4096, age, users, flags);
        }
        assert_eq!(dirty(b), want, "{first:?} {second:?}");
    }
}

#[test]
fn ntfs_without_the_start_of_its_table() {
    let mut disk = Disk::new("ntfs");
    let (record, _) = ntfs_record(&disk.bytes, 0, 0x10);
    disk.bytes[record..record + 1024].fill(0);
    let v = Volume::open(disk, Options::default()).unwrap();
    assert!(read_path(&v, "data/big.bin").unwrap() == pattern(300_000));
}

/// A folder made to hold one of the folders above it.
#[test]
fn folders_inside_themselves_end() {
    let mut disk = Disk::new("ext2");
    // In the entry `d` of folder `c`, the inode number of `b`.
    let v = open("ext2");
    let id = |p: &str| (v.resolve(&split(p)).unwrap().id as u32).to_le_bytes();
    let entry = [&id("a/b/c/d")[..], &[244, 3, 1, 2, b'd']].concat();
    let at = disk
        .bytes
        .windows(entry.len())
        .position(|w| w[..4] == entry[..4] && w[6..] == entry[6..]);
    let at = at.expect("the entry");
    disk.bytes[at..at + 4].copy_from_slice(&id("a/b"));
    let v = Volume::open(disk, Options::default()).unwrap();
    assert!(v.resolve(&["a", "b", "c"]).is_ok());
    let inside = Some(Error::Corrupt("a folder inside itself"));
    assert_eq!(v.resolve(&["a", "b", "c", "d"]).err(), inside);
}
