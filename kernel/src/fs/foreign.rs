//! The disks of other systems, **read only**, below `/disks`: every FAT, ext2/3/4 or NTFS volume
//! ([`sora_foreign`]) of every block device is mounted in a directory named after the device and
//! the volume's label (`/disks/sda3-Windows`, `/disks/nvme0n1p2`). `/disks/volumes.txt` lists
//! all of them, with the reason for those that cannot be read (BitLocker, damage, a file system
//! SORAOS does not know).
//!
//! # Nothing is written
//! [`Slice`], all this module and the library know of a disk, has no way to write one. These
//! partitions are not registered as block devices either, so nothing else in the kernel sees
//! them: the policy that formats a blank data disk ([`super::disk::mount_data`]) cannot reach
//! them.
//!
//! # Boot
//! The disks are looked at when somebody first opens `/disks` or names something in it
//! ([`look`]), not at boot, which they would slow down. Once: no hot-plug.
//!
//! # Locking
//! A volume does not change, so it has no lock but the one around its cache of small reads
//! (structures: tables, folders). It is held while the device reads; large reads go past it.

use alloc::boxed::Box;
use alloc::format;
use alloc::string::String;
use alloc::sync::{Arc, Weak};
use alloc::vec;
use alloc::vec::Vec;
use core::fmt::Write;

use super::{check, perm_of};
use sora_abi::{DirEntry, Stat, StatFs, fs as vfs};
use sora_foreign::{Error as E, Hint, Kind, Object, Options, Source, Volume, identify, part};
use sora_users::{Access, Cred, Gid, Perm};

use super::{FileSystem, Node, dirent, put_name};
use crate::drivers::block::{self, BlockDevice};
use crate::drivers::partition;
use crate::object::vmo::Vmo;
use crate::object::{Error, KResult};
use crate::sync::{Mutex, SpinLock};
use crate::{bootargs, warn};

/// The file of [`vfs::DISKS`] that lists the volumes.
const LIST: &str = "volumes.txt";

/// Bytes per line of a volume's cache (one request of the device), and lines it has at most.
const LINE: usize = 16 << 10;
const LINES: usize = 64;
/// Most volumes mounted: each may use a cache.
const MAX_VOLUMES: usize = 32;

// ---- a part of a disk

/// A disk, or a part of one, that can only be read.
struct Slice {
    dev: Arc<dyn BlockDevice>,
    /// In bytes.
    start: u64,
    len: u64,
    cache: Mutex<Cache>,
}

#[derive(Default)]
struct Cache {
    lines: Vec<Line>,
    /// Counts uses: the line whose last one is the oldest makes room.
    clock: u64,
}

struct Line {
    number: u64,
    used: u64,
    bytes: Box<[u8]>,
}

impl Slice {
    fn new(dev: &Arc<dyn BlockDevice>, start: u64, len: u64) -> Slice {
        Slice {
            dev: dev.clone(),
            start,
            len,
            cache: Mutex::new(Cache::default()),
        }
    }

    fn whole(dev: &Arc<dyn BlockDevice>) -> Slice {
        Slice::new(dev, 0, dev.num_blocks() * dev.block_size() as u64)
    }

    fn read(&self, at: u64, buf: &mut [u8]) -> sora_foreign::Result<()> {
        block::read_bytes(&*self.dev, self.start + at, buf).map_err(|_| E::Io)
    }

    /// Line `number` of the cache, read if it is not there.
    fn line<'a>(&self, cache: &'a mut Cache, number: u64) -> sora_foreign::Result<&'a [u8]> {
        cache.clock += 1;
        let i = match cache.lines.iter().position(|l| l.number == number) {
            Some(i) => i,
            None => {
                let i = match cache.lines.len() {
                    n if n < LINES => {
                        cache.lines.push(Line {
                            number: u64::MAX,
                            used: 0,
                            bytes: vec![0; LINE].into(),
                        });
                        n
                    }
                    _ => (0..LINES).min_by_key(|&i| cache.lines[i].used).unwrap_or(0),
                };
                let line = &mut cache.lines[i];
                line.number = u64::MAX; // until it is read
                let at = number * LINE as u64;
                let n = (self.len - at).min(LINE as u64) as usize;
                self.read(at, &mut line.bytes[..n])?;
                line.number = number;
                i
            }
        };
        cache.lines[i].used = cache.clock;
        Ok(&cache.lines[i].bytes)
    }
}

