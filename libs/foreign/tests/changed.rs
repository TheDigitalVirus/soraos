//! One thing changed in a volume made by other people's tools, and what must come of it: the
//! right data, or an error. Never zeros, old data or a part of a folder without a word.

mod common;
use common::*;

use sora_foreign::{Error, Hint, Kind, Options, Volume};

/// The number of `n` bytes at `at`.
fn get(b: &[u8], at: usize, n: usize) -> u64 {
    (0..n).rev().fold(0, |v, i| v << 8 | u64::from(b[at + i]))
}

fn put(b: &mut [u8], at: usize, n: usize, v: u64) {
    b[at..at + n].copy_from_slice(&v.to_le_bytes()[..n]);
}

/// The volume `b` with the numbers of `n` bytes at `at` changed to `v`, of each `(at, n, v)`.
/// One of ext4 is made one without checksums, which would tell of anything.
fn changed(b: &[u8], what: &[(usize, usize, u64)]) -> Volume<Disk> {
    let mut b = b.to_vec();
    without_sums(&mut b);
    for &(at, n, v) in what {
        put(&mut b, at, n, v);
    }
    open_disk(Disk::of(b))
}

fn id(b: &[u8], path: &str) -> u64 {
    let v = open_disk(Disk::of(b.to_vec()));
    v.resolve(&split(path)).unwrap().id
}

fn names(v: &Volume<Disk>, dir: &str) -> Vec<String> {
    let dir = v.resolve(&split(dir)).unwrap();
    let mut names = Vec::new();
    let _ = v.read_dir(&dir, 0, &mut |e, _| {
        names.push(e.name);
        true
    });
    names
}

fn list_error(v: &Volume<Disk>, dir: &str) -> Option<Error> {
    list(v, &v.resolve(&split(dir)).unwrap()).err()
}

const BIG: &str = "data/big.bin";

// ---- NTFS

/// Where record `n` of the master file table is.
fn record(b: &[u8], n: u64) -> usize {
    let at = get(b, 48, 8) as usize * 4096 + n as usize * 1024;
    assert_eq!((&b[at..at + 4], get(b, at + 44, 4)), (&b"FILE"[..], n));
    at
}

fn record_of(b: &[u8], path: &str) -> usize {
    record(b, id(b, path) & 0xffff_ffff_ffff)
}

/// Where the first attribute `ty` of the record at `record` is.
fn attribute(b: &[u8], record: usize, ty: u64) -> usize {
    let mut at = record + get(b, record + 20, 2) as usize;
    while get(b, at, 4) != ty {
        assert_ne!(get(b, at, 4), 0xffff_ffff, "no attribute {ty:x}");
        at += get(b, at + 4, 4) as usize;
    }
    at
}

/// Takes an attribute out of a record.
fn remove(b: &mut [u8], record: usize, ty: u64) {
    // The last two bytes of its sectors are kept after a number that stands in for them.
    let kept = record + get(b, record + 4, 2) as usize + 2;
    let swap = |b: &mut [u8]| {
        for (k, end) in [510, 511, 1022, 1023].into_iter().enumerate() {
            b.swap(kept + k, record + end);
        }
    };
    swap(b);
    let at = attribute(b, record, ty);
    b.copy_within(at + get(b, at + 4, 4) as usize..record + 1024, at);
    swap(b);
}

const NAME: u64 = 0x30;
const DATA: u64 = 0x80;

/// Where the entry for `name` in the index of the folder `dir` is.
fn entry_of(b: &[u8], dir: &str, name: &str) -> usize {
    let folder = id(b, dir) & 0xffff_ffff_ffff;
    let text: Vec<u8> = name.encode_utf16().flat_map(u16::to_le_bytes).collect();
    let is_one = |at: &usize| {
        get(b, at + 16, 6) == folder
            && get(b, at + 10, 2) as usize == 66 + text.len()
            && b[at + 16 + 66..].starts_with(&text)
    };
    // There may be old ones in the unused part of a node.
    let used = |at: &usize| {
        let v = changed(b, &[(at + 16 + 66, 1, u64::from(b'#'))]);
        list_error(&v, dir).is_some() || names(&v, dir).iter().any(|n| n.starts_with('#'))
    };
    let mut all = (0..b.len() - 512).step_by(8).filter(is_one);
    all.find(used).unwrap()
}

/// The records of a deleted file are used again: a name left behind must not give another file.
#[test]
fn ntfs_names_of_deleted_files() {
    let b = image("ntfs");
    let r = record_of(&b, BIG);
    let (uses, flags) = (get(&b, r + 16, 2), get(&b, r + 22, 2));
    for change in [(r + 16, 2, uses + 1), (r + 22, 2, flags & !1)] {
        let v = changed(&b, &[change]);
        let deleted = Error::Corrupt("a name of a deleted file");
        assert_eq!(read_path(&v, BIG), Err(deleted));
        assert!(names(&v, "data").contains(&"big.bin".into()), "it is there");
    }
}

/// A file that was made larger but not written yet has old data of others after its valid part.
#[test]
fn ntfs_what_was_not_written_is_zeros() {
    let b = image("ntfs");
    let a = attribute(&b, record_of(&b, BIG), DATA);
    assert_eq!([get(&b, a + 48, 8), get(&b, a + 56, 8)], [300_000; 2]);
    let mut want = pattern(300_000);
    want[100_001..].fill(0);
    let v = changed(&b, &[(a + 56, 8, 100_001)]);
    assert!(read_path(&v, BIG).unwrap() == want);
}

#[test]
fn ntfs_data_in_a_form_it_does_not_read() {
    let b = image("ntfs");
    let a = attribute(&b, record_of(&b, BIG), DATA);
    for (flags, why) in [
        (0x4000, "an encrypted file"),
        (0x0002, "a file with an unknown compression"),
    ] {
        let v = changed(&b, &[(a + 12, 2, flags)]);
        assert_eq!(read_path(&v, BIG), Err(Error::Unsupported(why)));
        assert!(names(&v, "data").contains(&"big.bin".into()));
    }
    // A unit of 32 clusters, twice what Windows makes.
    let a = attribute(&b, record_of(&b, "packed/mixed.bin"), DATA);
    assert_eq!(b[a + 34], 4);
    let v = changed(&b, &[(a + 34, 1, 5)]);
    let unknown = Error::Unsupported("a file with an unknown compression");
    assert_eq!(read_path(&v, "packed/mixed.bin"), Err(unknown));
}

/// The numbers at the start of a volume: with one that cannot be, it is not opened.
#[test]
fn ntfs_boot_sectors_that_make_no_sense() {
    let b = image("ntfs");
    let wrong = Some(Error::Corrupt("the boot sector of NTFS"));
    let open = |at: usize, n: usize, v: u64| {
        let mut b = b.clone();
        put(&mut b, at, n, v);
        Volume::open(Disk::of(b), Options::default()).err()
    };
    // Bytes per sector, sectors per cluster, and clusters (or minus the power of two) per record.
    for sector in [0, 128, 8192] {
        assert_eq!(open(11, 2, sector), wrong, "{sector}");
    }
    for cluster in [0, 3, 0xf0] {
        assert_eq!(open(13, 1, cluster), wrong, "{cluster:x}");
    }
    // Clusters of 64 KiB are 128 sectors, not a power of two; but this volume has others.
    let table = Some(Error::Corrupt("the master file table"));
    assert_eq!(open(13, 1, 0x80), table);
    for record in [0, 3, 32, 0xf8, 0xef] {
        assert_eq!(open(64, 1, record), wrong, "{record:x}");
    }
}

/// The table of records has an end: the last one of it is a file like the others.
#[test]
fn ntfs_the_last_record() {
    let b = image("ntfs");
    let number = id(&b, "readme.txt") & 0xffff_ffff_ffff;
    let table = attribute(&b, record(&b, 0), DATA);
    let ends = |n: u64| changed(&b, &[(table + 48, 8, n * 1024), (table + 56, 8, n * 1024)]);
    let last = read_path(&ends(number + 1), "readme.txt");
    assert_eq!(last.unwrap(), b"a test volume\n");
    let none = Err(Error::Corrupt("a file without a record"));
    assert_eq!(read_path(&ends(number), "readme.txt"), none);
}

/// Attributes go by their type, and each has a length.
#[test]
fn ntfs_attributes_that_make_no_sense() {
    let b = image("ntfs");
    let r = record_of(&b, "readme.txt");
    let (data, name) = (attribute(&b, r, DATA), attribute(&b, r, 0x30));
    for change in [
        (data, 4, DATA + 1),
        (data, 4, 0x20),
        (data, 4, 0),
        (name + 4, 4, 0),
        (name + 4, 4, 16),
    ] {
        let got = read_path(&changed(&b, &[change]), "readme.txt");
        assert_eq!(got, Err(Error::Corrupt("the attributes of a file")));
    }
}

/// Only half of a record can be read: there is no file in that. And without the map of the
/// clusters it cannot be told how many are free.
#[test]
fn ntfs_bad_sectors_in_structures() {
    let b = image("ntfs");
    let with_bad = |at: usize| {
        let mut disk = Disk::of(b.clone());
        disk.bad = vec![at as u64 / 512];
        open_disk(disk)
    };
    let v = with_bad(record_of(&b, "readme.txt") + 512);
    assert_eq!(read_path(&v, "readme.txt"), Err(Error::Io));
    assert!(names(&v, "").contains(&"readme.txt".into()));
    const MAP: u64 = 6;
    let runs = attribute(&b, record(&b, MAP), DATA);
    let runs = runs + get(&b, runs + 32, 2) as usize;
    let (n, m) = (b[runs] as usize & 15, b[runs] as usize >> 4);
    let map = get(&b, runs + 1 + n, m) as usize * 4096;
    assert_eq!(with_bad(map).free_blocks(), Err(Error::Io));
    // Nor how it was turned off without the journal, but that is no reason to say so.
    const LOG: u64 = 2;
    let v = with_bad(record(&b, LOG));
    assert!(!v.info().dirty && read_path(&v, BIG).is_ok());
}

/// OneDrive may have only the start of a file here: what is not would read as zeros.
#[test]
fn ntfs_cloud_file_partly_here() {
    let b = image("ntfs");
    let r = record_of(&b, "offline.txt");
    let info = attribute(&b, r, 0x10);
    let flags = info + get(&b, info + 20, 2) as usize + 32;
    let offline = 0x1000;
    assert!(get(&b, flags, 4) & offline != 0);
    let here = (flags, 4, get(&b, flags, 4) & !offline);
    let v = changed(&b, &[here]);
    assert_eq!(read_path(&v, "offline.txt").unwrap(), [0; 5000]);
    let a = attribute(&b, r, DATA);
    let v = changed(&b, &[here, (a + 56, 8, 100)]);
    let cloud = Error::Unsupported("a file kept in the cloud");
    assert_eq!(read_path(&v, "offline.txt"), Err(cloud));
}

/// The parts of a list of clusters that takes several records: the right ones, in order.
#[test]
fn ntfs_file_of_several_records() {
    const PIECES: &str = "data/pieces.bin";
    let b = image("ntfs");
    let r = record_of(&b, PIECES);
    let number = get(&b, r + 44, 4);
    let list = attribute(&b, r, 0x20);
    // The entries of its attribute list (type, length, first cluster, record, attribute), which
    // is in a cluster of its own.
    assert_eq!(b[list + 8], 1);
    let runs = list + get(&b, list + 32, 2) as usize;
    let (n, m) = (b[runs] as usize & 15, b[runs] as usize >> 4);
    let mut at = get(&b, runs + 1 + n, m) as usize * 4096;
    let end = at + get(&b, list + 48, 8) as usize;
    let mut parts = Vec::new();
    while at < end {
        // The other one, with a name, is not what the file holds.
        if get(&b, at, 4) == DATA && b[at + 6] == 0 {
            parts.push(at);
        }
        at += get(&b, at + 4, 2) as usize;
    }
    assert_eq!(parts.len(), 5);
    let third = record(&b, get(&b, parts[2] + 16, 6));
    let a = attribute(&b, third, DATA);
    let (uses, first, last) = (
        get(&b, third + 16, 2),
        get(&b, a + 16, 8),
        get(&b, a + 24, 8),
    );
    assert_eq!(get(&b, third + 32, 6), number);
    for (what, change) in [
        ("it belongs to another file", (third + 32, 6, number + 1)),
        ("it was used again", (third + 16, 2, uses + 1)),
        ("it starts later", (a + 16, 8, first + 1)),
        ("it starts earlier", (a + 16, 8, first - 1)),
        ("it ends elsewhere", (a + 24, 8, last - 1)),
        ("it is not there", (parts[2] + 24, 2, 77)),
        (
            "it is there twice",
            (parts[3] + 16, 6, get(&b, parts[2] + 16, 6)),
        ),
        ("the list does not go on", (parts[2] + 4, 2, 0)),
    ] {
        let got = read_path(&changed(&b, &[change]), PIECES);
        assert!(matches!(got, Err(Error::Corrupt(_))), "{what}");
    }
}

/// The parts of a folder's index are found by a map of those in use: one that is too short, or
/// parts that are gone, must not look like a smaller folder.
#[test]
fn ntfs_index_that_does_not_fit_its_map() {
    let b = image("ntfs");
    let r = record_of(&b, "many");
    let map = attribute(&b, r, 0xb0);
    assert_eq!(get(&b, map + 16, 4), 8);
    let v = changed(&b, &[(map + 16, 4, 1)]);
    let damaged = Some(Error::Corrupt("the index of a folder"));
    assert_eq!(list_error(&v, "many"), damaged);
    let n = names(&v, "many").len();
    assert!(n > 50 && n < 300, "{n}");
    // As if there were a quadrillion of them; and fewer than there are, or none.
    let size = attribute(&b, r, 0xa0) + 48;
    let v = changed(&b, &[(size, 8, 1 << 62)]);
    assert_eq!(
        (names(&v, "many").len(), list_error(&v, "many")),
        (300, Some(ODD))
    );
    assert_eq!(get(&b, size, 8), 12 * 4096);
    // A bit for one more than there are.
    let bits = map + get(&b, map + 20, 2) as usize;
    assert_eq!(get(&b, bits, 8), 0xfff);
    let v = changed(&b, &[(bits, 8, 0x1fff)]);
    assert_eq!(list_error(&v, "many"), damaged);
    for parts in [0, 1, 4, 8, 11] {
        let v = changed(&b, &[(size, 8, parts * 4096), (size + 8, 8, parts * 4096)]);
        assert_eq!(list_error(&v, "many"), damaged, "{parts}");
    }
    // Parts of a size that there is not.
    let root = attribute(&b, r, 0x90);
    let root = root + get(&b, root + 20, 2) as usize;
    assert_eq!(get(&b, root + 8, 4), 4096);
    for size in [0, 256, 5000, 1 << 17] {
        let v = changed(&b, &[(root + 8, 4, size)]);
        assert_eq!(list_error(&v, "many"), damaged, "{size}");
    }
    // Without the parts at all, or their map.
    for ty in [0xa0, 0xb0] {
        let mut b = b.clone();
        remove(&mut b, r, ty);
        assert_eq!(
            list_error(&open_disk(Disk::of(b)), "many"),
            damaged,
            "{ty:x}"
        );
    }
}

/// Bytes that a compressed file lost, in a sector or in the list of its clusters, are an error.
#[test]
fn ntfs_compressed_file_with_a_hole_of_damage() {
    const MIXED: &str = "packed/mixed.bin";
    let v = open("ntfs");
    let whole = read_path(&v, MIXED).unwrap();
    // The first unit (64 KiB) is packed in one cluster, the second is stored as it is.
    let file = v.resolve(&split(MIXED)).unwrap();
    let read = |v: &Volume<Disk>, at: u64| {
        let mut buf = vec![0x55u8; 65536];
        let n = v.read(&file, &mut Hint::default(), at, &mut buf)?;
        Ok::<_, Error>(buf[..n].to_vec())
    };
    for unit in [0, 65536] {
        v.source().reads.take();
        read(&v, unit as u64).unwrap();
        let (at, _) = v.source().reads.take()[0];
        let mut disk = Disk::new("ntfs");
        disk.bad = vec![at / 512];
        let damaged = open_disk(disk);
        assert_eq!(read(&damaged, unit as u64), Err(Error::Io));
        // The other unit is as good as before.
        let other = 65536 - unit;
        assert!(read(&damaged, other as u64).unwrap() == whole[other..other + 65536]);
        // All of it: up to the damage, if that is not at the start.
        let mut buf = vec![0u8; whole.len()];
        let got = damaged.read(&file, &mut Hint::default(), 0, &mut buf);
        assert_eq!(got, if unit == 0 { Err(Error::Io) } else { Ok(unit) });
    }
}

/// Copies of the sizes and times of files are in their folder, but nobody keeps them up to date.
#[test]
fn ntfs_folder_with_old_sizes() {
    let b = image("ntfs");
    let folder = id(&b, "many") & 0xffff_ffff_ffff;
    let parts = (0..b.len()).step_by(4096);
    let parts = parts.filter(|&at| b[at..].starts_with(b"INDX"));
    // An entry has the folder at the start of its key, then the times and two sizes, and the
    // name 66 bytes on. The last two bytes of a sector are not its own.
    let keys = parts.flat_map(|at| (at..at + 4000).step_by(8));
    let is_key = |k: &usize| get(&b, *k, 6) == folder && b[*k + 66..].starts_with(b"f\0i\0");
    let keys: Vec<usize> = keys.filter(is_key).collect();
    let fields = keys.iter().flat_map(|k| (k + 8..k + 56).step_by(8));
    let changes: Vec<_> = fields
        .filter(|f| f % 512 <= 502)
        .map(|f| (f, 8, 0))
        .collect();
    assert!(changes.len() > 300 * 5, "{}", changes.len());
    let v = changed(&b, &changes);
    let all = list(&v, &v.resolve(&["many"]).unwrap()).unwrap();
    assert_eq!(all.len(), 300);
    for e in all {
        assert_eq!((e.size, e.modified), (9, STAMP), "{}", e.name);
    }
}

