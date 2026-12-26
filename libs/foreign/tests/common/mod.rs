//! The volumes made by `fixtures/make.sh`, and what they hold.
#![allow(dead_code)]

use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;

use sora_foreign::{Entry, Error, Hint, Kind, Object, Options, Result, Source, Volume};

/// 2026-01-02 03:04:06 UTC, when every file was changed.
pub const STAMP: u64 = 1_767_323_046_000_000_000;

pub const IMAGES: [(&str, &[u8]); 11] = [
    ("fat12", include_bytes!("../../fixtures/fat12.img.gz")),
    ("fat12-4k", include_bytes!("../../fixtures/fat12-4k.img.gz")),
    ("fat16", include_bytes!("../../fixtures/fat16.img.gz")),
    ("fat32", include_bytes!("../../fixtures/fat32.img.gz")),
    ("fat32-4k", include_bytes!("../../fixtures/fat32-4k.img.gz")),
    ("ext2", include_bytes!("../../fixtures/ext2.img.gz")),
    ("ext2-old", include_bytes!("../../fixtures/ext2-old.img.gz")),
    ("ext4", include_bytes!("../../fixtures/ext4.img.gz")),
    ("ext4-1k", include_bytes!("../../fixtures/ext4-1k.img.gz")),
    (
        "ext4-groups",
        include_bytes!("../../fixtures/ext4-groups.img.gz"),
    ),
    ("ntfs", include_bytes!("../../fixtures/ntfs.img.gz")),
];

/// The volumes with links and odd files.
pub const EXT: [&str; 2] = ["ext2", "ext4"];
/// Those with a file in 700 pieces.
pub const WITH_PIECES: [&str; 4] = ["ext2", "ext4", "ext4-1k", "ntfs"];

pub fn image(name: &str) -> Vec<u8> {
    let (_, gz) = IMAGES.iter().find(|i| i.0 == name).unwrap();
    unpack(gz)
}

/// Of FAT16, with only the folder `Important Documents` and, after it, what others have in `many`.
pub fn files_in_root() -> Vec<u8> {
    unpack(include_bytes!("../../fixtures/fat16-root.img.gz"))
}

/// Of FAT16, with only one table, as long as can be, and little in it.
pub fn one_table() -> Vec<u8> {
    unpack(include_bytes!("../../fixtures/fat16-one.img.gz"))
}

fn unpack(gz: &[u8]) -> Vec<u8> {
    sora_flate::gzip::decompress(gz, 64 << 20).unwrap()
}

/// A disk in memory that can have bad sectors and notes what is read.
#[derive(Default)]
pub struct Disk {
    pub bytes: Vec<u8>,
    /// What it has after `bytes`: a block that repeats, or nothing that can be read.
    pub more: u64,
    pub filler: Vec<u8>,
    pub bad: Vec<u64>,
    pub reads: RefCell<Vec<(u64, usize)>>,
    /// Requests it could not serve.
    pub failed: Cell<u32>,
}

impl Disk {
    pub fn new(name: &str) -> Disk {
        Disk::of(image(name))
    }
    pub fn of(bytes: Vec<u8>) -> Disk {
        Disk {
            bytes,
            ..Default::default()
        }
    }
    /// Bytes read since the last call.
    pub fn read(&self) -> u64 {
        self.reads.take().iter().map(|r| r.1 as u64).sum()
    }
}

impl Source for Disk {
    fn size(&self) -> u64 {
        self.bytes.len() as u64 + self.more
    }
    fn read_at(&self, at: u64, buf: &mut [u8]) -> Result<()> {
        let end = at.checked_add(buf.len() as u64).ok_or(Error::Io)?;
        let len = self.bytes.len() as u64;
        if at >= len && end <= self.size() && !self.filler.is_empty() {
            for (i, b) in (at - len..).zip(buf) {
                *b = self.filler[(i % self.filler.len() as u64) as usize];
            }
            return Ok(());
        }
        if end > len
            || self
                .bad
                .iter()
                .any(|&s| s * 512 < end && at < (s + 1) * 512)
        {
            self.failed.set(self.failed.get() + 1);
            buf.fill(0xa5); // whatever is left there is not to be used
            return Err(Error::Io);
        }
        self.reads.borrow_mut().push((at, buf.len()));
        buf.copy_from_slice(&self.bytes[at as usize..end as usize]);
        Ok(())
    }
}

/// Makes a volume of ext4 one without checksums of its structures.
pub fn without_sums(b: &mut [u8]) {
    if b[1024 + 56..][..2] == [0x53, 0xef] {
        b[1024 + 101] &= !4;
    }
}

pub fn open(name: &str) -> Volume<Disk> {
    open_disk(Disk::new(name))
}

pub fn open_disk(disk: Disk) -> Volume<Disk> {
    Volume::open(disk, Options::default()).unwrap()
}