impl Source for Slice {
    fn size(&self) -> u64 {
        self.len
    }

    fn read_at(&self, at: u64, buf: &mut [u8]) -> sora_foreign::Result<()> {
        if at
            .checked_add(buf.len() as u64)
            .is_none_or(|end| end > self.len)
        {
            return Err(E::Corrupt("a place outside the volume"));
        }
        if buf.len() >= LINE {
            return self.read(at, buf);
        }
        let mut cache = self.cache.lock();
        let mut done = 0;
        while done < buf.len() {
            let at = at + done as u64;
            let (number, skip) = (at / LINE as u64, (at % LINE as u64) as usize);
            let n = (LINE - skip).min(buf.len() - done);
            let part = &mut buf[done..done + n];
            match self.line(&mut cache, number) {
                Ok(line) => part.copy_from_slice(&line[skip..skip + n]),
                // The bad sector may be in another part of the line.
                Err(_) => self.read(at, part)?,
            }
            done += n;
        }
        Ok(())
    }
}

// ---- a volume

/// A mounted volume of another system.
struct ForeignFs {
    me: Weak<ForeignFs>,
    /// Its type and device, as `df` shows them (`ntfs sda3`).
    name: String,
    volume: Volume<Slice>,
    root: Object,
    /// Reasons already logged: each once.
    told: SpinLock<Vec<&'static str>>,
}

impl ForeignFs {
    fn new(device: &str, volume: Volume<Slice>, root: Object) -> Arc<ForeignFs> {
        Arc::new_cyclic(|me| ForeignFs {
            me: me.clone(),
            name: format!("{} {}", volume.info().fs, device),
            volume,
            root,
            told: SpinLock::new(Vec::new()),
        })
    }

    /// The system call error for `e`; the log has the reason a number cannot tell.
    fn error(&self, e: E) -> Error {
        let reason = match e {
            E::Corrupt(what) => Some(("damaged:", what)),
            E::Unsupported(what) => Some(("cannot read", what)),
            _ => None,
        };
        if let Some((how, what)) = reason {
            let mut told = self.told.lock();
            let new = !told.contains(&what);
            if new {
                told.push(what);
            }
            drop(told);
            if new {
                warn!("disks: {}: {} {}", self.name, how, what);
            }
        }
        match e {
            E::Io | E::Corrupt(_) => Error::IO,
            E::Unsupported(_) | E::Unknown => Error::UNSUPPORTED,
            E::NotFound => Error::NOT_FOUND,
            E::NotDir => Error::NOT_DIR,
            E::IsDir => Error::IS_DIR,
            E::Loop => Error::LIMIT,
            E::NoMemory => Error::NO_MEMORY,
        }
    }

    fn node(&self, object: Object) -> Arc<dyn Node> {
        Arc::new(ForeignNode {
            fs: self.me.upgrade().expect("alive while used"),
            object,
            hint: SpinLock::new(Hint::default()),
        })
    }
}

impl FileSystem for ForeignFs {
    fn root(&self) -> Arc<dyn Node> {
        self.node(self.root.clone())
    }

    fn name(&self) -> &str {
        &self.name
    }

    fn read_only(&self) -> bool {
        true
    }

    /// Follows symbolic links, within the volume. The owners written on the disk mean nothing
    /// here: all of it is root's and the administrators'.
    fn walk(&self, cred: &Cred, comps: &[&str]) -> KResult<Arc<dyn Node>> {
        if !comps.is_empty() {
            check(cred, &perm_for(Kind::Dir), vfs::KIND_DIR, Access::EXEC)?;
        }
        let object = self.volume.resolve(comps).map_err(|e| self.error(e))?;
        Ok(self.node(object))
    }