/// Every file has data, if only of no bytes.
#[test]
fn ntfs_file_without_data() {
    let mut b = image("ntfs");
    let r = record_of(&b, "readme.txt");
    remove(&mut b, r, DATA);
    let v = open_disk(Disk::of(b));
    let gone = Error::Corrupt("a file without data");
    assert_eq!(read_path(&v, "readme.txt"), Err(gone));
    assert!(names(&v, "").contains(&"readme.txt".into()));
}

/// The parts of an index refer to each other, and each entry to its folder.
#[test]
fn ntfs_index_with_a_part_of_another() {
    let b = image("ntfs");
    let damaged = Some(Error::Corrupt("the index of a folder"));
    let folder = id(&b, "many") & 0xffff_ffff_ffff;
    let map = attribute(&b, record(&b, folder), 0xb0);
    let bits = map + get(&b, map + 20, 2) as usize;
    let used = get(&b, bits, 1);
    let v = changed(&b, &[(bits, 1, used & (used - 1))]);
    let n = names(&v, "many").len();
    assert!(n > 100 && n < 300, "{n}");
    assert_eq!(list_error(&v, "many"), damaged);
    // The first entry of one of them, with its folder where the key starts.
    let at = (0..b.len() / 4096)
        .map(|i| i * 4096)
        .find(|&at| {
            let entry = at + 24 + get(&b, (at + 24).min(b.len() - 4), 4) as usize;
            b[at..].starts_with(b"INDX") && get(&b, entry + 16, 6) == folder
        })
        .unwrap();
    let entry = at + 24 + get(&b, at + 24, 4) as usize;
    // Nor with an entry shorter than what is in it, without a name, or that says that it is
    // the last when it is not.
    for change in [
        (entry + 16, 6, folder + 1),
        (entry + 8, 2, 24),
        (entry + 16 + 64, 1, 0),
        (entry + 12, 2, 2),
    ] {
        let v = changed(&b, &[change]);
        let n = names(&v, "many").len();
        assert!(n > 100 && n < 300, "{n}");
        assert_eq!(list_error(&v, "many"), damaged, "{change:?}");
    }
}

/// Each part of an index knows which one it is and where its entries start, and each entry how
/// long it is: if one of these is wrong, names may be left out.
#[test]
fn ntfs_index_that_leaves_names_out() {
    let b = image("ntfs");
    let damaged = Some(Error::Corrupt("the index of a folder"));
    let r = record_of(&b, "many");
    // The clusters of its parts, `21 0c` and where they start: a cluster later, or so far back
    // that the first is another folder's.
    let runs = attribute(&b, r, 0xa0);
    let runs = runs + get(&b, runs + 32, 2) as usize;
    assert_eq!(get(&b, runs, 2), 0x0c21);
    let first = get(&b, runs + 2, 2);
    for start in [first + 1, first - 1] {
        let v = changed(&b, &[(runs + 2, 2, start)]);
        assert!(names(&v, "many").len() < 300);
        assert!(list_error(&v, "many").is_some(), "{start}");
    }
    // Its second entry in the place of the first, in a part and in the record of a folder.
    let part = first as usize * 4096 + 24;
    let root = attribute(&b, record_of(&b, "odd"), 0x90);
    let root = root + get(&b, root + 20, 2) as usize + 16;
    for (header, start, dir) in [(part, 0x28, "many"), (root, 16, "odd")] {
        assert_eq!(get(&b, header, 4), start);
        let entry = header + start as usize;
        let len = get(&b, entry + 8, 2);
        let all = names(&open("ntfs"), dir).len();
        // Or one entry that goes over the next, which may only do what it is as long as.
        let both = len + get(&b, entry + len as usize + 8, 2);
        for change in [(header, 4, start + len), (entry + 8, 2, both)] {
            let v = changed(&b, &[change]);
            assert!(names(&v, dir).len() < all, "{dir}");
            assert_eq!(list_error(&v, dir), damaged, "{dir}: {change:?}");
        }
        // One that says that it has a shorter name, that it is of the file system, or of another
        // folder: the others are there.
        for change in [(entry + 16 + 64, 1, 2), (entry, 6, 5), (entry + 16, 6, 5)] {
            let v = changed(&b, &[change]);
            assert_eq!(names(&v, dir).len(), all - 1, "{dir}: {change:?}");
            assert_eq!(list_error(&v, dir), damaged, "{dir}: {change:?}");
        }
    }
    // The root has files of the file system, whose names start so, and only it.
    let own = u64::from(b'$');
    let root = attribute(&b, record_of(&b, ""), 0xa0);
    let root = root + get(&b, root + 32, 2) as usize;
    let part = get(&b, root + 2, 2) as usize * 4096;
    let name: Vec<u8> = "data".encode_utf16().flat_map(u16::to_le_bytes).collect();
    let data = b[part..].windows(8).position(|w| w == name).unwrap() + part - 66 - 16;
    let odd = attribute(&b, record_of(&b, "odd"), 0x90);
    let odd = odd + get(&b, odd + 20, 2) as usize + 32;
    for (changes, dir) in [
        (vec![(data, 6, 5)], ""),
        (vec![(odd, 6, 5), (odd + 16 + 66, 2, own)], "odd"),
    ] {
        assert_eq!(list_error(&changed(&b, &changes), dir), damaged, "{dir}");
    }
    let v = changed(&b, &[(data, 6, 5), (data + 16 + 66, 2, own)]);
    assert_eq!(names(&v, "").len(), names(&open("ntfs"), "").len() - 1);
    assert_eq!(list_error(&v, ""), None);
}

/// Windows formats a volume with 24 bytes of nothing before the first entry of the root folder, and
/// the driver of Linux leaves them in others.
#[test]
fn ntfs_index_with_room_at_its_start() {
    let mut b = image("ntfs");
    let root = attribute(&b, record_of(&b, ""), 0xa0);
    let root = root + get(&b, root + 32, 2) as usize;
    let part = get(&b, root + 2, 2) as usize * 4096;
    assert_eq!(b[part..part + 4], *b"INDX");
    let header = part + 24;
    let (start, end, room) = (
        get(&b, header, 4),
        get(&b, header + 4, 4),
        get(&b, header + 8, 4),
    );
    assert!(start == 0x28 && end + 24 <= room, "{end:#x} of {room:#x}");
    // The last two bytes of its sectors are kept after a number that stands in for them.
    let swap = |b: &mut [u8]| {
        for i in 0..8 {
            for k in 0..2 {
                b.swap(part + 40 + 2 + 2 * i + k, part + 512 * i + 510 + k);
            }
        }
    };
    swap(&mut b);
    let (from, to) = (header + start as usize, header + end as usize);
    b.copy_within(from..to, from + 24);
    b[from..from + 24].fill(0);
    put(&mut b, header, 4, start + 24);
    put(&mut b, header + 4, 4, end + 24);
    let mut odd = b.clone();
    odd[from + 9] = 1;
    // Before that place there are no entries.
    let mut early = b.clone();
    put(&mut early, header, 4, 0x20);
    swap(&mut b);
    let v = open_disk(Disk::of(b));
    assert_eq!(names(&v, ""), names(&open("ntfs"), ""));
    assert_eq!(list_error(&v, ""), None);
    for mut b in [odd, early] {
        swap(&mut b);
        let v = open_disk(Disk::of(b));
        let why = Error::Corrupt("the index of a folder");
        assert_eq!(list_error(&v, ""), Some(why));
    }
}

const OTHER: Error = Error::Corrupt("a name that does not fit its file");

/// A file with a long name may have a second, short one, which is not shown: only if the file
/// says so too, or one bit of a folder would hide it.
#[test]
fn ntfs_second_names() {
    const DOS: u64 = 2;
    let long = "a long name, with a short one too.txt";
    let mut b = image("ntfs");
    let r = record_of(&b, long);
    let has = |v: &Volume<Disk>, dir: &str, name: &str| names(v, dir).contains(&name.into());
    let v = open("ntfs");
    assert!(has(&v, "", long) && !has(&v, "", "ALONGN~1.TXT"));
    assert_eq!(read_path(&v, long).unwrap(), b"two names\n");
    let hidden = v.resolve(&["ALONGN~1.TXT"]).err();
    assert_eq!(hidden, Some(Error::NotFound));
    // It may have a space: Windows keeps those of a long name that is one of 8.3 but for them.
    let short: Vec<u8> = "ALONGN~1.TXT"
        .encode_utf16()
        .flat_map(u16::to_le_bytes)
        .collect();
    let all = 0..b.len() - short.len();
    let places: Vec<usize> = all.filter(|&at| b[at..].starts_with(&short)).collect();
    assert!(places.len() >= 2, "in the folder and in the file");
    for at in places {
        b[at + 4] = b' ';
    }
    let v = open_disk(Disk::of(b.clone()));
    assert!(has(&v, "", long) && !has(&v, "", "AL NGN~1.TXT"));
    assert_eq!(list_error(&v, ""), None);
    // One that only the folder has, that the file calls something else, or whose file cannot be
    // read.
    let kind = entry_of(&b, "", "AL NGN~1.TXT") + 16 + 65;
    assert_eq!(b[kind], DOS as u8);
    let v = changed(&b, &[(kind + 1, 1, u64::from(b'B'))]);
    assert!(has(&v, "", "BL NGN~1.TXT") && has(&v, "", long));
    assert_eq!(list_error(&v, ""), Some(OTHER));
    // Or that the file has in another folder.
    let own = |at: &usize| b[at + 65] == DOS as u8 && b[at + 66..].starts_with(b"A\0L\0 \0");
    let own = (r..r + 1024 - 90).find(own).unwrap();
    assert_eq!(get(&b, own, 6), id(&b, "") & 0xffff_ffff_ffff);
    let v = changed(&b, &[(own, 8, id(&b, "data"))]);
    assert!(has(&v, "", "AL NGN~1.TXT") && has(&v, "", long));
    assert_eq!(list_error(&v, ""), Some(OTHER));
    let mut disk = Disk::of(b.clone());
    disk.bad = vec![r as u64 / 512];
    let v = open_disk(disk);
    assert!(has(&v, "", long) && !has(&v, "", "AL NGN~1.TXT"));
    assert_eq!(list_error(&v, ""), Some(Error::Io));
    // Any other name that says that it is one.
    for (dir, name) in [
        ("", "data"),
        ("", "readme.txt"),
        ("", "Important Documents"),
        ("", long),
        ("odd", "nota\u{1}.txt"),
        ("data", "empty"),
        ("many", "file000.txt"),
        ("many", "file250.txt"),
        (
            "names",
            "a rather long name, number 07, to fill the record.txt",
        ),
    ] {
        let at = entry_of(&b, dir, name);
        let v = changed(&b, &[(at + 16 + 65, 1, DOS)]);
        let all = names(&open_disk(Disk::of(b.clone())), dir);
        assert_eq!(names(&v, dir), all, "{dir}/{name}");
        assert_eq!(list_error(&v, dir), Some(OTHER), "{dir}/{name}");
        if dir != "odd" {
            let path = format!("{dir}/{name}");
            assert!(v.resolve(&split(&path)).is_ok(), "{path}");
        }
    }
}

/// A file has its names in its record too: a number changed in a folder leads to another, which
/// does not have this one.
#[test]
fn ntfs_names_that_lead_to_other_files() {
    let b = image("ntfs");
    let to = |name: &str, other: &str| changed(&b, &[(entry_of(&b, "", name), 8, id(&b, other))]);
    let v = to("readme.txt", "Important Documents/note.txt");
    let note = b"hello from the test volume\n".to_vec();
    assert_eq!(read_on(&v, "readme.txt"), (note, Some(OTHER)));
    let v = to("readme.txt", "a/b/c/d/deep.txt");
    assert_eq!(read_on(&v, "readme.txt").1, Some(OTHER));
    // The name alone is not enough: here it is the same, but in another folder.
    let deep = "a/b/c/d/deep.txt";
    let own = attribute(&b, record_of(&b, "Important Documents/note.txt"), NAME);
    let own = own + get(&b, own + 20, 2) as usize + 66;
    let text = |s: &str| -> Vec<u8> { s.encode_utf16().flat_map(u16::to_le_bytes).collect() };
    let mut twins = b.clone();
    assert!(twins[own..].starts_with(&text("note.txt")));
    twins[own..own + 8].copy_from_slice(&text("deep"));
    let entry = entry_of(&b, "a/b/c/d", "deep.txt");
    let v = changed(
        &twins,
        &[(entry, 8, id(&b, "Important Documents/note.txt"))],
    );
    let note = b"hello from the test volume\n".to_vec();
    assert_eq!(read_on(&v, deep), (note, Some(OTHER)));
    // Nor is one whose names cannot be read: this one says that its is longer than there is.
    let name = attribute(&b, record_of(&b, "readme.txt"), NAME);
    let name = name + get(&b, name + 20, 2) as usize;
    assert_eq!(b[name + 64], 10, "letters");
    let v = changed(&b, &[(name + 64, 1, 200)]);
    assert_eq!(
        read_on(&v, "readme.txt"),
        (b"a test volume\n".to_vec(), Some(OTHER))
    );
    // A folder, and what is in it.
    let v = to("data", "a");
    assert_eq!(
        (names(&v, "data"), list_error(&v, "data")),
        (vec!["b".into()], Some(OTHER))
    );
    let doubt = Error::Corrupt("a folder on the way to this one");
    assert_eq!(
        read_on(&v, "data/b/c/d/deep.txt"),
        (b"deep\n".to_vec(), Some(doubt))
    );
    // One whose record the listing looks at says so there.
    let empty = entry_of(&b, "data", "empty");
    let v = changed(&b, &[(empty, 8, id(&b, "readme.txt"))]);
    assert_eq!(list_error(&v, "data"), Some(OTHER));
    // Each of the many names of one file is its own.
    let v = open("ntfs");
    for name in names(&v, "names") {
        let (data, end) = read_on(&v, &format!("names/{name}"));
        assert_eq!((&data[..], end), (&b"many names\n"[..], None), "{name}");
    }
}

const ODD: Error = Error::Corrupt("the size of a file, or how it is stored");

/// The size of what is in the record goes with the room for it, which is a multiple of 8 bytes.
#[test]
fn ntfs_small_file_of_another_size() {
    let b = image("ntfs");
    let a = attribute(&b, record_of(&b, "readme.txt"), DATA);
    assert_eq!([b[a + 8], b[a + 16], b[a + 4], b[a + 20]], [0, 14, 40, 24]);
    let with = |n: u64| read_on(&changed(&b, &[(a + 16, 1, n)]), "readme.txt");
    let text = b"a test volume\n";
    for (n, end) in [
        (14, None),
        (6, Some(ODD)),
        (8, Some(ODD)),
        (0, Some(ODD)),
        (16, None),
    ] {
        let (got, e) = with(n);
        assert_eq!((got.len() as u64, e), (n, end), "{n}");
        assert!(got.iter().zip(text).all(|(a, b)| a == b));
    }
    // Where it starts.
    for start in [16, 23, 25, 32] {
        let v = changed(&b, &[(a + 20, 1, start)]);
        let end = v
            .resolve(&["readme.txt"])
            .map(|_| read_on(&v, "readme.txt").1);
        assert!(matches!(end, Ok(Some(ODD)) | Err(_)), "{start}: {end:?}");
    }
}

/// A file has clusters for all its size, though what is after its valid part was not written: past
/// them it is not zeros. Nor is it smaller than that part.
#[test]
fn ntfs_file_larger_than_its_clusters() {
    let b = image("ntfs");
    let ends = Some(Error::Corrupt("a file ends before its size"));
    for (path, clusters) in [
        (BIG, 74),
        ("packed/mixed.bin", 64),
        ("data/sparse.bin", 257),
    ] {
        let a = attribute(&b, record_of(&b, path), DATA);
        assert_eq!(get(&b, a + 24, 8) + 1, clusters, "{path}");
        let (size, all) = (get(&b, a + 48, 8), clusters * 4096);
        let whole = read_path(&open("ntfs"), path).unwrap();
        for (n, end) in [(all, None), (all + 1, ends), (size + (1 << 40), ends)] {
            let (got, e) = read_on(&changed(&b, &[(a + 48, 8, n)]), path);
            assert_eq!((got.len() as u64, e), (all, end), "{path}: {n}");
            let (data, rest) = got.split_at(whole.len());
            assert!(data == whole && rest.iter().all(|&b| b == 0), "{path}: {n}");
        }
        for n in [size - 1, 5000, 0] {
            let (got, end) = read_on(&changed(&b, &[(a + 48, 8, n)]), path);
            assert!(got == whole[..n as usize], "{path}: {n}");
            assert_eq!(end, Some(ODD), "{path}: {n}");
        }
    }
}