pub fn list<S: Source>(v: &Volume<S>, dir: &Object) -> Result<Vec<Entry>> {
    let mut out = Vec::new();
    v.read_dir(dir, 0, &mut |e, _| {
        out.push(e);
        true
    })?;
    Ok(out)
}

pub fn read_all<S: Source>(v: &Volume<S>, o: &Object, chunk: usize) -> Result<Vec<u8>> {
    let (mut out, mut hint, mut buf) = (Vec::new(), Hint::default(), vec![0u8; chunk]);
    loop {
        match v.read(o, &mut hint, out.len() as u64, &mut buf)? {
            0 => return Ok(out),
            n => out.extend_from_slice(&buf[..n]),
        }
    }
}

/// All that a file gives, and why it ends, if not because that is all.
pub fn read_on<S: Source>(v: &Volume<S>, path: &str) -> (Vec<u8>, Option<Error>) {
    let o = v.resolve(&split(path)).unwrap();
    let (mut out, mut hint, mut buf) = (Vec::new(), Hint::default(), vec![0u8; 65536]);
    loop {
        match v.read(&o, &mut hint, out.len() as u64, &mut buf) {
            Ok(0) => return (out, None),
            Ok(n) => out.extend_from_slice(&buf[..n]),
            Err(e) => return (out, Some(e)),
        }
    }
}

pub fn split(path: &str) -> Vec<&str> {
    path.split('/').collect()
}

pub fn read_path<S: Source>(v: &Volume<S>, path: &str) -> Result<Vec<u8>> {
    read_all(v, &v.resolve(&split(path))?, 65536)
}

pub fn pattern(n: usize) -> Vec<u8> {
    (0..n).map(|i| (i % 251) as u8).collect()
}

pub fn fragmented() -> Vec<u8> {
    (0..60000).map(|i| (i * 7 % 253) as u8).collect()
}

/// `data/pieces.bin` of the volume `name`, whose every other 4 KiB (or 1 KiB) are a hole.
pub fn pieces(name: &str) -> Vec<u8> {
    let piece = if name == "ext4-1k" { 1024 } else { 4096 };
    let mut out = Vec::new();
    for k in 0..700u32 {
        out.resize(k as usize * 2 * piece, 0);
        out.extend(k.to_le_bytes().repeat(piece / 4));
    }
    out
}

/// The files that every volume has.
pub fn tree() -> BTreeMap<String, Vec<u8>> {
    let mut t = BTreeMap::new();
    let mut put = |p: &str, d: &[u8]| {
        t.insert(p.to_string(), d.to_vec());
    };
    put("readme.txt", b"a test volume\n");
    put(
        "Important Documents/note.txt",
        b"hello from the test volume\n",
    );
    put(
        "Important Documents/relatório.txt",
        "acentuação: ção\n".as_bytes(),
    );
    put("data/big.bin", &pattern(300_000));
    put("data/empty", b"");
    put("a/b/c/d/deep.txt", b"deep\n");
    for i in 0..300 {
        put(
            &format!("many/file{i:03}.txt"),
            format!("file {i:03}\n").as_bytes(),
        );
    }
    t
}

/// xorshift64*.
pub struct Rng(pub u64);

impl Rng {
    pub fn next(&mut self) -> u64 {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        self.0.wrapping_mul(0x2545_f491_4f6c_dd1d)
    }
    pub fn below(&mut self, n: usize) -> usize {
        (self.next() >> 32) as usize % n
    }
}

/// Every file and folder of a volume, by its path; `None` for what is not a regular file.
pub fn walk<S: Source>(v: &Volume<S>) -> BTreeMap<String, Option<Vec<u8>>> {
    fn go<S: Source>(
        v: &Volume<S>,
        dir: &Object,
        at: &str,
        out: &mut BTreeMap<String, Option<Vec<u8>>>,
    ) {
        for e in list(v, dir).unwrap_or_else(|x| panic!("{at}: {x:?}")) {
            let path = format!("{at}{}", e.name);
            let o = v
                .lookup(dir, &e.name)
                .unwrap_or_else(|x| panic!("{path}: {x:?}"));
            assert_eq!((o.kind, o.modified), (e.kind, e.modified), "{path}");
            assert!(out.insert(path.clone(), None).is_none(), "{path} twice");
            match o.kind {
                Kind::Dir => go(v, &o, &(path + "/"), out),
                Kind::File => {
                    assert_eq!(o.size, e.size, "{path}");
                    if let Ok(d) = read_all(v, &o, 65536) {
                        assert_eq!(d.len() as u64, o.size, "{path}");
                        out.insert(path, Some(d));
                    }
                }
                _ => {}
            }
        }
    }
    let mut out = BTreeMap::new();
    go(v, &v.root().unwrap(), "", &mut out);
    out
}