    fn statfs(&self) -> KResult<StatFs> {
        let info = self.volume.info();
        let free = self.volume.free_blocks().map_err(|e| self.error(e))?;
        let mut s = StatFs {
            block_size: info.block,
            flags: vfs::FLAG_READ_ONLY,
            total_blocks: info.blocks,
            free_blocks: free,
            ..StatFs::default()
        };
        put_name(&mut s.name, &self.name);
        Ok(s)
    }
}

/// Who may read what is below `/disks`.
fn perm_for(kind: Kind) -> Perm {
    let mode = if kind == Kind::Dir { 0o750 } else { 0o640 };
    perm_of(0, Gid::ADMIN.0, mode)
}

/// The size of an object as the system calls give it.
fn size_of(kind: Kind, bytes: u64) -> u64 {
    if kind == Kind::Dir {
        vfs::UNCOUNTED
    } else {
        bytes
    }
}

fn kind_of(k: Kind) -> u32 {
    match k {
        Kind::File => vfs::KIND_FILE,
        Kind::Dir => vfs::KIND_DIR,
        Kind::Link => vfs::KIND_LINK,
        Kind::Other => vfs::KIND_DEVICE,
    }
}

/// A file or folder of a [`ForeignFs`].
struct ForeignNode {
    fs: Arc<ForeignFs>,
    object: Object,
    /// Where the last read ended.
    hint: SpinLock<Hint>,
}

impl Node for ForeignNode {
    fn kind(&self) -> u32 {
        kind_of(self.object.kind)
    }

    fn size(&self) -> u64 {
        size_of(self.object.kind, self.object.size)
    }

    fn ino(&self) -> u64 {
        self.object.id
    }

    fn perm(&self) -> Perm {
        perm_for(self.object.kind)
    }

    fn stat(&self) -> KResult<Stat> {
        let o = &self.object;
        Ok(Stat {
            ino: o.id,
            size: self.size(),
            alloc_bytes: o.size,
            crtime: o.created,
            mtime: o.modified,
            kind: self.kind(),
            mode: self.perm().mode.bits() as u32,
            gid: self.perm().group.0 as u32,
            nlink: o.links,
            ..Stat::default()
        })
    }

    fn lookup(&self, name: &str) -> KResult<Arc<dyn Node>> {
        let object = self.fs.volume.lookup(&self.object, name);
        Ok(self.fs.node(object.map_err(|e| self.fs.error(e))?))
    }

    fn read_at(&self, offset: u64, buf: &mut [u8]) -> KResult<usize> {
        let mut hint = *self.hint.lock();
        let r = self.fs.volume.read(&self.object, &mut hint, offset, buf);
        *self.hint.lock() = hint;
        r.map_err(|e| self.fs.error(e))
    }

    fn readdir(&self, cookie: u64, out: &mut [DirEntry]) -> KResult<(usize, u64)> {
        let (mut n, mut next) = (0, cookie);
        let r = self
            .fs
            .volume
            .read_dir(&self.object, cookie, &mut |e, after| {
                if n < out.len() {
                    let size = size_of(e.kind, e.size);
                    let perm = perm_for(e.kind);
                    out[n] = dirent(&e.name, kind_of(e.kind), size, e.modified, perm);
                    (n, next) = (n + 1, after);
                }
                n < out.len()
            });
        match r {
            // An error after some entries comes back when the next ones are asked for.
            Err(e) if n == 0 => Err(self.fs.error(e)),
            _ => Ok((n, next)),
        }
    }

    fn vmo(&self) -> KResult<Arc<Vmo>> {
        super::snapshot(self)
    }
}

// ---- /disks

/// The directory `/disks` itself: the volumes are mounts below it.
struct DisksFs;

struct Root;

/// `/disks/volumes.txt`.
struct List(Arc<[u8]>);