/// Its record says whether it is a file or a folder, and has what goes with that: data or an
/// index. What the folder above says is a copy.
#[test]
fn ntfs_files_and_folders() {
    let b = image("ntfs");
    let index = Error::Corrupt("the index of a folder");
    let flags = |path: &str| record_of(&b, path) + 22;
    for (path, now, why) in [
        ("readme.txt", 3, index),
        ("data/empty", 3, index),
        ("data", 1, Error::Corrupt("a file without data")),
    ] {
        assert_eq!(get(&b, flags(path), 2), 4 - now, "{path}");
        let v = changed(&b, &[(flags(path), 2, now)]);
        assert_eq!(v.resolve(&split(path)).err(), Some(why), "{path}");
    }
    // The listing looks at the record of an empty file.
    let v = changed(&b, &[(flags("data/empty"), 2, 3)]);
    assert_eq!(list_error(&v, "data"), Some(index));
    let kind = |v: &Volume<Disk>, dir: &str, name: &str| {
        let all = list(v, &v.resolve(&split(dir)).unwrap()).unwrap();
        all.into_iter().find(|e| e.name == name).unwrap().kind
    };
    let at = entry_of(&b, "data", "big.bin") + 16 + 59;
    let v = changed(&b, &[(at, 1, 0x10)]);
    assert_eq!(kind(&v, "data", "big.bin"), Kind::File);
    let at = entry_of(&b, "", "data") + 16;
    assert_eq!(b[at + 59], 0x10);
    assert_eq!(
        kind(&changed(&b, &[(at + 59, 1, 0)]), "", "data"),
        Kind::Dir
    );
    // A folder has no size, also where only the one above can tell.
    let mut disk = Disk::of(b.clone());
    disk.bad = vec![flags("data") as u64 / 512];
    put(&mut disk.bytes, at + 48, 8, 5000);
    let v = open_disk(disk);
    let mut found = None;
    let _ = v.read_dir(&v.root().unwrap(), 0, &mut |e, _| {
        if e.name == "data" {
            found = Some((e.kind, e.size));
        }
        true
    });
    assert_eq!(found, Some((Kind::Dir, 0)));
}

/// What says that the data is not in the file, or not as it is, is there twice.
#[test]
fn ntfs_refused_files_do_not_open_by_damage() {
    let b = image("ntfs");
    let attributes = |path: &str| {
        let a = attribute(&b, record_of(&b, path), 0x10);
        a + get(&b, a + 20, 2) as usize + 32
    };
    // The attribute that says where it is, as one that this crate does not know.
    for path in ["compact.exe", "cloud.txt", "dedup.bin", "archived.dat"] {
        let reparse = attribute(&b, record_of(&b, path), 0xc0);
        assert_eq!(get(&b, attributes(path), 4) & 0x400, 0x400, "{path}");
        let v = changed(&b, &[(reparse, 1, 0xd0)]);
        let (got, end) = read_on(&v, path);
        assert_eq!((got.len(), end), (5000, Some(ODD)), "{path}");
        assert_eq!(list_error(&v, ""), Some(ODD), "{path}");
    }
    // An encrypted file, whose data is not said to be; an empty one has none, nor has a folder.
    for (path, end) in [("readme.txt", Some(ODD)), ("data/empty", None)] {
        let v = changed(&b, &[(attributes(path) + 1, 1, 0x40)]);
        assert_eq!(read_on(&v, path).1, end, "{path}");
    }
    let v = changed(&b, &[(attributes("data") + 1, 1, 0x40)]);
    assert_eq!(list_error(&v, "data"), None);
    // Without these attributes, or with a part of them only, nobody knows.
    let a = attribute(&b, record_of(&b, "readme.txt"), 0x10);
    for change in [
        (a + 9, 1, 1),
        (a + 16, 4, 0),
        (a + 16, 4, 24),
        (a + 20, 2, 16),
    ] {
        let end = read_on(&changed(&b, &[change]), "readme.txt").1;
        assert_eq!(end, Some(ODD), "{change:?}");
    }
}

/// What says how the data is stored, lost.
#[test]
fn ntfs_data_in_another_form() {
    let b = image("ntfs");
    // Compressed: read as it is, it would be noise. In one that takes all its clusters, or that
    // says that it has holes, it does not matter.
    let a = attribute(&b, record_of(&b, "packed/mixed.bin"), DATA);
    assert_eq!(get(&b, a + 12, 2), 1);
    let v = changed(&b, &[(a + 12, 2, 0)]);
    let (got, end) = read_on(&v, "packed/mixed.bin");
    let right = read_path(&open("ntfs"), "packed/mixed.bin").unwrap();
    assert!(got.len() == right.len() && got != right);
    assert_eq!(end, Some(ODD));
    let a = attribute(&b, record_of(&b, "data/sparse.bin"), DATA);
    assert_eq!(get(&b, a + 12, 2), 0x8000);
    let v = changed(&b, &[(a + 12, 2, 0)]);
    assert_eq!(read_on(&v, "data/sparse.bin").1, Some(ODD));
    // Nor is one with holes compressed for that: such a file has whole units.
    assert_eq!(b[a + 34], 4);
    let v = changed(&b, &[(a + 12, 2, 0x8001)]);
    let ends = Some(Error::Corrupt("a file ends before its size"));
    assert_eq!(read_on(&v, "data/sparse.bin").1, ends);
    // The second stream of a file without its name: which of the two is the data?
    let r = record_of(&b, "readme.txt");
    let first = attribute(&b, r, DATA);
    let second = first + get(&b, first + 4, 4) as usize;
    assert_eq!((get(&b, second, 4), b[second + 9]), (DATA, 15));
    let v = changed(&b, &[(second + 9, 1, 0)]);
    assert_eq!(
        read_on(&v, "readme.txt"),
        (b"a test volume\n".to_vec(), Some(ODD))
    );
}

/// What says how much memory something takes is not taken at its word.
#[test]
fn ntfs_list_without_an_end() {
    let b = image("ntfs");
    let list = attribute(&b, record_of(&b, "data/pieces.bin"), 0x20);
    let v = changed(&b, &[(list + 48, 8, 1 << 40)]);
    let large = Error::Corrupt("a structure of NTFS is too large");
    assert_eq!(read_path(&v, "data/pieces.bin"), Err(large));
    // One that says that it is shorter than what is written of it.
    let size = get(&b, list + 48, 8);
    let v = changed(&b, &[(list + 48, 8, size - 32)]);
    let damaged = Error::Corrupt("the list of a file's attributes");
    assert_eq!(read_path(&v, "data/pieces.bin"), Err(damaged));
}

/// The records from 16 to 23 are not the file system's own, though Windows does not use them.
#[test]
fn ntfs_file_in_a_low_record() {
    let mut b = image("ntfs");
    let reference = id(&b, "readme.txt");
    let (number, low) = (reference & 0xffff_ffff_ffff, 16);
    let from = record(&b, number);
    let to = from - (number - low) as usize * 1024;
    b.copy_within(from..from + 1024, to);
    put(&mut b, to + 44, 4, low);
    // The entries of the root folder that name it, those no longer used too: the reference, and
    // the name 82 bytes on.
    let name: Vec<u8> = "readme.txt"
        .encode_utf16()
        .flat_map(u16::to_le_bytes)
        .collect();
    for at in 0..b.len() - 82 - name.len() {
        if b[at..at + 8] == reference.to_le_bytes() && b[at + 82..].starts_with(&name) {
            put(&mut b, at, 6, low);
        }
    }
    assert_eq!(id(&b, "readme.txt") & 0xffff_ffff_ffff, low);
    let v = open_disk(Disk::of(b));
    assert!(names(&v, "").contains(&"readme.txt".into()));
    assert_eq!(read_path(&v, "readme.txt").unwrap(), b"a test volume\n");
}

/// Clusters of more than 64 KiB are counted in powers of two, which small ones may be too.
#[test]
fn ntfs_sizes_as_powers_of_two() {
    let b = image("ntfs");
    assert_eq!(b[13], 8);
    let v = changed(&b, &[(13, 1, 0xfd)]);
    assert_eq!(v.info(), open("ntfs").info());
    assert!(read_path(&v, BIG).unwrap() == pattern(300_000));
}

// ---- ext

/// Where the first group descriptor is, and inode `number`, of a volume with one group.
fn inode(b: &[u8], number: u64) -> (usize, usize) {
    let block = 1024usize << get(b, 1024 + 24, 4);
    let descriptor = (1024 / block + 1) * block;
    assert!(number <= get(b, 1024 + 40, 4));
    let table = get(b, descriptor + 8, 4) as usize * block;
    let size = get(b, 1024 + 88, 2) as usize;
    (descriptor, table + (number as usize - 1) * size)
}

const FEATURES: usize = 1024 + 96;
const TREE: Error = Error::Corrupt("the block tree of a file");

/// The numbers at the start of a volume: with one that cannot be, it is not ext.
#[test]
fn ext_superblocks_that_make_no_sense() {
    let mut b = image("ext4");
    without_sums(&mut b);
    let open = |at: usize, n: usize, v: u64| {
        let mut b = b.clone();
        put(&mut b, 1024 + at, n, v);
        Volume::open(Disk::of(b), Options::default()).err()
    };
    for (what, at, n, v) in [
        ("blocks", 4, 4, 0),
        ("the first block", 20, 4, 2),
        ("the size of a block", 24, 4, 7),
        ("inodes per group", 40, 4, 0),
        ("the size of an inode", 88, 2, 0),
        ("the size of an inode", 88, 2, 200),
        ("the size of an inode", 88, 2, 8192),
    ] {
        assert_eq!(open(at, n, v), Some(Error::Unknown), "{what}: {v}");
    }
    // Blocks of 64 KiB are the largest; so many of them do not fit here.
    let larger = "a volume larger than its partition (part of a RAID?)";
    assert_eq!(open(24, 4, 6), Some(Error::Unsupported(larger)));
}

/// Each group has as many inodes as the others, and a descriptor as long as theirs: with another
/// number a file would be the one in the same place of another group.
#[test]
fn ext_numbers_that_do_not_fit_each_other() {
    const WIDE: u64 = 0x80;
    let start = Some(Error::Corrupt("the start of an ext volume"));
    let refused = |b: &[u8], what: &[(usize, usize, u64)]| {
        let mut b = b.to_vec();
        for &(at, n, v) in what {
            put(&mut b, 1024 + at, n, v);
        }
        Volume::open(Disk::of(b), Options::default()).err()
    };
    let b = image("ext4-groups");
    let [inodes, blocks, per_group] = [0, 4, 40].map(|at| get(&b, 1024 + at, 4));
    let features = get(&b, FEATURES, 4);
    assert_eq!((inodes, blocks, per_group), (6 * 88, 12288, 88));
    assert_eq!((get(&b, 1024 + 32, 4), get(&b, 1024 + 254, 2)), (2048, 64));
    assert_eq!(features & WIDE, WIDE);
    for what in [
        (0, 4, inodes + 1),
        (0, 4, inodes - 88),
        (4, 4, blocks - 2047),
        (32, 4, 4096),
        (40, 4, 80),
        (40, 4, 176),
        (96, 4, features & !WIDE),
        (254, 2, 0),
        (254, 2, 32),
        (254, 2, 96),
        (254, 2, 2048),
    ] {
        assert_eq!(refused(&b, &[what]), start, "{what:?}");
    }
    assert_eq!(refused(&b, &[(32, 4, 0)]), Some(Error::Unknown));
    let large = Error::Unsupported("ext4 with large group descriptors");
    for size in [128, 256, 512, 1024] {
        assert_eq!(refused(&b, &[(254, 2, size)]), Some(large), "{size}");
    }
    // The last group may have fewer blocks: one is enough.
    for blocks in [12287, 5 * 2048 + 2] {
        assert_eq!(refused(&b, &[(4, 4, blocks)]), None, "{blocks}");
    }
    // Where descriptors have 32 bytes, the volume may say so.
    let b = image("ext2");
    assert_eq!(get(&b, FEATURES, 4) & WIDE, 0);
    for (size, why) in [
        (0, None),
        (32, None),
        (33, start),
        (64, start),
        (128, start),
    ] {
        assert_eq!(refused(&b, &[(254, 2, size)]), why, "{size}");
    }
    let wide = (96, 4, get(&b, FEATURES, 4) | WIDE);
    assert_eq!(refused(&b, &[wide]), start);
    // The oldest had no such number, and may have anything there. But with only the number of its
    // revision changed, a new one is still read as what it is.
    let b = image("ext2-old");
    assert_eq!(refused(&b, &[(254, 2, 64)]), None);
    assert_eq!(get(&b, 1024 + 88, 2), 128);
    let v = changed(&b, &[(1024 + 88, 2, 0)]); // nor this one, of an inode's bytes
    assert_eq!(read_path(&v, "many/file299.txt").unwrap(), b"file 299\n");
    let old = changed(&image("ext4-groups"), &[(1024 + 76, 4, 0)]);
    assert_eq!(read_path(&old, "many/file200.txt").unwrap(), b"file 200\n");
    let mut b = image("ext4-1k");
    without_sums(&mut b);
    assert_eq!(get(&b, 1024 + 88, 2), 256, "larger inodes than the oldest");
    let old = changed(&b, &[(1024 + 76, 4, 0)]);
    assert_eq!(read_path(&old, "many/file299.txt").unwrap(), b"file 299\n");
}

/// They have the same signature; what makes an ext3 of an ext2 is the journal.
#[test]
fn ext3_is_an_ext2_with_a_journal() {
    let b = image("ext2");
    let features = get(&b, 1024 + 92, 4);
    assert_eq!(features & 4, 0);
    let v = changed(&b, &[(1024 + 92, 4, features | 4)]);
    assert_eq!((open("ext2").info().fs, v.info().fs), ("ext2", "ext3"));
}

/// The last inode is one like the others, and there are none after it.
#[test]
fn ext_the_last_inode() {
    let b = image("ext4");
    let number = id(&b, "many/file299.txt");
    let with = |inodes| changed(&b, &[(1024, 4, inodes), (1024 + 40, 4, inodes)]);
    let v = with(number);
    assert_eq!(read_path(&v, "many/file299.txt").unwrap(), b"file 299\n");
    let v = with(number - 1);
    let none = Err(Error::Corrupt("an inode that does not exist"));
    assert_eq!(read_path(&v, "many/file299.txt"), none);
}

/// The first block is not of the file system, and may have a boot loader: a number of 0 is no
/// block, not that one.
#[test]
fn ext_boot_code_is_not_data() {
    for name in ["ext2", "ext2-old", "ext4"] {
        let mut b = image(name);
        let want = walk(&open(name));
        b[..1024].fill(0x5a);
        assert!(walk(&open_disk(Disk::of(b))) == want, "{name}");
    }
}

/// The upper halves of the numbers of large volumes: ignored, they would lead to other blocks.
#[test]
fn ext_numbers_of_large_volumes() {
    let b = image("ext4");
    let (descriptor, i) = inode(&b, id(&b, BIG));
    assert!(get(&b, FEATURES, 4) & 0x80 != 0 && get(&b, i + 40, 2) == 0xf30a);
    // The table of inodes, and the first extent of a file.
    assert_eq!(
        changed(&b, &[(descriptor + 40, 4, 1)]).root().err(),
        Some(Error::Io)
    );
    let v = changed(&b, &[(i + 40 + 12 + 6, 2, 1)]);
    assert_eq!(read_path(&v, BIG), Err(TREE));
    // The size of a file: what is past its blocks is a hole.
    for name in EXT {
        let b = image(name);
        let (_, i) = inode(&b, id(&b, BIG));
        let v = changed(&b, &[(i + 108, 4, 1)]);
        let file = v.resolve(&split(BIG)).unwrap();
        assert_eq!(file.size, (1 << 32) + 300_000, "{name}");
        let mut buf = [1u8; 100];
        let end = v.read(&file, &mut Hint::default(), file.size - 60, &mut buf);
        assert_eq!((end, &buf[..60]), (Ok(60), &[0; 60][..]), "{name}");
        // Of a folder that field was something else, before there were such large ones.
        let (_, i) = inode(&b, id(&b, "many"));
        let v = changed(&b, &[(i + 108, 4, 1)]);
        assert_eq!(names(&v, "many").len(), 300, "{name}");
        assert_eq!(list_error(&v, "many"), None, "{name}");
        let features = get(&b, FEATURES, 4) | 0x4000;
        let v = changed(&b, &[(i + 108, 4, 1), (FEATURES, 4, features)]);
        let large = Some(Error::Corrupt("a folder larger than its volume"));
        assert_eq!(
            (names(&v, "many").len(), list_error(&v, "many")),
            (300, large)
        );
    }
}

#[test]
fn ext_data_in_a_form_it_does_not_read() {
    let b = image("ext4");
    let (_, i) = inode(&b, id(&b, BIG));
    let flags = get(&b, i + 32, 4) | 0x1000_0000;
    let v = changed(&b, &[(i + 32, 4, flags)]);
    let inside = Error::Unsupported("a file kept in its inode");
    assert_eq!(read_path(&v, BIG), Err(inside));
    for (feature, why) in [
        (0x1, "ext2 with compression"),
        (0x8, "the journal of another ext volume"),
        (0x10, "ext4 with descriptors in groups (meta_bg)"),
    ] {
        let mut b = b.clone();
        without_sums(&mut b);
        b[FEATURES] |= feature;
        let e = Volume::open(Disk::of(b), Options::default()).err();
        assert_eq!(e, Some(Error::Unsupported(why)));
    }
}

/// ext4 has two more bits for the seconds, and nanoseconds.
#[test]
fn ext_times() {
    let b = image("ext4");
    let (_, i) = inode(&b, id(&b, BIG));
    let made = STAMP / 1_000_000_000 - 86400;
    let v = changed(
        &b,
        &[
            (i + 136, 4, 7 << 2 | 1),
            (i + 144, 4, made),
            (i + 148, 4, 0),
        ],
    );
    let o = v.resolve(&split(BIG)).unwrap();
    assert_eq!(o.modified, STAMP + (1 << 32) * 1_000_000_000 + 7);
    assert_eq!(o.created, made * 1_000_000_000);
    // An inode with room for the time it was made, but not for its nanoseconds.
    for (room, nanos) in [(24, 5), (20, 0)] {
        let what = [(i + 128, 2, room), (i + 144, 4, made), (i + 148, 4, 5 << 2)];
        let o = changed(&b, &what).resolve(&split(BIG)).unwrap();
        assert_eq!(o.created, made * 1_000_000_000 + nanos, "{room}");
    }
    // Before 1970: not known.
    let v = changed(&b, &[(i + 16, 4, 0xffff_0000), (i + 136, 4, 0)]);
    assert_eq!(v.resolve(&split(BIG)).unwrap().modified, 0);
}

/// Folders of ext do not shrink: a small one may be spread over a hundred megabytes, and its
/// last names must be found like the first.
#[test]
fn ext_folder_that_was_very_large() {
    const BLOCK: u64 = 4096;
    /// The most blocks of an extent; a larger number says that they were not written.
    const MOST: u64 = 32768;
    let mut b = image("ext4");
    without_sums(&mut b);
    let (_, i) = inode(&b, id(&b, "many"));
    // Three extents of a block each. The last goes far away, and the emptied blocks between, an
    // extent as large as there can be, are after the end of the image.
    let root = i + 40;
    assert_eq!([get(&b, root + 2, 2), get(&b, root + 6, 2)], [3, 0]);
    let third = root + 12 + 24;
    assert_eq!([get(&b, third, 4), get(&b, third + 4, 2)], [2, 1]);
    let mut disk = Disk::of(b);
    disk.filler = vec![0; BLOCK as usize];
    put(&mut disk.filler, 4, 2, BLOCK);
    disk.more = (4 << 30) - disk.bytes.len() as u64;
    let after = disk.bytes.len() as u64 / BLOCK;
    put(&mut disk.bytes, 1024 + 4, 4, 1 << 20);
    let inodes = get(&disk.bytes, 1024 + 40, 4);
    put(&mut disk.bytes, 1024, 4, 32 * inodes); // of so many groups
    put(&mut disk.bytes, i + 4, 4, (2 + MOST + 1) * BLOCK);
    put(&mut disk.bytes, root + 2, 2, 4);
    disk.bytes.copy_within(third..third + 12, third + 12);
    put(&mut disk.bytes, third + 12, 4, 2 + MOST);
    put(&mut disk.bytes, third + 4, 2, MOST);
    put(&mut disk.bytes, third + 6, 6, after << 16);
    let v = open_disk(disk);
    let want: Vec<String> = (0..300).map(|i| format!("file{i:03}.txt")).collect();
    let mut found = names(&v, "many");
    found.sort();
    assert!(found == want, "{} names", found.len());
    assert_eq!(list_error(&v, "many"), None);
    for i in [0, 299, 150] {
        let got = read_path(&v, &format!("many/file{i:03}.txt"));
        assert_eq!(got.unwrap(), format!("file {i:03}\n").as_bytes());
    }
}

/// It has no holes, and no blocks but those of its size: a part of it was lost.
#[test]
fn ext_folder_that_lost_a_part() {
    let damaged = Some(Error::Corrupt("the blocks of a folder"));
    for name in EXT {
        let b = image(name);
        let (_, i) = inode(&b, id(&b, "many"));
        let (size, block) = (get(&b, i + 4, 4), u64::from(open(name).info().block));
        // The number of its third block, or the extent of it, which was not written then.
        let third = match name {
            "ext2" => (i + 40 + 8, 4, 0),
            _ => (i + 40 + 12 + 24 + 4, 2, 32768 + 1),
        };
        for (what, change) in [("hole", third), ("size", (i + 4, 4, size - block))] {
            let v = changed(&b, &[change]);
            let n = names(&v, "many").len();
            assert!(n > 100 && n < 300, "{name}: {what}: {n}");
            assert_eq!(list_error(&v, "many"), damaged, "{name}: {what}");
        }
        // Of no size, with its blocks or without them.
        let blocks = [(i + 4, 4, 0), (i + 40, 8, 0), (i + 40 + 12, 4, 100)];
        for change in [&blocks[..1], &blocks[..]] {
            let v = changed(&b, change);
            let found = (names(&v, "many").len(), list_error(&v, "many"));
            assert_eq!(found.0, 0, "{name}");
            assert!(matches!(found.1, Some(Error::Corrupt(_))), "{name}");
        }
        // Its first entry is its own name for itself, with its number.
        let first = match name {
            "ext2" => get(&b, i + 40, 4),
            _ => get(&b, i + 40 + 12 + 8, 4),
        };
        let first = (first * block) as usize;
        assert_eq!(get(&b, first, 4), id(&b, "many"));
        for change in [(first, 4, 2), (first + 8, 1, u64::from(b'x'))] {
            let v = changed(&b, &[change]);
            assert_eq!(list_error(&v, "many"), damaged, "{name}");
        }
        // The one after `..` has no name, or its length goes past the block.
        let bad = Some(Error::Corrupt("an entry of a folder"));
        for (field, n, value) in [(6, 1, 0), (4, 2, 5000), (4, 2, 8), (4, 2, 13)] {
            let v = changed(&b, &[(first + 12 + field, n, value)]);
            assert_eq!(list_error(&v, "many"), bad, "{name}: {field}");
        }
    }
}

/// The stretches of blocks of a folder, or of a file without holes, do not run into each other.
#[test]
fn ext_extents_that_overlap() {
    let b = image("ext4");
    let (_, i) = inode(&b, id(&b, "many"));
    let second = i + 40 + 12 + 12;
    let third = second + 12;
    assert_eq!([get(&b, second, 4), get(&b, second + 4, 2)], [1, 1]);
    for change in [(second + 4, 2, 2), (third, 4, 1)] {
        let v = changed(&b, &[change]);
        assert_eq!(list_error(&v, "many"), Some(TREE), "{change:?}");
    }
}

/// Blocks that were given out for a file to grow are after its end. They are no more of it, but
/// have to make sense, and be fewer than the volume has.
#[test]
fn ext_blocks_kept_to_grow() {
    const NOT_WRITTEN: u64 = 32768;
    let b = image("ext4");
    let (_, i) = inode(&b, id(&b, BIG));
    let (root, count) = (i + 40, get(&b, i + 28, 4));
    let extent = |k: usize, first: u64, len: u64, at: u64| {
        let e = root + 12 + 12 * k;
        [(e, 4, first), (e + 4, 2, len), (e + 6, 6, at << 16)]
    };
    let with = |blocks: u64, more: &[[(usize, usize, u64); 3]]| {
        let entries = (root + 2, 2, 1 + more.len() as u64);
        let mut what = vec![entries, (i + 28, 4, count + blocks * 8)];
        what.extend(more.concat());
        let (got, end) = read_on(&changed(&b, &what), BIG);
        assert!(got == pattern(300_000));
        end
    };
    let kept = extent(1, 100, NOT_WRITTEN + 50, 10);
    assert_eq!(with(50, &[kept]), None);
    // Not counted, written, or of no length.
    let differs = Error::Corrupt("a file with more or fewer blocks than it says");
    assert_eq!(with(0, &[kept]), Some(differs));
    let size = Error::Corrupt("the size of a file");
    assert_eq!(with(50, &[extent(1, 100, 50, 10)]), Some(size));
    assert_eq!(with(0, &[extent(1, 100, 0, 10)]), Some(TREE));
    // The volume has 3072.
    let three = [1, 2, 3].map(|k| extent(k, k as u64 * 5000, NOT_WRITTEN + 2000, 10));
    assert_eq!(with(6000, &three), Some(TREE));
}

/// The number of blocks of an inode has an upper half where the volume says so.
#[test]
fn ext_files_of_many_blocks() {
    for (name, want) in [
        (
            "ext4",
            Some("a file with more or fewer blocks than it says"),
        ),
        ("ext2", None),
    ] {
        let b = image(name);
        let (_, i) = inode(&b, id(&b, BIG));
        let v = changed(&b, &[(i + 116, 2, 1)]);
        assert_eq!(read_on(&v, BIG).1, want.map(Error::Corrupt), "{name}");
    }
}

/// An inode says how many blocks its file has: those that are gone read as zeros, and somebody
/// who read all of it is told.
#[test]
fn ext_file_that_lost_a_block() {
    let lost = Some(Error::Corrupt(
        "a file with more or fewer blocks than it says",
    ));
    for name in ["ext2", "ext2-old", "ext4", "ext4-1k"] {
        let b = image(name);
        let (_, i) = inode(&b, id(&b, BIG));
        // The number of its sixth block; or the last block of its first extent.
        let (change, from, n) = match name.starts_with("ext2") {
            true => ((i + 40 + 20, 4, 0), 5 * 1024, 1024),
            false => {
                let len = i + 40 + 12 + 4;
                let blocks = get(&b, len, 2);
                let block = open(name).info().block as usize;
                assert_eq!(blocks as usize, 300_000usize.div_ceil(block));
                let from = (blocks as usize - 1) * block;
                ((len, 2, blocks - 1), from, 300_000 - from)
            }
        };
        let mut want = pattern(300_000);
        want[from..from + n].fill(0);
        let v = changed(&b, &[change]);
        let (got, end) = read_on(&v, BIG);
        assert!(got == want, "{name}: {}", got.len());
        // Where blocks are given out by the dozen their number says less.
        assert_eq!(end, lost.filter(|_| name != "ext4-1k"), "{name}");
        // Not somebody who read a part of it: that would take the whole tree.
        let file = v.resolve(&split(BIG)).unwrap();
        let (mut hint, mut buf) = (Hint::default(), [0u8; 1000]);
        assert_eq!(v.read(&file, &mut hint, 299_500, &mut buf), Ok(500));
        assert_eq!(v.read(&file, &mut hint, 300_000, &mut buf), Ok(0));
    }
}

/// A node of an extent tree that is damaged is an error for what it leads to: neither zeros nor
/// the data of other files.
#[test]
fn ext_damaged_trees() {
    const PIECES: &str = "data/pieces.bin";
    let b = image("ext4-1k");
    let whole = pieces("ext4-1k");
    let (_, i) = inode(&b, id(&b, PIECES));
    let entry = |node: usize, k: usize| node + 12 + 12 * k;
    let child = |node: usize, k: usize| get(&b, entry(node, k) + 4, 4) as usize * 1024;
    let root = i + 40;
    let middle = child(root, 0);
    let leaf = child(middle, 3);
    let depth = |node: usize| get(&b, node + 6, 2);
    assert_eq!([depth(root), depth(middle), depth(leaf)], [2, 1, 0]);
    let first = get(&b, leaf + 12, 4);
    assert_eq!(first, get(&b, entry(middle, 3), 4));
    let sixth = entry(leaf, 5);
    let at = get(&b, sixth, 4);
    for (what, (place, n, value)) in [
        ("the signature", (leaf, 2, 0xf30b)),
        ("no entries", (leaf + 2, 2, 0)),
        ("another depth", (leaf + 6, 2, 1)),
        (
            "it leads to itself",
            (entry(middle, 3) + 4, 4, middle as u64 / 1024),
        ),
        (
            "it leads to the root of the folder",
            (entry(middle, 3) + 4, 4, get(&b, inode(&b, 2).1 + 52, 4)),
        ),
        ("it leads to block 0", (entry(middle, 3) + 4, 4, 0)),
        (
            "it leads out of the volume",
            (entry(middle, 3) + 4, 4, 10240),
        ),
        ("it is for later blocks", (entry(middle, 3), 4, first + 1)),
        ("it starts later", (leaf + 12, 4, first + 1)),
        ("an extent without blocks", (sixth + 4, 2, 0)),
        ("an extent at block 0", (sixth + 8, 4, 0)),
        ("an extent out of the volume", (sixth + 8, 4, 10240)),
        ("one that ends out of the volume", (sixth + 6, 2, 1)),
        ("one that runs into the next", (sixth + 4, 2, 3)),
        ("one that runs into the one before", (sixth, 4, at - 2)),
        ("one in the place of a later one", (sixth, 4, at + 100)),
        ("one after all others", (sixth, 4, 5000)),
    ] {
        let (got, end) = read_on(&changed(&b, &[(place, n, value)]), PIECES);
        assert!(matches!(end, Some(TREE | Error::Io)), "{what}: {end:?}");
        assert!(got == whole[..got.len()], "{what}");
        // What is before it is as good as ever, but for the holes that may be damage too: the
        // one next to it, or all those below the same node.
        let others = value == 0 && place / 1024 == middle / 1024;
        let least = if others { 3 } else { first - 1 };
        assert!(got.len() as u64 >= least * 1024, "{what}: {}", got.len());
    }
    // The first entry of a node may lead to the node itself without anything else about it being
    // wrong: only the levels end this.
    let itself = (entry(middle, 0) + 4, 4, middle as u64 / 1024);
    let (got, end) = read_on(&changed(&b, &[itself]), PIECES);
    assert_eq!((got.len(), end), (0, Some(TREE)));
    // An extent may end where the next node starts, and be the last blocks of the volume.
    let last = entry(leaf, get(&b, leaf + 2, 2) as usize - 1);
    let next = get(&b, entry(middle, 4), 4);
    assert_eq!([get(&b, last, 4) + 2, get(&b, last + 4, 2)], [next, 1]);
    let what = [(last + 4, 2, 2), (sixth + 8, 4, 10239)];
    let (got, end) = read_on(&changed(&b, &what), PIECES);
    let same = |from: u64, to: u64| {
        let (from, to) = (from as usize * 1024, to as usize * 1024);
        got[from..to] == whole[from..to]
    };
    assert!(end.is_none() && got.len() == whole.len());
    assert!(same(0, at) && same(at + 1, next - 1) && same(next, whole.len() as u64 / 1024));
    assert!(got[at as usize * 1024..][..1024] == b[10239 * 1024..]);
    // The root of a tree; an empty one is of a file that is a hole.
    for (place, n, value) in [(root, 2, 0), (root + 6, 2, 6), (root + 2, 2, 0)] {
        let (got, end) = read_on(&changed(&b, &[(place, n, value)]), PIECES);
        assert_eq!((got.len(), end), (0, Some(TREE)));
    }
    let empty = [(root + 2, 2, 0), (root + 6, 2, 0)];
    let (got, end) = read_on(&changed(&b, &empty), PIECES);
    assert!(end.is_none() && got.len() == whole.len() && got.iter().all(|&b| b == 0));
}

/// ext4 has checksums of all its structures: whatever changes in one, it is an error, and as few
/// files as can be are lost to it.
#[test]
fn ext_checksums() {
    const PIECES: &str = "data/pieces.bin";
    for name in ["ext4", "ext4-1k"] {
        let clean = image(name);
        let block = open(name).info().block as usize;
        let with = |at: usize, bits: u8| {
            let mut b = clean.clone();
            b[at] ^= bits;
            Volume::open(Disk::of(b), Options::default())
        };
        let corrupt = |why: &'static str| Some(Error::Corrupt(why));
        // The time of the last check, of the superblock; and the inodes not used yet of a group.
        let start = corrupt("the start of an ext volume");
        assert_eq!(with(1024 + 64, 1).err(), start, "{name}");
        let (descriptor, folder) = inode(&clean, 2);
        let group = corrupt("the descriptor of a group");
        for at in [descriptor + 28, descriptor + 30] {
            assert_eq!(with(at, 1).unwrap().root().err(), group, "{name}");
        }
        // The owner of a file, its checksum, and what is after the fields known here.
        let (_, i) = inode(&clean, id(&clean, "readme.txt"));
        for at in [i + 2, i + 124, i + 130, i + 255] {
            let v = with(at, 0x80).unwrap();
            let e = corrupt("the inode of a file");
            assert_eq!(read_path(&v, "readme.txt").err(), e, "{name}");
            assert!(names(&v, "").contains(&"readme.txt".into()), "{name}");
            assert!(read_path(&v, BIG).unwrap() == pattern(300_000), "{name}");
        }
        // A block of a folder: the unused end of it, and its checksum. The names are there, and
        // the files, but nobody knows that they are the right ones.
        let (_, i) = inode(&clean, id(&clean, "data"));
        let data = get(&clean, i + 40 + 20, 4) as usize * block;
        for at in [data + block - 16, data + block - 1] {
            let v = with(at, 1).unwrap();
            let e = corrupt("the blocks of a folder");
            assert_eq!(names(&v, "data"), names(&open(name), "data"), "{name}");
            assert_eq!(list_error(&v, "data"), e, "{name}");
            let doubt = corrupt("a folder on the way to this one");
            assert!(read_on(&v, BIG) == (pattern(300_000), doubt), "{name}");
            assert_eq!(list_error(&v, "many"), None, "{name}");
        }
        // And what is in a folder found by such a name.
        let root = get(&clean, folder + 40 + 20, 4) as usize * block;
        let v = with(root + block - 16, 1).unwrap();
        let doubt = corrupt("a folder on the way to this one");
        assert_eq!(list_error(&v, "many"), doubt, "{name}");
        assert_eq!(names(&v, "many").len(), 300, "{name}");
        assert!(read_on(&v, BIG) == (pattern(300_000), doubt), "{name}");
        // Or by a link in such a block.
        if name == "ext4" {
            let (_, i) = inode(&clean, id(&clean, "links"));
            let links = get(&clean, i + 40 + 20, 4) as usize * block;
            let v = with(links + block - 16, 1).unwrap();
            let found = read_on(&v, "links/absolute");
            assert!(found == (pattern(300_000), doubt), "{name}");
            assert_eq!(list_error(&v, "links/folder"), doubt, "{name}");
        }
        // A node of the tree of a file, in an entry that is not used.
        let (_, i) = inode(&clean, id(&clean, PIECES));
        let node = get(&clean, i + 40 + 12 + 4, 4) as usize * block;
        assert_eq!(get(&clean, node, 2), 0xf30a);
        let (used, room) = (get(&clean, node + 2, 2), get(&clean, node + 4, 2));
        assert!(used < room, "{name}: {used} of {room}");
        let v = with(node + 12 * room as usize + 5, 1).unwrap();
        let (got, e) = read_on(&v, PIECES);
        assert_eq!((got.len(), e), (0, Some(TREE)), "{name}");
    }
}