impl FileSystem for DisksFs {
    fn root(&self) -> Arc<dyn Node> {
        Arc::new(Root)
    }
    fn name(&self) -> &str {
        "disks"
    }
    fn read_only(&self) -> bool {
        true
    }
}

impl Node for Root {
    fn kind(&self) -> u32 {
        vfs::KIND_DIR
    }
    fn perm(&self) -> Perm {
        perm_for(Kind::Dir)
    }
    fn size(&self) -> u64 {
        vfs::UNCOUNTED
    }
    fn lookup(&self, name: &str) -> KResult<Arc<dyn Node>> {
        match name {
            LIST => Ok(Arc::new(List(look()))),
            _ => Err(Error::NOT_FOUND),
        }
    }
    fn readdir(&self, cookie: u64, out: &mut [DirEntry]) -> KResult<(usize, u64)> {
        match out.first_mut() {
            Some(e) if cookie == 0 => {
                let size = look().len() as u64;
                *e = dirent(LIST, vfs::KIND_FILE, size, 0, perm_for(Kind::File));
                Ok((1, 1))
            }
            _ => Ok((0, cookie)),
        }
    }
    /// Before the caller asks which mounts to list.
    fn open(&self) -> KResult<()> {
        look();
        Ok(())
    }
}

impl Node for List {
    fn kind(&self) -> u32 {
        vfs::KIND_FILE
    }
    fn perm(&self) -> Perm {
        perm_for(Kind::File)
    }
    fn size(&self) -> u64 {
        self.0.len() as u64
    }
    fn ino(&self) -> u64 {
        1
    }
    fn read_at(&self, offset: u64, buf: &mut [u8]) -> KResult<usize> {
        let from = usize::try_from(offset)
            .ok()
            .and_then(|o| self.0.get(o..))
            .unwrap_or(&[]);
        let n = from.len().min(buf.len());
        buf[..n].copy_from_slice(&from[..n]);
        Ok(n)
    }
    fn vmo(&self) -> KResult<Arc<Vmo>> {
        super::snapshot(self)
    }
}

/// Mounts [`vfs::DISKS`] (boot).
pub fn init() {
    if !block::devices().is_empty() {
        let _ = super::mount(vfs::DISKS, Arc::new(DisksFs));
    }
}

/// What tells that `dev`, which looks blank to sora-fs, is not: a volume of another system that
/// leaves the start of a disk alone (btrfs: 64 KiB), or sectors that cannot be read where there
/// may be one.
pub fn known(dev: &Arc<dyn BlockDevice>) -> Option<&'static str> {
    let disk = Slice::whole(dev);
    // As far as `identify` looks.
    let mut start = vec![0; disk.len.min(68 << 10) as usize];
    match disk.read(0, &mut start) {
        Ok(()) => identify(&disk),
        Err(_) => Some("sectors that cannot be read"),
    }
}

/// Looks at every disk and mounts the volumes found, the first time; returns the list of them.
pub fn look() -> Arc<[u8]> {
    static FOUND: Mutex<Option<Arc<[u8]>>> = Mutex::new(None);
    let mut found = FOUND.lock();
    if let Some(text) = &*found {
        return text.clone();
    }
    let mut t = Table::default();
    t.row("DEVICE", "SIZE", "TYPE", "LABEL", "STATE");
    for dev in block::devices() {
        // The partitions of SORAOS are devices too, seen already as parts of their disks.
        if !t.devices.iter().any(|d| d == dev.name()) {
            t.disk(&dev);
        }
    }
    let text: Arc<[u8]> = t.text.into_bytes().into();
    *found = Some(text.clone());
    text
}

/// `volumes.txt` in the making.
#[derive(Default)]
struct Table {
    text: String,
    devices: Vec<String>,
    mounted: usize,
}

impl Table {
    fn row(&mut self, device: &str, size: &str, fs: &str, label: &str, state: &str) {
        let _ = writeln!(
            self.text,
            "{device:<12} {size:>9}  {fs:<9} {label:<16} {state}"
        );
    }