/// CRC-32C without the last inversion, as ext4 has it.
fn crc32c(seed: u64, bytes: &[u8]) -> u64 {
    let bit = |c: u64, _| (c >> 1) ^ if c & 1 == 1 { 0x82f6_3b78 } else { 0 };
    let byte = |c: u64, b: &u8| (0..8).fold(c ^ u64::from(*b), bit);
    bytes.iter().fold(seed, byte)
}

/// The nodes of the hash tree of a large folder have theirs in another place.
#[test]
fn ext_checksums_of_a_hash_tree() {
    let clean = image("ext4");
    let number = id(&clean, "many");
    let (_, i) = inode(&clean, number);
    let own = [&clean[1024 + 104..][..16], &number.to_le_bytes()[..4]].concat();
    let seed = crc32c(crc32c(0xffff_ffff, &own), &clean[i + 100..i + 104]);
    let list = |b: &[u8]| {
        let v = open_disk(Disk::of(b.to_vec()));
        (names(&v, "many").len(), list_error(&v, "many").is_some())
    };
    // The first node: 507 numbers have room, and 2 are used. Then the leaves of the tree.
    let blocks: [usize; 3] =
        core::array::from_fn(|k| get(&clean, i + 40 + 12 + 12 * k + 8, 4) as usize * 4096);
    let [first, leaf, _] = blocks;
    assert_eq!(
        [get(&clean, first + 32, 2), get(&clean, first + 34, 2)],
        [507, 2]
    );
    for (at, bits) in [(first + 40, 1), (first + 4095, 1), (first + 33, 0xff)] {
        let mut b = clean.clone();
        b[at] ^= bits;
        assert_eq!(list(&b), (300, true));
    }
    // Before Linux made the tree, that block had names and their checksum: it is still marked so.
    let mut b = clean.clone();
    put(&mut b, first + 4088, 4, 0xde00_000c);
    let sum = crc32c(seed, &b[first..first + 32 + 2 * 8]);
    let sum = crc32c(sum, &[12, 0, 0, 0xde, 0, 0, 0, 0]);
    put(&mut b, first + 4092, 4, sum);
    assert_eq!(list(&b), (300, false));
    // Another node, in the place of a block with names.
    let mut b = clean.clone();
    let here = clean[leaf..leaf + 4096].windows(4);
    let here = here.filter(|w| w == b"file").count();
    assert!(here > 100);
    b[leaf..leaf + 4096].fill(0);
    put(&mut b, leaf + 4, 2, 4096);
    put(&mut b, leaf + 8, 2, 510);
    put(&mut b, leaf + 10, 2, 1);
    let sum = crc32c(crc32c(seed, &b[leaf..leaf + 16]), &[0; 8]);
    put(&mut b, leaf + 4092, 4, sum);
    assert_eq!(list(&b), (300 - here, false));
    b[leaf + 12] ^= 1;
    assert_eq!(list(&b), (300 - here, true));
}

/// The first versions had one of the group descriptors only, of another kind. This is what
/// tune2fs made of the volume.
#[test]
fn ext_checksums_of_groups() {
    let mut b = image("ext4");
    let (descriptor, i) = inode(&b, id(&b, BIG));
    assert_eq!(get(&b, 1024 + 100, 4), 0x46b);
    put(&mut b, 1024 + 100, 4, 0x7b);
    put(&mut b, descriptor + 30, 2, 0xcb95);
    let read = |change: Option<usize>| {
        let mut b = b.clone();
        if let Some(at) = change {
            b[at] ^= 1;
        }
        let v = open_disk(Disk::of(b));
        v.root().and_then(|_| read_path(&v, BIG))
    };
    assert!(read(None).unwrap() == pattern(300_000));
    assert!(read(Some(i + 124)).unwrap() == pattern(300_000));
    let group = Err(Error::Corrupt("the descriptor of a group"));
    for at in [descriptor + 12, descriptor + 30, descriptor + 48] {
        assert_eq!(read(Some(at)), group, "{at}");
    }
}

/// The names of a folder for itself and for the one above are its first two: elsewhere they are
/// what damage made of others, whose files are there.
#[test]
fn ext_files_with_the_names_of_folders() {
    let damaged = Some(Error::Corrupt("the blocks of a folder"));
    for name in EXT {
        let b = image(name);
        let block = open(name).info().block as usize;
        let (_, i) = inode(&b, id(&b, "Important Documents"));
        let first = if name == "ext4" { i + 60 } else { i + 40 };
        let at = get(&b, first, 4) as usize * block;
        assert_eq!((b[at + 8], &b[at + 20..at + 22]), (b'.', &b".."[..]));
        // The entry of "note.txt" or of the other: what is not in the listing is not lost.
        let entry = at + 24;
        for (len, text) in [(1, 0x2e), (2, 0x2e2e)] {
            let v = changed(&b, &[(entry + 6, 1, len), (entry + 8, 2, text)]);
            let found = names(&v, "Important Documents");
            assert_eq!(found.len(), 2, "{name}: {found:?}");
            assert_eq!(list_error(&v, "Important Documents"), damaged, "{name}");
            let odd = found.iter().find(|n| n.starts_with('.')).unwrap();
            assert!(odd.contains('~'), "{name}: {odd}");
            let data = read_path(&v, &format!("Important Documents/{odd}"));
            assert!(data.unwrap().len() > 10, "{name}");
        }
        // The first covers another; and the second has another name.
        let v = changed(&b, &[(at + 4, 2, 24)]);
        assert_eq!(list_error(&v, "Important Documents"), damaged, "{name}");
        let v = changed(&b, &[(at + 12 + 9, 1, u64::from(b'x'))]);
        let found = names(&v, "Important Documents");
        assert_eq!((found.len(), &found[0][..]), (3, ".x"), "{name}");
        assert_eq!(list_error(&v, "Important Documents"), damaged, "{name}");
    }
}

/// A folder says of what kind each file is: if the inode is of another, it is another file's.
#[test]
fn ext_names_that_lead_to_other_files() {
    for name in EXT {
        let b = image(name);
        let block = open(name).info().block as usize;
        let (_, i) = inode(&b, 2);
        let first = if name == "ext4" { i + 60 } else { i + 40 };
        let root = get(&b, first, 4) as usize * block;
        let entry = |text: &str| root - 8 + slot_of(&b[root..], text.as_bytes());
        let (readme, data) = (entry("readme.txt"), entry("data"));
        assert_eq!([b[readme + 7], b[data + 7]], [1, 2], "{name}");
        // Each in the place of the other.
        let numbers = [id(&b, "data"), id(&b, "readme.txt")];
        let v = changed(&b, &[(readme, 4, numbers[0]), (data, 4, numbers[1])]);
        assert_eq!(names(&v, "").len(), names(&open(name), "").len());
        assert_eq!(list_error(&v, ""), Some(OTHER), "{name}");
        let text = b"a test volume\n".to_vec();
        assert_eq!(read_on(&v, "data"), (text, Some(OTHER)), "{name}");
        assert_eq!(list_error(&v, "readme.txt"), Some(OTHER), "{name}");
        // Of one that is no file, folder or link nothing is known.
        let v = changed(&b, &[(readme + 7, 1, 0)]);
        assert_eq!(list_error(&v, ""), None, "{name}");
    }
}

/// Where the first `what` in `b` is.
fn slot_of(b: &[u8], what: &[u8]) -> usize {
    b.windows(what.len()).position(|w| w == what).unwrap()
}

/// The target of a link is all of it, or an error.
#[test]
fn ext_damaged_links() {
    let damaged = Some(Error::Corrupt("the target of a link"));
    for name in EXT {
        let b = image(name);
        let v = open(name);
        let long = v.lookup(&v.resolve(&["links"]).unwrap(), "long").unwrap();
        let (_, i) = inode(&b, long.id);
        assert_eq!(get(&b, i + 4, 4), 680 + 15);
        // None, one with zeros at its end, and one too long.
        for size in [0, 700, 4097] {
            let v = changed(&b, &[(i + 4, 4, size)]);
            assert_eq!(read_path(&v, "links/long").err(), damaged, "{name}: {size}");
        }
    }
    // One of two blocks, of which the disk has the first.
    let b = image("ext2");
    let long = open("ext2");
    let long = long.lookup(&long.resolve(&["links"]).unwrap(), "long");
    let (_, i) = inode(&b, long.unwrap().id);
    let first = get(&b, i + 40, 4) as usize * 1024;
    let mut b = b;
    b[first..first + 1024].fill(b'x');
    let v = changed(&b, &[(i + 4, 4, 2000), (i + 44, 4, 1 << 30)]);
    assert_eq!(read_path(&v, "links/long"), Err(Error::Io));
}

/// A name that leads to an inode without any other is of a file that is gone; and there is a
/// limit to how large a file can be.
#[test]
fn ext_inodes_that_make_no_sense() {
    for name in EXT {
        let b = image(name);
        let (_, i) = inode(&b, id(&b, BIG));
        for (change, why) in [
            ((i + 26, 2, 0), "a name of a deleted file"),
            ((i + 108, 4, 1 << 20), "the size of a file"),
        ] {
            let v = changed(&b, &[change]);
            assert_eq!(read_path(&v, BIG), Err(Error::Corrupt(why)), "{name}");
            assert!(names(&v, "data").contains(&"big.bin".into()), "{name}");
        }
    }
    // As many as the numbers lead to: 12, and those of a block, of its blocks, and of theirs.
    let b = image("ext2");
    let (_, i) = inode(&b, id(&b, BIG));
    let most = (12 + 256 + 256 * 256 + 256 * 256 * 256) * 1024u64;
    for (size, fits) in [(most, true), (most + 1, false)] {
        let v = changed(&b, &[(i + 4, 4, size), (i + 108, 4, size >> 32)]);
        assert_eq!(v.resolve(&split(BIG)).is_ok(), fits, "{size}");
    }
}

/// A file that has more than its size says: that much, and an error, not a smaller file. NTFS
/// has the size next to the data.
#[test]
fn files_larger_than_their_size() {
    let more = Some(Error::Corrupt("the size of a file"));
    for (name, _) in IMAGES.iter().filter(|i| i.0 != "ntfs") {
        let b = image(name);
        let size = match name.starts_with("fat") {
            true => slot(&b, b"BIG     BIN") + 28,
            false => inode(&b, id(&b, BIG)).1 + 4,
        };
        for n in [0, 100, 98_304, 299_008] {
            let (got, end) = read_on(&changed(&b, &[(size, 4, n)]), BIG);
            assert!(got == pattern(n as usize), "{name}: {n}");
            assert_eq!(end, more, "{name}: {n}");
        }
        // In its last block (of any size here) it cannot be told.
        let (got, end) = read_on(&changed(&b, &[(size, 4, 299_990)]), BIG);
        assert!(got == pattern(299_990) && end.is_none(), "{name}: {end:?}");
    }
}

/// Whether a file is all there takes going through all that says where it is: only for somebody
/// who read all of it, not to find out that it ends there.
#[test]
fn the_end_of_a_file_alone_costs_little() {
    for (name, _) in IMAGES {
        let v = open(name);
        let file = v.resolve(&split(BIG)).unwrap();
        v.source().reads.take();
        let mut hint = Hint::default();
        assert_eq!(v.read(&file, &mut hint, 300_000, &mut [0; 512]), Ok(0));
        // A FAT has to be followed to the last cluster, once.
        let clusters = match name.starts_with("fat") {
            true => 300_000usize.div_ceil(v.info().block as usize),
            false => 0,
        };
        assert_eq!(v.source().reads.take().len(), clusters, "{name}");
    }
}

/// A folder where nothing makes sense: a disk may take seconds for each part it cannot read, so
/// it is given up after a while.
#[test]
fn a_folder_of_noise_ends_soon() {
    let b = image("ext2");
    let (_, i) = inode(&b, id(&b, BIG));
    let v = changed(&b, &[(i, 2, 0o040755)]);
    v.source().reads.take();
    let dir = v.resolve(&split(BIG)).unwrap();
    assert_eq!(dir.kind, Kind::Dir);
    let noise = Some(Error::Corrupt("an entry of a folder"));
    assert_eq!(list(&v, &dir).err(), noise);
    let blocks = v
        .source()
        .reads
        .take()
        .iter()
        .filter(|r| r.1 == 1024)
        .count();
    // Of 293, and as many again to find where they are.
    assert!((64..200).contains(&blocks), "{blocks} blocks read");
}

/// Files whose inodes cannot be read are listed all the same, so that somebody knows of them.
#[test]
fn files_that_cannot_be_opened_are_listed() {
    for name in EXT {
        let b = image(name);
        let (_, i) = inode(&b, id(&b, "many/file100.txt"));
        let mut disk = Disk::new(name);
        disk.bad = vec![i as u64 / 512];
        let v = open_disk(disk);
        assert_eq!(names(&v, "many").len(), 300, "{name}");
        assert_eq!(read_path(&v, "many/file100.txt"), Err(Error::Io), "{name}");
        assert_eq!(read_path(&v, "many/file200.txt").unwrap(), b"file 200\n");
    }
}

/// A disk may take seconds to say that it cannot read something. So a folder of files whose own
/// records are all lost is listed with what it says itself, after some of them.
#[test]
fn listing_does_not_wait_for_every_bad_sector() {
    for name in EXT {
        let b = image(name);
        let v = open(name);
        let dir = v.resolve(&["many"]).unwrap();
        let sector = |id: u64| inode(&b, id).1 as u64 / 512;
        let others = [sector(2), sector(dir.id)];
        let files = list(&v, &dir).unwrap();
        let sectors = files
            .iter()
            .map(|e| sector(v.lookup(&dir, &e.name).unwrap().id));
        let bad: Vec<u64> = sectors.filter(|s| !others.contains(s)).collect();
        assert!(bad.len() > 280, "{name}");
        let mut disk = Disk::new(name);
        disk.bad = bad;
        let v = open_disk(disk);
        let dir = v.resolve(&["many"]).unwrap();
        v.source().failed.set(0);
        let mut found = Vec::new();
        let end = v.read_dir(&dir, 0, &mut |e, _| {
            found.push((e.name, e.kind));
            true
        });
        let all: Vec<_> = files.into_iter().map(|e| (e.name, e.kind)).collect();
        assert!(found == all && end == Err(Error::Io), "{name}: {end:?}");
        assert_eq!(v.source().failed.get(), 64, "{name}");
    }
}

// ---- FAT

struct Fat {
    /// Where the first table is, its length, and the bytes of an entry.
    table: usize,
    len: usize,
    entry: usize,
}

fn fat(b: &[u8]) -> Fat {
    let sector = get(b, 11, 2) as usize;
    let (len, entry) = match get(b, 22, 2) as usize {
        0 => (get(b, 36, 4) as usize, 4),
        n => (n, 2),
    };
    assert_eq!(b[16], 2, "two tables");
    Fat {
        table: get(b, 14, 2) as usize * sector,
        len: len * sector,
        entry,
    }
}

/// Where the entry with this 8.3 name is.
fn slot(b: &[u8], name: &[u8; 11]) -> usize {
    b.windows(11).position(|w| w == name).unwrap()
}

/// The clusters of the file or folder whose entry is at `slot`.
fn chain(b: &[u8], f: &Fat, slot: usize) -> Vec<u64> {
    let mut c = get(b, slot + 26, 2) | get(b, slot + 20, 2) << 16;
    let mut out = Vec::new();
    while c < 0xfff0 {
        out.push(c);
        c = get(b, f.table + c as usize * f.entry, f.entry);
    }
    out
}

const WITH_WIDE_TABLES: [&str; 2] = ["fat16", "fat32"];

/// Where entry `c` of a table is, how many bytes it is in, and how many bits before it: those of
/// FAT12 share bytes.
fn place(name: &str, table: usize, c: u64) -> (usize, usize, u32) {
    let c = c as usize;
    match name {
        "fat32" => (table + 4 * c, 4, 0),
        "fat16" => (table + 2 * c, 2, 0),
        _ => (table + c * 3 / 2, 2, c as u32 % 2 * 4),
    }
}

fn next(b: &[u8], name: &str, table: usize, c: u64) -> u64 {
    let (at, n, shift) = place(name, table, c);
    let v = get(b, at, n) >> shift;
    if name.starts_with("fat12") {
        v & 0xfff
    } else {
        v
    }
}

fn set_next(b: &mut [u8], name: &str, table: usize, c: u64, to: u64) {
    let (at, n, shift) = place(name, table, c);
    let of_others = match name.starts_with("fat12") {
        true => get(b, at, n) & !(0xfff << shift),
        false => 0,
    };
    put(b, at, n, of_others | to << shift);
}

/// A chain that ends early, or leads to what is not a cluster of a file, is an error from there
/// on.
#[test]
fn fat_broken_chains() {
    for name in WITH_WIDE_TABLES {
        let b = image(name);
        let f = fat(&b);
        let clusters = chain(&b, &f, slot(&b, b"BIG     BIN"));
        let size = open(name).info().block as usize;
        assert_eq!(clusters.len(), 300_000usize.div_ceil(size));
        let at = f.table + clusters[9] as usize * f.entry;
        let top = if f.entry == 2 { 0xffff } else { 0x0fff_ffff };
        let short = Error::Corrupt("a cluster chain is too short");
        let outside = Error::Corrupt("a cluster chain leaves the volume");
        // The clusters are numbered from 2.
        let past = open(name).info().blocks + 2;
        for (next, why) in [
            (top, short),
            (top - 8, outside),
            (0, outside),
            (1, outside),
            (past, outside),
        ] {
            let v = changed(&b, &[(at, f.entry, next)]);
            let file = v.resolve(&split(BIG)).unwrap();
            let (mut buf, mut hint) = (vec![0u8; 300_000], Hint::default());
            assert_eq!(
                v.read(&file, &mut hint, 0, &mut buf),
                Ok(10 * size),
                "{name}"
            );
            assert!(buf[..10 * size] == pattern(10 * size));
            let e = v.read(&file, &mut hint, 10 * size as u64, &mut buf);
            assert_eq!(e, Err(why), "{name}: {next:x}");
        }
        // The last one is of the volume.
        let v = changed(&b, &[(at, f.entry, past - 1)]);
        let (got, end) = read_on(&v, BIG);
        assert_eq!((got.len(), end), (11 * size, Some(outside)), "{name}");
    }
}

/// The numbers at the start of a volume: FAT has no signature, so they have to make sense.
#[test]
fn fat_boot_sectors_that_make_no_sense() {
    let both = [
        ("the jump", 0, 1, &[0, 0x90][..]),
        ("bytes per sector", 11, 2, &[0, 256, 1000, 8192]),
        ("sectors per cluster", 13, 1, &[0, 3]),
        ("sectors before the tables", 14, 2, &[0]),
        ("tables", 16, 1, &[0, 3]),
        ("the kind of disk", 21, 1, &[0, 0xf1, 0xf7]),
        ("the signature", 510, 2, &[0, 0x55, 0xaa00]),
    ];
    // Only the root folder of FAT32 is a folder like others, and has no size there.
    for (name, slots) in [("fat12", 0), ("fat16", 0), ("fat32", 512)] {
        let mut b = image(name);
        put(&mut b, 17, 2, slots);
        let e = Volume::open(Disk::of(b), Options::default()).err();
        let why = "the size of the root folder of a FAT volume";
        assert_eq!(e, Some(Error::Corrupt(why)), "{name}");
    }
    // The tables are not where these say, and so nothing is: with only zeros there, it would be
    // an empty volume.
    for (name, at, v) in [("fat12", 14, 9), ("fat16", 14, 90), ("fat32", 36, 512)] {
        let mut b = image(name);
        put(&mut b, at, 2, v);
        assert!(list_error(&open_disk(Disk::of(b.clone())), "").is_some());
        b[512..].fill(0);
        put(&mut b, 32 * 512 + 8, 4, 0x0fff_ffff); // FAT32's root folder has a cluster
        let v = open_disk(Disk::of(b));
        let why = Some(Error::Corrupt("the tables of a FAT volume"));
        assert_eq!(list_error(&v, ""), why, "{name}");
    }
    // Either of them.
    for name in WITH_WIDE_TABLES {
        let b = image(name);
        let f = fat(&b);
        for table in [f.table, f.table + f.len] {
            let v = changed(&b, &[(table, f.entry, 3)]);
            let why = Some(Error::Corrupt("the tables of a FAT volume"));
            assert_eq!((names(&v, "").len(), list_error(&v, "")), (6, why));
        }
    }
    let fat16 = [("sectors", 19, 2, &[0][..])];
    let fat32 = [
        ("sectors", 32, 4, &[0][..]),
        ("sectors per table", 36, 4, &[0]),
    ];
    for (name, own) in [("fat16", &fat16[..]), ("fat32", &fat32)] {
        let b = image(name);
        for &(what, at, n, values) in both.iter().chain(own) {
            for &v in values {
                let mut b = b.clone();
                put(&mut b, at, n, v);
                let e = Volume::open(Disk::of(b), Options::default()).err();
                assert_eq!(e, Some(Error::Unknown), "{name}: {what}: {v:x}");
            }
        }
    }
}

/// A table starts with ones and the byte for the medium. Some devices write another byte there, but
/// the same in both tables; only two bits after it, of how the volume was left, may be of one.
#[test]
fn fat_what_a_table_starts_with() {
    let tables = Some(Error::Corrupt("the tables of a FAT volume"));
    for name in FATS {
        let b = image(name);
        let f = fat(&b);
        let (one, two) = (f.table, f.table + f.len);
        let error = |what: &[(usize, usize, u64)]| {
            let v = changed(&b, what);
            let list = list_error(&v, "");
            assert_eq!(list, read_on(&v, "readme.txt").1, "{name}: {what:x?}");
            assert_eq!(list.is_none(), read_on(&v, BIG).1.is_none(), "{name}");
            list
        };
        for start in [0xfff0, 0xfff8, 0xfffe, 0xffff] {
            assert_eq!(error(&[(one, 2, start), (two, 2, start)]), None, "{name}");
            let is_same = start == get(&b, one, 2);
            for at in [one, two] {
                let why = tables.filter(|_| !is_same);
                assert_eq!(error(&[(at, 2, start)]), why, "{name}: {start:x}");
            }
        }
        // The second number, and what may be in it.
        let (at, n, left, other) = match name {
            "fat32" => (
                4,
                4,
                vec![0x07ff_ffff, 0x0bff_ffff, 0x03ff_ffff],
                0x0dff_ffff,
            ),
            "fat16" => (2, 2, vec![0x7fff, 0xbfff, 0x3fff], 0xdfff),
            _ => (1, 2, vec![], 0xff7f),
        };
        for v in left {
            assert_eq!(error(&[(one + at, n, v)]), None, "{name}: {v:x}");
            assert_eq!(error(&[(two + at, n, v)]), None, "{name}: {v:x}");
        }
        assert_eq!(error(&[(two + at, n, other)]), tables, "{name}");
    }
}

/// FAT32 keeps how many clusters are free next to two signatures; without them, or if there are
/// not so many, they are counted.
#[test]
fn fat_free_clusters() {
    let b = image("fat32");
    let hint = get(&b, 48, 2) as usize * 512;
    let counted = open("fat32").free_blocks().unwrap();
    let clusters = open("fat32").info().blocks;
    let free = |what: &[(usize, usize, u64)]| changed(&b, what).free_blocks().unwrap();
    assert_eq!(free(&[(hint + 488, 4, 5)]), 5);
    assert_eq!(free(&[(hint + 488, 4, clusters)]), clusters);
    for change in [
        (hint, 4, 0),
        (hint + 484, 4, 0),
        (hint + 488, 4, clusters + 1),
    ] {
        assert_eq!(free(&[(hint + 488, 4, 5), change]), counted, "{change:?}");
    }
}

/// The upper half of the number of a file's first cluster is one only on FAT32.
#[test]
fn fat_first_cluster() {
    let b = image("fat16");
    let s = slot(&b, b"BIG     BIN");
    let v = changed(&b, &[(s + 20, 2, 1)]);
    assert!(read_path(&v, BIG).unwrap() == pattern(300_000));

    // A file in a cluster past 65536.
    let mut b = image("fat32");
    put(&mut b, 40, 2, 0x80); // the second table is not in use, nor changed here
    let (f, s) = (fat(&b), slot(&b, b"README  TXT"));
    let far = 0x1_0123;
    let data = f.table + 2 * f.len + (far as usize - 2) * 512;
    b[data..data + 14].copy_from_slice(b"far from here\n");
    let next = f.table + far as usize * 4;
    let v = changed(
        &b,
        &[
            (s + 20, 2, far >> 16),
            (s + 26, 2, far & 0xffff),
            (next, 4, 0x0fff_ffff),
        ],
    );
    assert_eq!(read_path(&v, "readme.txt").unwrap(), b"far from here\n");
    // One past the end of the volume.
    let v = changed(&b, &[(s + 20, 2, 2)]);
    let outside = Error::Corrupt("a cluster chain starts outside the volume");
    assert_eq!(read_path(&v, "readme.txt"), Err(outside));
}

/// FAT32 may use only one of its tables, and says which.
#[test]
fn fat_table_in_use() {
    let mut b = image("fat32");
    let f = fat(&b);
    b[f.table + 8..f.table + f.len].fill(0xaa);
    assert!(read_path(&open_disk(Disk::of(b.clone())), BIG).is_err());
    let v = changed(&b, &[(40, 2, 0x81)]);
    assert!(read_path(&v, BIG).unwrap() == pattern(300_000));
    assert_eq!(names(&v, "many").len(), 300);
    put(&mut b, 40, 2, 0x82);
    let e = Volume::open(Disk::of(b), Options::default()).err();
    assert_eq!(e, Some(Error::Corrupt("the FAT in use does not exist")));
}

/// Where the disk cannot read the table, its copy serves.
#[test]
fn fat_copy_of_the_table() {
    for name in FATS {
        let b = image(name);
        let f = fat(&b);
        let (first, second) = (f.table as u64 / 512, (f.table + f.len) as u64 / 512);
        let sectors = f.len as u64 / 512;
        let with = |bad: Vec<u64>| {
            let mut disk = Disk::of(b.clone());
            disk.bad = bad;
            read_path(&open_disk(disk), BIG)
        };
        let all = |start: u64| (start..start + sectors).collect::<Vec<_>>();
        assert!(with(all(first)).unwrap() == pattern(300_000), "{name}");
        assert!(with(all(second)).unwrap() == pattern(300_000), "{name}");
        assert!(with([all(first), all(second)].concat()).is_err(), "{name}");
    }
    // Not if the volume says that the other one is out of date.
    let mut disk = Disk::new("fat32");
    let f = fat(&disk.bytes);
    put(&mut disk.bytes, 40, 2, 0x80);
    disk.bad = (0..f.len as u64 / 512)
        .map(|i| f.table as u64 / 512 + i)
        .collect();
    assert_eq!(read_path(&open_disk(disk), BIG), Err(Error::Io));
}

/// Nothing but the table says how long a folder is, and it has a copy.
#[test]
fn fat_folder_whose_tables_differ() {
    let damaged = Some(Error::Corrupt("the entries of a folder"));
    for name in WITH_WIDE_TABLES {
        let b = image(name);
        let f = fat(&b);
        let clusters = chain(&b, &f, slot(&b, b"MANY       "));
        let entry = f.table + clusters[1] as usize * f.entry;
        // It ends at its second cluster, or leaves out the third.
        for next in [0x0fff_ffff, clusters[3]] {
            let v = changed(&b, &[(entry, f.entry, next)]);
            let n = names(&v, "many").len();
            assert!(n < 300 && list_error(&v, "many") == damaged, "{name}: {n}");
            // The copy says that, not the table.
            let v = changed(&b, &[(entry + f.len, f.entry, next)]);
            assert_eq!(
                (names(&v, "many").len(), list_error(&v, "many")),
                (300, damaged)
            );
        }
    }
    // Not if the volume says that the other one is out of date, or if there is none.
    let b = image("fat32");
    let f = fat(&b);
    let mut old = b.clone();
    old[f.table + f.len + 8..f.table + 2 * f.len].fill(0);
    assert_eq!(list_error(&changed(&old, &[]), "many"), damaged);
    assert_eq!(list_error(&changed(&old, &[(40, 2, 0x80)]), "many"), None);
}

/// All of a file as the first table says, and an error if the other one says something else: with
/// clusters of another file in it, or not, it would look as good as any.
#[test]
fn fat_files_whose_tables_differ() {
    let differ = Some(Error::Corrupt("the two tables of a FAT volume, for a file"));
    for name in FATS {
        let clean = image(name);
        let f = fat(&clean);
        let s = slot(&clean, b"BIG     BIN");
        let mut c = vec![get(&clean, s + 26, 2)];
        let size = open(name).info().block as usize;
        for _ in 1..300_000usize.div_ceil(size) {
            c.push(next(&clean, name, f.table, c[c.len() - 1]));
        }
        let last = c.len() - 1;
        for table in [f.table, f.table + f.len] {
            assert!(next(&clean, name, table, c[last]) >= 0xff8, "{name}");
            // Two clusters in the place of each other; in one table, and in both.
            let mut b = clean.clone();
            for (from, to) in [(5, 7), (7, 6), (6, 8)] {
                set_next(&mut b, name, table, c[from], c[to]);
            }
            let (got, end) = read_on(&open_disk(Disk::of(b)), BIG);
            assert_eq!((got.len(), end), (300_000, differ), "{name}");
            assert_eq!(got == pattern(300_000), table != f.table, "{name}");
            // The end of the file, in this one only.
            let mut b = clean.clone();
            set_next(&mut b, name, table, c[last], c[0]);
            let (got, end) = read_on(&open_disk(Disk::of(b)), BIG);
            assert!(got == pattern(300_000) && end.is_some(), "{name}");
        }
        // Of a file that is read in part, or from its end, it is not said; nor of others.
        let mut b = clean.clone();
        set_next(&mut b, name, f.table, c[3], c[5]);
        let v = open_disk(Disk::of(b));
        assert_eq!(read_path(&v, "readme.txt").unwrap(), b"a test volume\n");
        let o = v.resolve(&split(BIG)).unwrap();
        let mut buf = vec![0u8; 2 * size];
        let n = v.read(&o, &mut Hint::default(), 0, &mut buf);
        assert!(n == Ok(2 * size) && buf == pattern(2 * size), "{name}");
        // It is said also to one who read another file with the same hint before.
        let mut b = clean.clone();
        for (from, to) in [(5, 7), (7, 6), (6, 8)] {
            set_next(&mut b, name, f.table + f.len, c[from], c[to]);
        }
        let v = open_disk(Disk::of(b));
        let o = v.resolve(&split(BIG)).unwrap();
        let (mut hint, mut buf) = (Hint::default(), vec![0u8; 300_000]);
        let small = v.resolve(&["readme.txt"]).unwrap();
        for (at, n) in [(0, 14), (14, 0)] {
            assert_eq!(v.read(&small, &mut hint, at, &mut buf), Ok(n), "{name}");
        }
        let mut at = 0;
        let end = loop {
            match v.read(&o, &mut hint, at, &mut buf) {
                Ok(0) => break None,
                Ok(n) => at += n as u64,
                Err(e) => break Some(e),
            }
        };
        assert_eq!((at, end), (300_000, differ), "{name}");
    }
}