    /// The volumes in the partitions of a disk, or the one that fills it.
    fn disk(&mut self, dev: &Arc<dyn BlockDevice>) {
        let whole = Slice::whole(dev);
        // The partitions first: what looks like a volume may be left from an earlier use.
        let table = part::table(&whole, dev.block_size() as u32);
        let table = table.ok().flatten().unwrap_or_default();
        let before = self.mounted;
        if table.parts.is_empty() {
            self.volume(dev.name(), dev, 0, whole.len);
        }
        for p in &table.parts {
            let name = partition::name(dev.name(), p.number as usize);
            self.volume(&name, dev, p.start, p.len);
        }
        match table.broken {
            // Not if the disk is one volume after all.
            Some(what) if !table.parts.is_empty() || self.mounted == before => {
                let state = format!("damaged: {what}; volumes may be missing here");
                self.row(dev.name(), &size(whole.len), "-", "-", &state);
            }
            _ => {}
        }
    }

    /// The volume that fills a part of `dev`: mounts it, or tells why it cannot.
    fn volume(&mut self, name: &str, dev: &Arc<dyn BlockDevice>, start: u64, len: u64) {
        self.devices.push(name.into());
        let size = size(len);
        if super::disk::is_volume(name) {
            return self.row(name, &size, "sora-fs", "-", "a volume of SORAOS");
        }
        // FAT keeps local times.
        let tz_minutes = ["tz", "hosttz"]
            .iter()
            .find_map(|k| bootargs::value(k)?.parse().ok())
            .unwrap_or(0);
        let opened = Volume::open(Slice::new(dev, start, len), Options { tz_minutes });
        let (volume, root) = match opened.and_then(|v| v.root().map(|r| (v, r))) {
            Ok(v) => v,
            Err(why) => {
                let (fs, state) = match why {
                    E::Unknown => match identify(&Slice::new(dev, start, len)) {
                        Some(fs) => (fs, "SORAOS cannot read this type".into()),
                        None => ("-", "nothing SORAOS knows".into()),
                    },
                    E::Corrupt(what) => ("-", format!("damaged: {what}")),
                    E::Unsupported(what) => ("-", format!("SORAOS cannot read {what}")),
                    _ => ("-", "the disk cannot be read".into()),
                };
                return self.row(name, &size, fs, "-", &state);
            }
        };
        let info = volume.info().clone();
        let path = format!("{}/{}", vfs::DISKS, directory(name, &info.label));
        let fs = ForeignFs::new(name, volume, root);
        let state = if self.mounted == MAX_VOLUMES || super::mount(&path, fs).is_err() {
            "not mounted: too many volumes".into()
        } else {
            self.mounted += 1;
            if info.dirty {
                warn!("disks: {}: not shut down cleanly", name);
                format!("{path} (not shut down cleanly: its last changes may be missing)")
            } else {
                path
            }
        };
        let label = if info.label.is_empty() {
            "-"
        } else {
            &info.label
        };
        self.row(name, &size, info.fs, label, &state);
    }
}

/// The name of a volume's directory: its device, which is unique, and its label, which people
/// know it by, without what a shell would trip over.
fn directory(device: &str, label: &str) -> String {
    let safe = |c: char| match c {
        '-' | '_' | '.' => c,
        c if c.is_alphanumeric() => c,
        _ => '_',
    };
    match label {
        "" => device.into(),
        l => format!("{device}-{}", l.chars().map(safe).collect::<String>()),
    }
}

fn size(bytes: u64) -> String {
    match bytes >> 20 {
        0 => format!("{} KiB", bytes >> 10),
        n if n < 10 << 10 => format!("{n} MiB"),
        n => format!("{} GiB", n >> 10),
    }
}

#[cfg(feature = "selftest")]
mod tests {
    use core::sync::atomic::{AtomicUsize, Ordering};

    use super::*;
    use crate::drivers::block::BlockError;

    const SIZE: u64 = 4 << 20;

    fn byte(at: u64) -> u8 {
        (at % 251) as u8
    }