/// Nothing says that the clusters are where the boot sector leads to but the folders, which know
/// their own.
#[test]
fn fat_clusters_in_another_place() {
    let tables = Some(Error::Corrupt("the tables of a FAT volume"));
    let folders = Some(Error::Corrupt("where the folders of a FAT volume are"));
    for (name, at, n, v) in [
        ("fat12", 13, 1, 2),
        ("fat12", 17, 2, 240),
        ("fat12", 22, 2, 8),
        // So many sectors that it would be FAT16: the table is too small for that.
        ("fat12", 19, 2, 0x2b40),
        ("fat16", 13, 1, 2),
        ("fat16", 16, 1, 1),
        ("fat16", 17, 2, 528),
        ("fat16", 17, 2, 256),
        ("fat32", 13, 1, 2),
        ("fat32", 14, 2, 31),
        ("fat32", 16, 1, 1),
        ("fat32", 36, 4, 535),
    ] {
        let b = image(name);
        assert_ne!(get(&b, at, n), v, "{name}: {at}");
        let v = match Volume::open(Disk::of(b.clone()), Options::default()) {
            Ok(_) => changed(&b, &[(at, n, v)]),
            Err(e) => panic!("{name}: {e:?}"),
        };
        assert!(list_error(&v, "").is_some(), "{name}: {at}");
        for file in ["readme.txt", BIG] {
            let found = v.resolve(&split(file)).map(|_| read_on(&v, file).1);
            assert!(
                matches!(found, Err(_) | Ok(Some(_))),
                "{name}: {at}: {file}: {found:?}"
            );
        }
    }
    // Some tools make a table that is a little too small, but not by more than a sector.
    let b = image("fat16");
    let f = fat(&b);
    let data = (f.table + 2 * f.len) / 512 + get(&b, 17, 2) as usize * 32 / 512;
    let room = (f.len / 512 + 1) * 256 - 2;
    for (clusters, why) in [(room, None), (room + 1, tables)] {
        let sectors = data + clusters * b[13] as usize;
        let v = changed(&b, &[(19, 2, sectors as u64)]);
        assert_eq!(list_error(&v, ""), why, "{clusters}");
        assert_eq!(read_on(&v, "readme.txt").1, why, "{clusters}");
    }
    // One of FAT12 whose files are read, all of them wrong.
    let b = image("fat12");
    let v = changed(&b, &[(17, 2, 240)]);
    assert_eq!(list_error(&v, ""), folders);
    let (got, end) = read_on(&v, "readme.txt");
    assert!(got.len() == 14 && got != b"a test volume\n" && end == folders);
    for name in FATS {
        // Without folders nothing is known, and that is no error.
        let clean = image(name);
        let mut b = clean.clone();
        for folder in [
            b"MANY       ",
            b"DATA       ",
            b"A          ",
            b"IMPORT~1   ",
        ] {
            let at = slot(&b, folder);
            b[at] = 0xe5;
        }
        let v = open_disk(Disk::of(b));
        assert_eq!(
            (names(&v, "").len(), list_error(&v, "")),
            (2, None),
            "{name}"
        );
        assert_eq!(read_path(&v, "readme.txt").unwrap(), b"a test volume\n");
        // But if the volume says that it has one table, and there are two, that is seen: here
        // there is nothing else but their first entries, and the second is where the root folder
        // should be.
        let f = fat(&clean);
        let mut b = clean.clone();
        for table in [f.table, f.table + f.len] {
            let rest = match name {
                "fat32" => 12,
                "fat16" => 4,
                _ => 3,
            };
            b[table + rest..table + f.len].fill(0);
        }
        b[f.table + 2 * f.len..].fill(0);
        let empty = |b: &[u8], tables| changed(b, &[(16, 1, tables)]);
        let v = empty(&b, 2);
        assert_eq!(
            (names(&v, ""), list_error(&v, "")),
            (vec![], None),
            "{name}"
        );
        assert_eq!(list_error(&empty(&b, 1), ""), tables, "{name}");
        // One folder that is not all right is not enough, with others that are.
        let mut b = clean.clone();
        let at = slot(&b, b"IMPORT~1   ");
        put(&mut b, at + 26, 2, get(&clean, at + 26, 2) + 1);
        let v = open_disk(Disk::of(b));
        assert_eq!(list_error(&v, ""), None, "{name}");
        // But one alone is, also if its cluster is none of the volume.
        let mut b = clean.clone();
        for folder in [b"MANY       ", b"DATA       ", b"A          "] {
            b[slot(&clean, folder)] = 0xe5;
        }
        put(&mut b, at + 26, 2, 1);
        assert_eq!(list_error(&open_disk(Disk::of(b)), ""), folders, "{name}");
        // One that cannot be read says nothing: the others do, if there are any.
        let f = fat(&clean);
        let [first, last] = [b"IMPORT~1   ", b"MANY       "].map(|n| slot(&clean, n));
        for (last_too, why) in [(false, None), (true, folders)] {
            let mut b = clean.clone();
            for folder in [b"DATA       ", b"A          "] {
                b[slot(&clean, folder)] = 0xe5;
            }
            match last_too {
                true => put(&mut b, last + 26, 2, get(&clean, last + 26, 2) + 1),
                false => b[last] = 0xe5,
            }
            let data = f.table + 2 * f.len + get(&b, 17, 2) as usize * 32;
            let size = open(name).info().block as usize;
            let mut disk = Disk::of(b);
            let start = data + (get(&clean, first + 26, 2) as usize - 2) * size;
            disk.bad = vec![start as u64 / 512];
            assert_eq!(list_error(&open_disk(disk), ""), why, "{name}");
        }
        // A volume with one table, which is all right.
        let mut b = clean.clone();
        b.drain(f.table + f.len..f.table + 2 * f.len);
        b[16] = 1;
        let sector = get(&b, 11, 2);
        let total = if get(&b, 19, 2) != 0 {
            (19, 2)
        } else {
            (32, 4)
        };
        let sectors = get(&b, total.0, total.1) - f.len as u64 / sector;
        put(&mut b, total.0, total.1, sectors);
        if name == "fat32" {
            b.copy_within(..512, 6 * 512);
        }
        let v = open_disk(Disk::of(b));
        assert_eq!(
            list(&v, &v.root().unwrap()),
            list(&open(name), &open(name).root().unwrap())
        );
        assert!(read_path(&v, BIG).unwrap() == pattern(300_000), "{name}");
    }
}

/// FAT32 has a copy of the sector that says where all is, and it is not the same in both.
#[test]
fn fat_copy_of_the_boot_sector() {
    let b = image("fat32");
    let copy = get(&b, 50, 2) as usize * 512;
    assert!(copy == 6 * 512 && b[11..90] == b[copy + 11..copy + 90]);
    let differ = Some(Error::Corrupt(
        "the boot sector of a FAT volume, or its copy",
    ));
    // Where the root folder starts: in the middle of another it looks like a good one.
    let middle = chain(&b, &fat(&b), slot(&b, b"MANY       "))[3];
    let v = changed(&b, &[(44, 4, middle)]);
    assert!(names(&v, "").iter().all(|n| n.starts_with("file")));
    assert_eq!(
        (names(&v, "").is_empty(), list_error(&v, "")),
        (false, differ)
    );
    // Every bit of what says where all is counts, also if the copy is the wrong one: the volume is
    // read as the first says, but nobody knows which of the two is right.
    let place = |at: usize| matches!(at, 11..=16 | 32..=39 | 44..=47);
    for at in 11..90 {
        let v = changed(&b, &[(copy + at, 1, u64::from(b[copy + at] ^ 1))]);
        let why = differ.filter(|_| place(at));
        assert_eq!((names(&v, "").len(), list_error(&v, "")), (6, why), "{at}");
        let text = b"a test volume\n".to_vec();
        assert_eq!(read_on(&v, "readme.txt"), (text, why), "{at}");
    }
    // Either jump that a boot sector starts with makes it one.
    let v = changed(&b, &[(0, 1, 0xe9), (copy, 1, 0xe9), (copy + 44, 1, 3)]);
    assert_eq!(list_error(&v, ""), differ);
    // What a system changes in the first alone says nothing: that the volume is in use, for one.
    for change in [(65, 1, 1), (28, 4, 63), (50, 2, 0)] {
        assert_eq!(list_error(&changed(&b, &[change]), ""), None, "{change:?}");
    }
    // Not all tools make a copy: there may be anything in its place, or the disk cannot read it.
    for keep in [0..0, 0..1, 510..512] {
        let mut none = b.clone();
        none[copy..copy + 512].fill(0);
        none[copy + keep.start..copy + keep.end].copy_from_slice(&b[keep.clone()]);
        let v = open_disk(Disk::of(none));
        assert_eq!(list_error(&v, ""), None, "{keep:?}");
    }
    let mut disk = Disk::of(b.clone());
    disk.bad = vec![copy as u64 / 512];
    assert_eq!(list_error(&open_disk(disk), ""), None);
    // The first says in which sector the copy is, and how large they are.
    let mut b = b;
    b.copy_within(copy..copy + 512, 12 * 512);
    b[copy..copy + 512].fill(0);
    let large = image("fat32-4k");
    for (name, b, sector, size) in [("fat32", &b, 12, 512), ("fat32-4k", &large, 6, 4096)] {
        let copy = (sector * size) as usize;
        let good = changed(b, &[(50, 2, sector)]);
        assert_eq!(list_error(&good, ""), None, "{name}");
        let v = changed(b, &[(50, 2, sector), (copy + 44, 1, 3)]);
        assert_eq!(list_error(&v, ""), differ, "{name}");
    }
    // The others have none: that is a part of their label.
    let mut b = image("fat16");
    let last = b.len() - 512;
    b.copy_within(..512, last);
    let sector = last as u64 / 512;
    let v = changed(&b, &[(last + 13, 1, 8), (50, 2, sector)]);
    assert_eq!(list_error(&v, ""), None);
}

/// The kind of a FAT follows from its number of clusters, and nothing else but its name says when
/// that is wrong; or its table, which read as one of another kind has numbers that none has.
#[test]
fn fat_of_another_kind() {
    let sizes = Some(Error::Corrupt(
        "the sizes in the boot sector of a FAT volume",
    ));
    // With a quarter of the sectors FAT16 is read as FAT12.
    let (b, fewer) = (image("fat16"), (19, 2, 0x2000));
    for name in [&b"FAT16   "[..], b"FAT     ", &[0; 8]] {
        let mut b = b.clone();
        b[54..62].copy_from_slice(name);
        assert_eq!(list_error(&changed(&b, &[]), ""), None, "{name:?}");
        let v = changed(&b, &[fewer]);
        assert_eq!((v.info().fs, list_error(&v, "")), ("fat12", sizes));
        assert!(list_error(&v, "many").is_some());
        assert!(read_on(&v, "readme.txt").1.is_some());
        // A name that is not there may be in what is not read as it is.
        assert_eq!(v.resolve(&["none"]).err(), sizes);
    }
    for (name, own, other) in [("fat12", b'2', b'6'), ("fat16", b'6', b'2')] {
        let b = image(name);
        assert_eq!(b[54..62], *format!("FAT1{}   ", own as char).as_bytes());
        let v = changed(&b, &[(58, 1, u64::from(other))]);
        assert_eq!((v.info().fs, list_error(&v, "")), (name, sizes));
    }
    // The first two numbers are of no cluster: the second says that the volume is in use. The third
    // is the first that counts.
    let b = image("fat16");
    let (f, last) = (fat(&b), open("fat16").info().blocks + 1);
    for (c, v, why) in [(1, 0x7fff, None), (2, last + 1, sizes)] {
        let mut b = b.clone();
        for table in [f.table, f.table + f.len] {
            set_next(&mut b, "fat16", table, c, v);
            set_next(&mut b, "fat16", table, last, 1);
        }
        assert_eq!(list_error(&open_disk(Disk::of(b)), ""), why, "{c}");
    }
    // Numbers of clusters that there are not, or in the place of those.
    for name in ["fat12", "fat12-4k", "fat16"] {
        let b = image(name);
        let f = fat(&b);
        let last = open(name).info().blocks + 1;
        let end = if name == "fat16" { 0xffff } else { 0xfff };
        let bad = end - 8;
        assert_eq!(next(&b, name, f.table, last), 0, "{name}: it is free");
        for (c, v, why) in [
            (last, 1, sizes),
            (last, last, None),
            (last, last + 1, sizes),
            (last, bad - 1, sizes),
            (last, bad, None),
            (last, end, None),
            (last + 1, 1, None),
            (last + 1, 2, sizes),
            (last + 1, last, sizes),
            (last + 1, last + 1, None),
            (last + 1, bad, None),
        ] {
            // The mistake of a system that wrote one is in both tables. No system makes two, and
            // damage to the tables would not be the same in both.
            let other = if c == last { c / 2 } else { c + 1 };
            let with = |places: &[(usize, u64)]| {
                let mut b = b.clone();
                for &(table, c) in places {
                    set_next(&mut b, name, table, c, v);
                }
                b
            };
            let [first, copy] = [f.table, f.table + f.len];
            let all = [(first, c), (copy, c), (first, other), (copy, other)];
            for (places, why) in [
                (&all[..], why),
                (&all[..2], None),
                (&[all[0], all[2]], None),
                (&[all[1], all[3]], None),
                (&[all[0], all[3]], None),
            ] {
                let error = list_error(&open_disk(Disk::of(with(places))), "");
                assert_eq!(error, why, "{name}: {c}: {v:x}: {places:?}");
            }
            // What cannot be read says nothing.
            let sector = |table| place(name, table, c).0 as u64 / 512;
            let bad = [sector(first), sector(copy)];
            for bad in [&bad[..1], &bad[1..], &bad] {
                let mut disk = Disk::of(with(&all));
                disk.bad = bad.to_vec();
                assert_eq!(list_error(&open_disk(disk), ""), None, "{name}");
            }
        }
    }
}

/// A folder in the first cluster is there with any number of sectors in a cluster: it says nothing
/// of where the others are, but those in it do.
#[test]
fn fat_folder_in_the_first_cluster() {
    let places = Some(Error::Corrupt("where the folders of a FAT volume are"));
    let mut b = image("fat12");
    let f = fat(&b);
    let data = f.table + 2 * f.len + get(&b, 17, 2) as usize * 32;
    let place = |c: u64| data + (c as usize - 2) * 512;
    // The folder `a` in the place of the first cluster of a file.
    let (file, folder) = (slot(&b, b"FRAG    BIN"), slot(&b, b"A          "));
    let [first, old] = [file, folder].map(|at| get(&b, at + 26, 2));
    assert_eq!(first, 2);
    b[file] = 0xe5;
    b.copy_within(place(old)..place(old) + 512, place(2));
    put(&mut b, folder + 26, 2, 2);
    put(&mut b, place(2) + 26, 2, 2);
    for table in [f.table, f.table + f.len] {
        set_next(&mut b, "fat12", table, 2, 0xfff);
    }
    let inside = slot(&b[place(2)..], b"B          ") + place(2);
    let above = place(get(&b, inside + 26, 2)) + 32;
    assert_eq!(
        (&b[above..above + 2], get(&b, above + 26, 2)),
        (&b".."[..], old)
    );
    put(&mut b, above + 26, 2, 2);
    assert_eq!(names(&open_disk(Disk::of(b.clone())), "a"), ["b"]);
    let without = |names: &[&[u8; 11]]| {
        let mut b = b.clone();
        for name in names {
            let at = slot(&b, name);
            b[at] = 0xe5;
        }
        b
    };
    let others = [b"MANY       ", b"DATA       ", b"IMPORT~1   "];
    let alone = without(&others);
    let empty = without(&[others[0], others[1], others[2], b"B          "]);
    for b in [&b, &alone] {
        assert_eq!(list_error(&open_disk(Disk::of(b.clone())), ""), None);
        assert_eq!(list_error(&changed(b, &[(13, 1, 2)]), ""), places);
    }
    // One with nothing in it is no error, nor is one with itself in it without an end.
    let mut odd = alone.clone();
    put(&mut odd, inside + 26, 2, 2);
    for b in [empty, odd] {
        assert_eq!(list_error(&open_disk(Disk::of(b)), ""), None);
    }
}

/// The root folder of the others has whole sectors.
#[test]
fn fat_root_folder_of_a_part_of_a_sector() {
    for (name, slots) in [("fat12", 1), ("fat12", 5), ("fat12", 113), ("fat16", 520)] {
        let mut b = image(name);
        put(&mut b, 17, 2, slots);
        let e = Volume::open(Disk::of(b), Options::default()).err();
        let why = "the size of the root folder of a FAT volume";
        assert_eq!(e, Some(Error::Corrupt(why)), "{name}: {slots}");
    }
}

/// A folder has a cluster but no size, and a file has both or none: what damage makes of one is
/// shown, but not as if it were all right.
#[test]
fn fat_entries_that_make_no_sense() {
    let damaged = Some(Error::Corrupt("the entries of a folder"));
    for name in FATS {
        let b = image(name);
        let at = |n| slot(&b, n);
        let (data, readme, empty) = (at(b"DATA       "), at(b"README  TXT"), at(b"EMPTY      "));
        for (what, dir, change) in [
            ("a folder as an empty file", "", (data + 11, 1, 0x20)),
            ("a file as a folder", "", (readme + 11, 1, 0x10)),
            ("an empty file as a folder", "data", (empty + 11, 1, 0x10)),
            ("a file without a size", "", (readme + 28, 4, 0)),
            ("a file without a cluster", "", (readme + 26, 2, 0)),
            ("a folder without a cluster", "", (data + 26, 2, 0)),
        ] {
            let v = changed(&b, &[change]);
            assert_eq!(names(&v, dir), names(&open(name), dir), "{name}: {what}");
            assert_eq!(list_error(&v, dir), damaged, "{name}: {what}");
        }
        let v = changed(&b, &[(readme + 11, 1, 0x10)]);
        let folder = v.resolve(&["readme.txt"]).unwrap();
        assert_eq!((folder.kind, folder.size), (Kind::Dir, 0), "{name}");
        // More of them than parts of a folder that may be lost: none is left out.
        let mut b = b.clone();
        for i in 100..200 {
            let at = slot(&b, format!("FILE{i} TXT").as_bytes().try_into().unwrap());
            put(&mut b, at + 28, 4, 0);
        }
        let v = open_disk(Disk::of(b));
        assert_eq!(
            (names(&v, "many").len(), list_error(&v, "many")),
            (300, damaged)
        );
    }
}

/// Two entries of a folder say where it is itself and where the one above.
#[test]
fn fat_folder_in_the_place_of_another() {
    let damaged = Some(Error::Corrupt("the entries of a folder"));
    let clean = |v: &Volume<Disk>, dir: &str| list_error(v, dir).is_none();
    for name in FATS {
        let b = image(name);
        let first = |slot: usize| get(&b, slot + 26, 2);
        let many = slot(&b, b"MANY       ");
        let itself = |cluster: u64| {
            let slots = (0..b.len()).step_by(32);
            let mut own = slots.filter(|&at| b[at..].starts_with(b".          \x10"));
            own.find(|&at| first(at) == cluster).unwrap()
        };
        // One in the root in the place of "many": all right. One from another folder is not.
        let v = changed(&b, &[(many + 26, 2, first(slot(&b, b"DATA       ")))]);
        assert!(clean(&v, "many") && names(&v, "many").len() == 2, "{name}");
        let at = itself(first(slot(&b, b"A          ")));
        assert_eq!(&b[at + 64..at + 75], b"B          ", "{name}");
        let v = changed(&b, &[(many + 26, 2, first(at + 64))]);
        assert_eq!(names(&v, "many"), ["c"], "{name}");
        assert_eq!(list_error(&v, "many"), damaged, "{name}");
        // The numbers of these entries themselves.
        for at in [itself(first(many)), itself(first(many)) + 32] {
            let v = changed(&b, &[(at + 26, 2, first(at) + 1)]);
            assert_eq!(names(&v, "many").len(), 300, "{name}");
            assert_eq!(list_error(&v, "many"), damaged, "{name}");
        }
        // Below the root, and with the number of FAT32's root, as some write it.
        assert!(clean(&open(name), "a/b/c"), "{name}");
        if name == "fat32" {
            let v = changed(&b, &[(itself(first(many)) + 32 + 26, 2, 2)]);
            assert!(clean(&v, "many"), "{name}");
        }
    }
}

/// The root folder has no such entries: with nothing in it, the rest of the volume tells.
#[test]
fn fat_root_folder_of_zeros() {
    let damaged = Some(Error::Corrupt("where the folders of a FAT volume are"));
    for name in FATS {
        let mut b = image(name);
        let root = slot(&b, b"MANY       ") / 512 * 512;
        b[root..root + 512].fill(0);
        let v = open_disk(Disk::of(b.clone()));
        assert_eq!((names(&v, "").len(), list_error(&v, "")), (0, damaged));
        // An empty volume, with a cluster that is marked as bad.
        let f = fat(&b);
        let (first, bad) = match name {
            "fat32" => (12, 0x0fff_fff7),
            "fat16" => (4, 0xfff7),
            _ => (3, 0x0ff7),
        };
        for table in [f.table, f.table + f.len] {
            b[table + first..table + f.len].fill(0);
            put(&mut b, table + 3 * first, 4, bad);
        }
        assert_eq!(list_error(&open_disk(Disk::of(b)), ""), None, "{name}");
    }
}

/// What damage makes of an entry: a file is not left out as something else.
#[test]
fn fat_files_that_look_like_something_else() {
    let damaged = Some(Error::Corrupt("the entries of a folder"));
    for name in FATS {
        let b = image(name);
        let (empty, big) = (slot(&b, b"EMPTY      "), slot(&b, b"BIG     BIN"));
        // With the attributes of a piece of a long name, and of a label.
        for (at, attributes) in [(empty, 0x0f), (big, 0x0f), (empty, 0x08), (big, 0x28)] {
            let v = changed(&b, &[(at + 11, 1, attributes)]);
            let found = names(&v, "data");
            assert_eq!(found.len(), 2, "{name}: {attributes:x}: {found:?}");
            assert_eq!(list_error(&v, "data"), damaged, "{name}");
            assert!(read_path(&v, BIG).unwrap() == pattern(300_000), "{name}");
        }
        // Also with a cluster whose number fills the other field too, as on a large FAT32.
        if name == "fat32" {
            let v = changed(&b, &[(big + 11, 1, 0x0f), (big + 20, 2, 1)]);
            assert_eq!(names(&v, "data").len(), 2);
            assert_eq!(list_error(&v, "data"), damaged);
        }
        // A label is in the root folder, but has nothing in it.
        let many = slot(&b, b"MANY       ");
        for attributes in [0x08, 0x18] {
            let v = changed(&b, &[(many + 11, 1, attributes)]);
            assert!(names(&v, "").contains(&"many".into()), "{name}");
            assert_eq!(list_error(&v, ""), damaged, "{name}");
        }
        // With the name of the folder itself, or of the one above.
        for text in [b".          ", b"..         "] {
            let mut b = b.clone();
            b[empty..empty + 11].copy_from_slice(text);
            let v = open_disk(Disk::of(b));
            assert_eq!(names(&v, "data").len(), 2, "{name}");
            assert_eq!(list_error(&v, "data"), damaged, "{name}");
        }
        // A long name that ends before it starts: there is the short one.
        let entry = slot(&b, b"IMPORT~1   ");
        let v = changed(&b, &[(entry - 32 + 1, 2, 0)]);
        assert!(names(&v, "").contains(&"IMPORT~1".into()), "{name}");
        // Letters that look like a space, at the end of a short name and in the place of one.
        for (text, want) in [
            (b"FRAG\xff   BIN", "frag\u{a0}.bin"),
            (b"\xff          ", "\u{a0}"),
        ] {
            let mut b = b.clone();
            let readme = slot(&b, b"README  TXT");
            b[readme..readme + 11].copy_from_slice(text);
            let v = open_disk(Disk::of(b));
            let found = names(&v, "");
            assert!(found.contains(&want.into()), "{name}: {found:?}");
            assert!(found.contains(&"frag.bin".into()), "{name}: {found:?}");
            assert_eq!(read_path(&v, want).unwrap(), b"a test volume\n");
        }
    }
}

/// A folder whose chain leads back into itself: listed, and with an error, not without an end.
#[test]
fn fat_folder_without_an_end() {
    for name in WITH_WIDE_TABLES {
        let b = image(name);
        let f = fat(&b);
        let clusters = chain(&b, &f, slot(&b, b"MANY       "));
        let last = f.table + clusters[clusters.len() - 1] as usize * f.entry;
        // Nor may its last part have an end mark, or it ends there.
        let mut b = b.clone();
        let size = open(name).info().block as usize;
        let tables = f.table + 2 * f.len;
        let data = if f.entry == 2 {
            tables + 512 * 32
        } else {
            tables
        };
        let part = data + (clusters[clusters.len() - 1] as usize - 2) * size;
        for i in (part..part + size).step_by(32) {
            if b[i] == 0 {
                b[i] = 0xe5;
            }
        }
        // To its first cluster, that is to its own name for itself; and to the second.
        let e = Some(Error::Corrupt("a folder without an end"));
        let both = |to: u64| [(last, f.entry, to), (last + f.len, f.entry, to)];
        let v = changed(&b, &both(clusters[0]));
        assert_eq!(
            (names(&v, "many").len(), list_error(&v, "many")),
            (300, e),
            "{name}"
        );
        let v = changed(&b, &both(clusters[1]));
        assert_eq!(list_error(&v, "many"), e, "{name}");
        assert_eq!(read_path(&v, "many/file299.txt").unwrap(), b"file 299\n");
        let missing = v.lookup(&v.resolve(&["many"]).unwrap(), "nothing");
        assert_eq!(missing.err(), e, "{name}");
        // One that fills its last cluster has no end mark either, and no error.
        let v = open_disk(Disk::of(b));
        assert_eq!(
            (names(&v, "many").len(), list_error(&v, "many")),
            (300, None)
        );
    }
}

const FATS: [&str; 4] = ["fat12", "fat12-4k", "fat16", "fat32"];

/// A folder has a cluster, its own name for itself at the start, and nothing after its end.
#[test]
fn fat_folder_that_lost_a_part() {
    let damaged = Some(Error::Corrupt("the entries of a folder"));
    for name in FATS {
        let b = image(name);
        let (many, big) = (slot(&b, b"MANY       "), slot(&b, b"BIG     BIN"));
        let v = changed(&b, &[(many + 26, 2, 0), (many + 20, 2, 0)]);
        assert_eq!(
            (names(&v, "many").len(), list_error(&v, "many")),
            (0, damaged)
        );
        // It leads to a file.
        let v = changed(&b, &[(many + 26, 2, get(&b, big + 26, 2))]);
        assert_eq!(list_error(&v, "many"), damaged, "{name}");
        // Its first entry is another's.
        let itself = (0..b.len()).step_by(32).find(|&at| {
            b[at..].starts_with(b".          \x10") && b[at + 26..][..2] == b[many + 26..][..2]
        });
        let v = changed(&b, &[(itself.unwrap(), 1, u64::from(b'X'))]);
        let found = (names(&v, "many").len(), list_error(&v, "many"));
        assert_eq!(found, (301, damaged), "{name}");
        // An end mark where a name was, or only zeros: those after it are there.
        let at = slot(&b, b"FILE150 TXT");
        for n in [1, 32] {
            let mut b = b.clone();
            b[at..at + n].fill(0);
            let v = open_disk(Disk::of(b));
            let found = names(&v, "many");
            assert!(found.len() == 299 && !found.contains(&"file150.txt".into()));
            assert_eq!(list_error(&v, "many"), damaged, "{name}");
            assert_eq!(read_path(&v, "many/file299.txt").unwrap(), b"file 299\n");
        }
        // The same of the last one: there is nothing after it, and an empty folder is one too.
        let at = slot(&b, b"DEEP    TXT");
        let v = changed(&b, &[(at, 1, 0)]);
        assert_eq!(list_error(&v, "a/b/c/d"), damaged, "{name}");
        let mut b = b.clone();
        b[at..at + 32].fill(0);
        let v = open_disk(Disk::of(b));
        let empty = (names(&v, "a/b/c/d").len(), list_error(&v, "a/b/c/d"));
        assert_eq!(empty, (0, None), "{name}");
    }
}

/// A bad sector of a folder costs the names in it, not those next to it; and a long name that
/// was cut in two by it is not put together from what is on both sides.
#[test]
fn fat_folder_with_a_bad_sector() {
    for name in FATS {
        let b = image(name);
        let all = names(&open(name), "many");
        let inside = |at: usize| -> Vec<String> {
            let slots = b[at..at + 512]
                .chunks(32)
                .filter(|e| e.starts_with(b"FILE"));
            let names = slots.map(|e| format!("file{}.txt", String::from_utf8_lossy(&e[4..7])));
            names.collect()
        };
        let with_bad = |b: &[u8], at: usize| {
            let mut disk = Disk::of(b.to_vec());
            disk.bad = vec![at as u64 / 512];
            let v = open_disk(disk);
            assert_eq!(list_error(&v, "many"), Some(Error::Io), "{name}");
            names(&v, "many")
        };
        let at = slot(&b, b"FILE150 TXT") / 512 * 512;
        let lost = inside(at);
        assert!(lost.len() >= 14, "{name}");
        let left: Vec<_> = all.iter().filter(|n| !lost.contains(n)).cloned().collect();
        assert_eq!(with_bad(&b, at), left, "{name}");
        if open(name).info().block < 2048 {
            continue; // the sectors next to it are not of the folder
        }
        // Three sectors of the folder in a row, with files only.
        let row = |at: &usize| {
            let three = [at - 512, *at, at + 512].map(inside).concat();
            three.len() == 48 && all.windows(48).any(|w| w == three)
        };
        let at = (512..b.len() - 512).step_by(512).find(row).unwrap();
        let entry = slot(&b, b"IMPORT~1   ");
        let mut b = b.clone();
        b.copy_within(entry - 64..entry - 32, at - 32);
        b.copy_within(entry - 32..entry + 32, at + 512);
        let found = with_bad(&b, at);
        assert!(found.contains(&"IMPORT~1".into()), "{name}: {found:?}");
        assert!(!found.contains(&"Important Documents".into()), "{name}");
    }
}

/// The pieces of a long name say in which order they go and which entry they belong to: if that
/// does not fit, they are left over from another file, and the short name counts.
#[test]
fn fat_long_names_of_others() {
    for name in ["fat12", "fat16", "fat32"] {
        let b = image(name);
        let long = "Important Documents";
        assert!(names(&open(name), "").contains(&long.into()), "{name}");
        // Two pieces come before the entry, the last one first.
        let entry = slot(&b, b"IMPORT~1   ");
        let pieces = [entry - 64, entry - 32];
        assert_eq!([b[pieces[0]], b[pieces[1]]], [0x42, 1], "{name}");
        for change in [
            vec![(pieces[1] + 13, 1, u64::from(!b[entry - 32 + 13]))],
            pieces.map(|p| (p + 13, 1, u64::from(!b[p + 13]))).to_vec(),
            vec![(pieces[1], 1, 2)],
            vec![(pieces[0], 1, 0x43)],
            vec![(pieces[0], 1, 0xe5)],
        ] {
            let v = changed(&b, &change);
            let found = names(&v, "");
            assert!(
                found.contains(&"IMPORT~1".into()) && !found.iter().any(|n| n.starts_with("Imp")),
                "{name}: {change:?}: {found:?}"
            );
            let note = read_path(&v, "IMPORT~1/note.txt");
            assert_eq!(note.unwrap(), b"hello from the test volume\n");
        }
        // The entry comes too soon: another one, the same, in the place of the first piece.
        let mut b = b.clone();
        b.copy_within(entry..entry + 32, pieces[1]);
        let found = names(&open_disk(Disk::of(b)), "");
        let short = found.iter().filter(|n| *n == "IMPORT~1").count();
        assert_eq!((short, found.len()), (2, names(&open(name), "").len() + 1));
    }
}

/// A date that cannot be is no date, not the first or the last of a month.
#[test]
fn fat_dates_that_cannot_be() {
    let b = image("fat32");
    let s = slot(&b, b"BIG     BIN");
    let date = |month: u64, day: u64| 46 << 9 | month << 5 | day;
    assert_eq!(get(&b, s + 24, 2), date(1, 2));
    for (month, day, known) in [
        (1, 0, false),
        (0, 2, false),
        (13, 2, false),
        (12, 31, true),
        (1, 1, true),
    ] {
        let v = changed(&b, &[(s + 24, 2, date(month, day))]);
        let modified = v.resolve(&split(BIG)).unwrap().modified;
        assert_eq!(modified != 0, known, "{month}, {day}");
    }
}

/// Times are kept in two seconds, and the time a file was made too.
#[test]
fn when_files_were_made() {
    const DAY: u64 = 86400 * 1_000_000_000;
    let made = |v: &Volume<Disk>, p: &str| v.resolve(&split(p)).unwrap().created;
    assert_eq!(made(&open("ntfs"), "readme.txt"), STAMP - DAY);
    let b = image("fat32");
    let s = slot(&b, b"BIG     BIN");
    // 2026-01-01, at the time of the last change.
    let (time, date) = (get(&b, s + 22, 2), get(&b, s + 24, 2));
    let v = changed(&b, &[(s + 14, 2, time), (s + 16, 2, date - 1)]);
    assert_eq!(made(&v, BIG), STAMP - DAY);
}

/// A bad sector where another file system would have something does not matter.
#[test]
fn bad_sectors_before_the_volume_is_known() {
    let with = |name: &str, bad: &[u64]| {
        let mut disk = Disk::new(name);
        disk.bad = bad.to_vec();
        Volume::open(disk, Options::default())
    };
    for (name, bad) in [
        ("ntfs", 2),
        ("ntfs", 3),
        ("fat32", 2),
        ("ext2", 0),
        ("ext4", 1),
    ] {
        let v = with(name, &[bad]).unwrap_or_else(|e| panic!("{name}: {bad}: {e:?}"));
        assert!(read_path(&v, BIG).unwrap() == pattern(300_000), "{name}");
    }
    for (name, bad) in [("ntfs", 0), ("fat32", 0), ("fat16", 0), ("ext4", 2)] {
        assert_eq!(with(name, &[bad]).err(), Some(Error::Io), "{name}");
    }
}

/// What a listing shows of each file is in the folder, but for ext, and is taken from there.
#[test]
fn listing_reads_the_folder_only() {
    for (name, _) in IMAGES.iter().filter(|i| !i.0.starts_with("ext")) {
        let v = open(name);
        let dir = v.resolve(&["many"]).unwrap();
        v.source().read();
        list(&v, &dir).unwrap();
        let n = v.source().read();
        assert!(n < 80 << 10, "{name}: {n} bytes for 300 files");
    }
}

/// A volume that is larger than the disk it is on may be spread over others: what is read from
/// one of them would be wrong.
#[test]
fn volumes_larger_than_their_disk() {
    for name in ["ext2", "ext4", "ntfs"] {
        let b = image(name);
        let mut last = Vec::new();
        for n in [b.len() / 2, b.len() - 4096, b.len()] {
            let r = Volume::open(Disk::of(b[..n].to_vec()), Options::default());
            last.push(r.err());
        }
        let larger = Error::Unsupported("a volume larger than its partition (part of a RAID?)");
        assert_eq!(last, [Some(larger), Some(larger), None], "{name}");
    }
    // One as large as its disk is not larger. NTFS leaves a sector after it.
    let mut b = image("ntfs");
    b.truncate(get(&b, 40, 8) as usize * 512);
    assert!(read_path(&open_disk(Disk::of(b)), BIG).unwrap() == pattern(300_000));
}

/// The boot sector has a label and a mark of use if it says so; the oldest have code there.
#[test]
fn fat_what_the_boot_sector_says() {
    for (name, status) in [("fat12", 37), ("fat32", 65)] {
        let mut b = image(name);
        let info = |b: &[u8]| {
            let v = open_disk(Disk::of(b.to_vec()));
            (v.info().label.clone(), v.info().dirty)
        };
        // Without the entry of the root folder.
        let label = if name == "fat12" {
            "SORAFAT12"
        } else {
            "SORAFAT32"
        };
        let folders = fat(&b).table;
        let at = folders
            + slot(
                &b[folders..],
                format!("{label}  ").as_bytes().try_into().unwrap(),
            );
        b[at] = 0xe5;
        b[status] = 1;
        assert_eq!(info(&b), (label.into(), true), "{name}");
        assert_eq!(b[status + 1], 0x29);
        for (signature, marked) in [(0x28, true), (0, false)] {
            b[status + 1] = signature;
            assert_eq!(info(&b), (String::new(), marked), "{name}: {signature:x}");
        }
        b[status + 1] = 0x29;
        b[status + 6..status + 17].copy_from_slice(b"NO NAME    ");
        assert_eq!(info(&b), (String::new(), true), "{name}");
    }
}

/// What the terminal takes for a command does not get there by the label of a disk.
#[test]
fn labels_are_safe() {
    let mut b = image("fat32");
    // Not the one in the boot sector: the root folder's.
    let folders = fat(&b).table;
    let at = folders + slot(&b[folders..], b"SORAFAT32  ");
    assert_eq!(b[at + 11] & 0x3f, 0x08);
    b[at..at + 11].copy_from_slice(b"MEU\x1b[2J/HD ");
    let v = open_disk(Disk::of(b));
    assert_eq!(v.info().label, "MEU\u{fffd}[2J\u{fffd}HD");
}