    /// A disk whose byte `i` is `i % 251`, that counts its requests; one block of it is bad.
    /// Nothing may write to it.
    struct Fake {
        block: usize,
        bad: u64,
        requests: AtomicUsize,
    }

    impl BlockDevice for Fake {
        fn name(&self) -> &str {
            "fake"
        }
        fn block_size(&self) -> usize {
            self.block
        }
        fn num_blocks(&self) -> u64 {
            SIZE / self.block as u64
        }
        fn read_only(&self) -> bool {
            false
        }
        fn read_blocks(&self, lba: u64, buf: &mut [u8]) -> Result<(), BlockError> {
            let n = block::check_range(self, lba, buf.len())?;
            self.requests.fetch_add(1, Ordering::Relaxed);
            if (lba..lba + n).contains(&self.bad) {
                return Err(BlockError::Io);
            }
            for (i, b) in buf.iter_mut().enumerate() {
                *b = byte(lba * self.block as u64 + i as u64);
            }
            Ok(())
        }
        fn write_blocks(&self, _: u64, _: &[u8]) -> Result<(), BlockError> {
            panic!("a disk of another system was written")
        }
        fn flush(&self) -> Result<(), BlockError> {
            panic!("a disk of another system was flushed")
        }
    }

    fn fake(block: usize) -> (Arc<Fake>, Arc<dyn BlockDevice>) {
        let f = Arc::new(Fake {
            block,
            bad: SIZE / 2 / block as u64,
            requests: AtomicUsize::new(0),
        });
        (f.clone(), f)
    }

    /// Reads `n` bytes at `at` of a part that starts at byte `start` and checks them.
    fn check(s: &Slice, start: u64, at: u64, n: usize) {
        let mut b = vec![0xffu8; n];
        s.read_at(at, &mut b).unwrap();
        let ok = b.iter().zip(start + at..).all(|(b, i)| *b == byte(i));
        assert!(ok, "{} bytes at {}", n, at);
    }

    crate::ktest!(
        fn small_reads_of_other_disks_are_cached() {
            let start = 1024 * 1024 + 512 * 63; // as partitions of old disks: not on 4 KiB
            for block in [512, 4096] {
                let start = start / block as u64 * block as u64;
                let (f, dev) = fake(block);
                let s = Slice::new(&dev, start, 900 << 10);
                let requests = || f.requests.swap(0, Ordering::Relaxed);
                // One line serves all the small reads in it, two one across their border.
                for at in [0, 1, 4095, 9999, LINE as u64 - 8] {
                    check(&s, start, at, 8);
                }
                assert_eq!(requests(), 1);
                check(&s, start, LINE as u64 - 4, 8);
                assert_eq!(requests(), 1);
                // A large one goes past the cache; it need not start or end with a block.
                let far = 9 * LINE as u64;
                check(&s, start, far + 5, 3 * LINE + 1);
                assert!(requests() <= 3);
                check(&s, start, far + 5, 8);
                assert_eq!(requests(), 1, "it was not kept");
                check(&s, start, 5, 8);
                assert_eq!(requests(), 0);
                // Up to the last byte, and not past it.
                check(&s, start, (900 << 10) - 5, 5);
                for (at, n) in [((900 << 10) - 5, 6), (900 << 10, 1), (u64::MAX, 2)] {
                    let e = s.read_at(at, &mut vec![0; n]);
                    assert_eq!(e, Err(E::Corrupt("a place outside the volume")));
                }
            }
        }
    );

    crate::ktest!(
        fn the_cache_of_other_disks_keeps_what_is_used() {
            let (f, dev) = fake(512);
            let s = Slice::whole(&dev);
            let line = |i: usize| (i * LINE) as u64;
            for i in 0..LINES {
                check(&s, 0, line(i), 4);
            }
            check(&s, 0, line(0), 4); // the first is now the last used
            assert_eq!(f.requests.swap(0, Ordering::Relaxed), LINES);
            check(&s, 0, line(LINES), 4); // takes the place of the second
            check(&s, 0, line(0), 4);
            assert_eq!(f.requests.swap(0, Ordering::Relaxed), 1);
            check(&s, 0, line(1), 4);
            assert_eq!(f.requests.swap(0, Ordering::Relaxed), 1);
            assert_eq!(s.cache.lock().lines.len(), LINES);
        }
    );

    crate::ktest!(
        fn a_bad_block_costs_only_itself() {
            for block in [512u64, 4096] {
                let (_, dev) = fake(block as usize);
                let s = Slice::whole(&dev);
                let bad = SIZE / 2;
                // Around it, in the same line of the cache.
                check(&s, 0, bad - 8, 8);
                check(&s, 0, bad + block, 8);
                for (at, n) in [
                    (bad, 1),
                    (bad + block - 1, 1),
                    (bad - 1, 2),
                    (bad - 9, 40000),
                ] {
                    assert_eq!(s.read_at(at, &mut vec![0; n]), Err(E::Io), "{} {}", at, n);
                }
                check(&s, 0, bad - 8, 8);
            }
        }
    );

    /// A disk of 1 MiB with these bytes at these places, and zeros elsewhere.
    struct Small {
        bytes: Vec<(u64, &'static [u8])>,
        bad: Option<u64>,
    }

    impl BlockDevice for Small {
        fn name(&self) -> &str {
            "small"
        }
        fn block_size(&self) -> usize {
            512
        }
        fn num_blocks(&self) -> u64 {
            2048
        }
        fn read_only(&self) -> bool {
            false
        }
        fn read_blocks(&self, lba: u64, buf: &mut [u8]) -> Result<(), BlockError> {
            let n = block::check_range(self, lba, buf.len())?;
            if self.bad.is_some_and(|b| (lba..lba + n).contains(&b)) {
                return Err(BlockError::Io);
            }
            for (at, b) in (lba * 512..).zip(buf) {
                let there = self.bytes.iter().find_map(|(from, bytes)| {
                    let i = at.checked_sub(*from)?;
                    bytes.get(i as usize)
                });
                *b = there.copied().unwrap_or(0);
            }
            Ok(())
        }
        fn write_blocks(&self, _: u64, _: &[u8]) -> Result<(), BlockError> {
            Err(BlockError::ReadOnly)
        }
        fn flush(&self) -> Result<(), BlockError> {
            Ok(())
        }
    }

    crate::ktest!(
        // A disk that starts with zeros may still hold a volume: it must not be formatted. One
        // that cannot read a block may too.
        fn a_volume_that_looks_blank_is_known() {
            let bytes: &'static [u8] = b"_BHRfS_M";
            let btrfs = vec![(0x10040, bytes)];
            let unread = Some("sectors that cannot be read");
            for (bytes, bad, want) in [
                (btrfs, None, Some("btrfs")),
                (vec![], Some(0x10000 / 512), unread),
                (vec![], Some(500), None),
                (vec![], None, None),
            ] {
                let dev: Arc<dyn BlockDevice> = Arc::new(Small { bytes, bad });
                let probe = sora_fs::probe(&super::super::disk::KDev(dev.clone()));
                assert_eq!(probe.ok(), Some(sora_fs::Probe::Blank));
                assert_eq!(known(&dev), want);
            }
        }
    );

    /// An empty FAT12 volume of 64 sectors, from byte `at` of a disk on.
    fn fat(at: u64) -> [(u64, &'static [u8]); 3] {
        const BOOT: [u8; 24] = [
            0xeb, 0x3c, 0x90, b'S', b'O', b'R', b'A', b'O', b'S', b' ', b' ', //
            0, 2, // bytes per sector
            1, // sectors per cluster
            1, 0, // before the table
            1, // table
            16, 0, // entries of the root folder
            64, 0,    // sectors
            0xf8, // media
            1, 0, // sectors of the table
        ];
        [
            (at, &BOOT),
            (at + 510, &[0x55, 0xaa]),
            (at + 512, &[0xf8, 0xff, 0xff]),
        ]
    }

    /// The rows for a disk with these bytes; what it mounted is not mounted any more.
    fn rows(bytes: Vec<(u64, &'static [u8])>, bad: Option<u64>) -> Vec<String> {
        let dev: Arc<dyn BlockDevice> = Arc::new(Small { bytes, bad });
        let mut t = Table::default();
        t.disk(&dev);
        for d in &t.devices {
            let _ = crate::fs::unmount(&format!("{}/{d}", vfs::DISKS));
        }
        t.text.lines().map(String::from).collect()
    }

    crate::ktest!(
        fn damaged_partition_tables_are_told() {
            // Partition 1, a volume, at block 100, and logical ones that start at block 200.
            const TABLE: [u8; 32] = [
                0, 0, 0, 0, 0x01, 0, 0, 0, 100, 0, 0, 0, 64, 0, 0, 0, //
                0, 0, 0, 0, 0x05, 0, 0, 0, 200, 0, 0, 0, 0, 2, 0, 0,
            ];
            // One that says that the disk has a GPT.
            const GPT: [u8; 16] = [0, 0, 0, 0, 0xee, 0, 0, 0, 1, 0, 0, 0, 0xff, 7, 0, 0];
            const END: (u64, &[u8]) = (510, &[0x55, 0xaa]);
            let first = "small1       32 KiB  fat12     -                /disks/small1";
            let first: Vec<&str> = first.split_whitespace().collect();
            let logical = "damaged: the list of logical partitions; volumes may be missing here";
            let gpt =
                "damaged: the partition table (GPT) and its copy; volumes may be missing here";

            let mut with_table = fat(100 * 512).to_vec();
            with_table.extend([(446, &TABLE as &[u8]), END]);
            let got = rows(with_table.clone(), Some(200));
            assert_eq!(got.len(), 2, "{:?}", got);
            assert_eq!(got[0].split_whitespace().collect::<Vec<_>>(), first);
            assert!(got[1].starts_with("small ") && got[1].ends_with(logical));
            // The end of the list is there, with no partition: none are missing.
            with_table.push((200 * 512 + 510, &[0x55, 0xaa]));
            assert_eq!(rows(with_table, None), got[..1]);

            let got = rows(vec![(446, &GPT), END], None);
            assert!(got[1].ends_with(gpt), "{:?}", got);
            // Unless the disk is one volume after all.
            let mut whole = vec![(446, &GPT as &[u8])];
            whole.extend(fat(0));
            let got = rows(whole, None);
            assert!(
                got.len() == 1 && got[0].ends_with("/disks/small"),
                "{:?}",
                got
            );
        }
    );

    crate::ktest!(
        fn too_many_volumes_are_told() {
            let bytes = fat(0).to_vec();
            let dev: Arc<dyn BlockDevice> = Arc::new(Small { bytes, bad: None });
            let mut t = Table::default();
            for i in 0..=MAX_VOLUMES {
                t.volume(&format!("small{i}"), &dev, 0, 32 << 10);
            }
            for i in 0..MAX_VOLUMES {
                crate::fs::unmount(&format!("{}/small{i}", vfs::DISKS)).expect("it was mounted");
            }
            let last = format!("{}/small{MAX_VOLUMES}", vfs::DISKS);
            assert!(crate::fs::unmount(&last).is_err());
            assert!(t.text.ends_with(" not mounted: too many volumes\n"));
            assert_eq!(t.text.matches("too many").count(), 1);
        }
    );

    crate::ktest!(
        fn names_of_volumes() {
            assert_eq!(directory("sda3", ""), "sda3");
            assert_eq!(directory("sda3", "Windows"), "sda3-Windows");
            assert_eq!(
                directory("usb0p1", "Meu HD / caf\u{e9}"),
                "usb0p1-Meu_HD___caf\u{e9}"
            );
            assert_eq!(directory("sdb1", ".."), "sdb1-..");
            assert_eq!(
                (size(700 << 10), size(3 << 20)),
                ("700 KiB".into(), "3 MiB".into())
            );
            assert_eq!(size(500 << 30), "500 GiB");
        }
    );
}
