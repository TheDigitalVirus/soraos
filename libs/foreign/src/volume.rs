//! One face for every file system: what the kernel mounts. A format says how to go through a
//! folder and how to read a file ([`Format`]); names, links and damage are the same for all.

use alloc::borrow::Cow;
use alloc::boxed::Box;
use alloc::string::String;
use alloc::sync::Arc;
use alloc::vec::Vec;
use core::cell::Cell;
use core::sync::atomic::{AtomicU64, Ordering::Relaxed};

use crate::bytes::{add, push};
use crate::name::{self, Name};
use crate::{Error, Result, Source, ext, fat, ntfs};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    File,
    Dir,
    /// A symbolic link (on NTFS also a junction).
    Link,
    /// A device, a pipe, a socket: nothing to read.
    Other,
}

/// What a volume says about itself.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Info {
    /// `fat12`, `fat16`, `fat32`, `ext2`, `ext3`, `ext4` or `ntfs`.
    pub fs: &'static str,
    pub label: String,
    /// Bytes per block or cluster, and how many there are.
    pub block: u32,
    pub blocks: u64,
    /// It was not shut down cleanly: the last changes may be missing or half done.
    pub dirty: bool,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct Options {
    /// Minutes to add to UTC for the local time: FAT stores local times.
    pub tz_minutes: i32,
}

/// A file or a folder that was looked up.
#[derive(Clone)]
pub struct Object {
    /// Unique in its volume.
    pub id: u64,
    pub kind: Kind,
    /// Bytes; 0 for a folder.
    pub size: u64,
    /// Nanoseconds since 1970, UTC; 0 if unknown.
    pub modified: u64,
    pub created: u64,
    /// Names it has.
    pub links: u32,
    /// Why it may be another file, or not all right, if there is a reason.
    pub(crate) doubt: Option<Error>,
    pub(crate) data: Data,
}

/// Where the bytes of an object are.
#[derive(Clone)]
pub(crate) enum Data {
    /// Not looked at yet: [`Format::complete`] does.
    Unread,
    Fat(fat::Chain),
    Ext(ext::Map),
    Ntfs(Arc<ntfs::Content>),
}

/// A name in a folder.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    pub name: String,
    pub kind: Kind,
    pub size: u64,
    pub modified: u64,
}

/// Where the last read of a file ended, to start the next one from: a FAT file can only be
/// followed from its beginning. Any value is right for any file, only slower.
#[derive(Clone, Copy, Debug, Default)]
pub struct Hint {
    /// Which cluster of which chain (named by its first) was the last one seen.
    pub(crate) chain: u32,
    pub(crate) index: u64,
    pub(crate) cluster: u32,
    /// How far the file was read from its start on, without leaving anything out.
    pub(crate) through: u64,
}

/// An entry of a folder as a format finds it.
pub(crate) struct Found {
    pub name: Name,
    /// The object, as far as the folder tells.
    pub object: Object,
    /// Whether that is enough to list it: its kind, size and time are right.
    pub sure: bool,
    /// The folder says that this is another name, not to be shown, of a file that has one here.
    pub second: bool,
}

/// The damage met while going through a folder.
pub(crate) struct Bad {
    error: Cell<Option<Error>>,
    more: Cell<u32>,
}

impl Bad {
    pub fn new(error: Option<Error>) -> Bad {
        Bad {
            error: Cell::new(error),
            more: Cell::new(MAX_DAMAGED),
        }
    }

    /// Notes a part that cannot be read; an error when there are too many to go on.
    pub fn note(&self, e: Error) -> Result<()> {
        self.mark(e);
        self.more.set(self.more.get().checked_sub(1).ok_or(e)?);
        Ok(())
    }

    /// Notes something that is not as it should be, but costs no time to go on after.
    pub fn mark(&self, e: Error) {
        self.error.set(self.error.get().or(Some(e)));
    }

    /// The first that was noted.
    pub fn error(&self) -> Option<Error> {
        self.error.get()
    }

    /// Whether there were as many as there may be: what can be left out is, from there on.
    fn is_enough(&self) -> bool {
        self.more.get() == 0
    }
}

/// What each file system does.
pub(crate) trait Format: Send + Sync {
    fn root(&self, src: &dyn Source) -> Result<Object>;
    /// Free blocks.
    fn free(&self, src: &dyn Source) -> Result<u64>;
    /// Calls `each` with the entries of `dir` from position `from` (0: the first; else one it
    /// gave) on, and with the position after each, until it returns false. A part that cannot be
    /// read is left out and [noted](Bad::note).
    fn scan(
        &self,
        src: &dyn Source,
        dir: &Object,
        from: u64,
        bad: &Bad,
        each: &mut dyn FnMut(Found, u64) -> bool,
    ) -> Result<()>;
    /// The whole object of a [`Found`] in `dir`.
    fn complete(&self, src: &dyn Source, dir: &Object, found: &Found) -> Result<Object>;
    /// Whether a name in `dir` is really a [second](Found::second) one: the file says so too.
    fn is_second(&self, _: &dyn Source, _: &Object, _: &Found) -> Result<bool> {
        Ok(false)
    }
    /// Reads at byte `at`; `buf` is not empty and ends within the file.
    fn read(
        &self,
        src: &dyn Source,
        file: &Object,
        hint: &mut Hint,
        at: u64,
        buf: &mut [u8],
    ) -> Result<usize>;
    /// Whether a file ends where its size says, as far as that can be told: an error if there is
    /// more of it, or if a part of it was lost where it read as zeros.
    fn end(&self, _: &dyn Source, _: &Object, _: &Hint) -> Result<()> {
        Ok(())
    }
    /// Where a symbolic link leads, as it is on the disk.
    fn target(&self, src: &dyn Source, link: &Object) -> Result<Vec<u8>>;
}

pub(crate) const FOREIGN: Error = Error::Corrupt("an object of another volume");
/// All there is was read, but it may not be what it should: a name on the way to it was in a
/// damaged part of a folder.
pub(crate) const DOUBT: Error = Error::Corrupt("a folder on the way to this one");
/// What a folder says of a file and what the file itself says do not go together: it may be
/// another file.
pub(crate) const OTHER: Error = Error::Corrupt("a name that does not fit its file");
/// Reading it would give the data of one disk in the place of another's.
pub(crate) const LARGER: Error =
    Error::Unsupported("a volume larger than its partition (part of a RAID?)");

type Opener<'a> = &'a dyn Fn(&dyn Source) -> Result<(Box<dyn Format>, Info)>;

/// A file system on a [`Source`].
pub struct Volume<S> {
    src: S,
    info: Info,
    format: Box<dyn Format>,
    /// Whether names that differ only in case are the same.
    fold: bool,
    /// Where the last search in a folder found its entry (folders share them by number). A
    /// program asks about a file and then opens it, and goes on with the next one listed, so
    /// what is looked for is most often right there, and copying a large folder does not go
    /// through all of it for each file. Any value is right, only slower.
    starts: [AtomicU64; SLOTS],
    /// What [`Volume::has_utf8`] found, for the folder it says; 0: nothing yet.
    utf8: [AtomicU64; SLOTS],
    /// Free blocks, once counted; [`UNCOUNTED`] before.
    free: AtomicU64,
}

const UNCOUNTED: u64 = u64::MAX;
const SLOTS: usize = 16;
/// Symbolic links followed in one path.
const MAX_LINKS: u32 = 16;
/// Path components, those of the links included.
const MAX_STEPS: u32 = 4096;
/// Damaged parts of a folder left out before giving up: a disk may take seconds to say that it
/// cannot read a sector.
const MAX_DAMAGED: u32 = 64;
/// Set in a position of a listing after a part that could not be read.
const DAMAGED: u64 = 1 << 63;

/// A component of a path.
enum Step<'a> {
    /// As a listing shows it.
    Shown(&'a str),
    /// As a symbolic link has it.
    Raw(Name),
}

impl Step<'_> {
    fn text(&self) -> &str {
        match self {
            Step::Shown(s) => s,
            Step::Raw(n) => &n.text,
        }
    }
}

impl<S: Source> Volume<S> {
    /// Opens the file system on `src`; [`Error::Unknown`] if it has none this crate reads.
    pub fn open(src: S, options: Options) -> Result<Volume<S>> {
        // ext first: it leaves the first 1024 bytes alone, where an old boot sector of another
        // file system may still be. FAT last: it has no signature.
        let fat = |src: &dyn Source| fat::open(src, options);
        let openers: [Opener; 3] = [&ext::open, &ntfs::open, &fat];
        let mut found = Err(Error::Unknown);
        for open in openers {
            match open(&src) {
                Err(Error::Unknown) => {}
                // What could not be read may not matter to the others.
                Err(Error::Io) => found = Err(Error::Io),
                r => {
                    found = r;
                    break;
                }
            }
        }
        let (format, mut info) = found?;
        info.label = name::clean(&info.label, name::MAX);
        Ok(Volume {
            src,
            fold: !info.fs.starts_with("ext"),
            info,
            format,
            starts: Default::default(),
            utf8: Default::default(),
            free: AtomicU64::new(UNCOUNTED),
        })
    }

    pub fn info(&self) -> &Info {
        &self.info
    }

    /// The disk it was opened on.
    pub fn source(&self) -> &S {
        &self.src
    }

    /// Free blocks. The first time may read a lot (NTFS: a bit for each cluster).
    pub fn free_blocks(&self) -> Result<u64> {
        let known = self.free.load(Relaxed);
        if known != UNCOUNTED {
            return Ok(known);
        }
        let free = self.format.free(&self.src)?;
        self.free.store(free, Relaxed);
        Ok(free)
    }

    pub fn root(&self) -> Result<Object> {
        self.format.root(&self.src)
    }

    /// The name that `name`, found in `dir`, is listed and found by.
    fn shown<'n>(&self, dir: &Object, name: &'n Name) -> Cow<'n, str> {
        name.shown(name.is_latin1() && self.has_utf8(dir))
    }

    /// Whether `dir` has names that a name in Latin-1 next to them may read the same as. It
    /// takes going through all of it, so it is kept for the last few folders.
    fn has_utf8(&self, dir: &Object) -> bool {
        let slot = self.utf8.get(slot(dir));
        // Of each folder one number that says no, and the next, that says yes.
        let no = dir.id.checked_mul(2).and_then(|n| n.checked_add(1));
        let yes = no.and_then(|n| n.checked_add(1));
        match slot.map(|s| s.load(Relaxed)) {
            Some(0) | None => {}
            known if known == no => return false,
            known if known == yes => return true,
            _ => {}
        }
        let mut has = false;
        // What cannot be read is not listed either.
        let _ = self
            .format
            .scan(&self.src, dir, 0, &Bad::new(None), &mut |f, _| {
                has = f.name.is_utf8();
                !has
            });
        if let (Some(slot), Some(known)) = (slot, if has { yes } else { no }) {
            slot.store(known, Relaxed);
        }
        has
    }

    /// The object that a listing of `dir` shows as `name`. A link is not followed.
    pub fn lookup(&self, dir: &Object, name: &str) -> Result<Object> {
        self.find(dir, &Step::Shown(name))
    }

    fn find(&self, dir: &Object, want: &Step) -> Result<Object> {
        let slot = self.starts.get(slot(dir));
        let near = match slot.map_or(0, |s| s.load(Relaxed)) {
            0 => None,
            at => self.search(dir, at, want).ok().flatten().filter(|f| f.2),
        };
        let found = match near {
            None => self.search(dir, 0, want)?,
            near => near,
        };
        let (found, at, _) = found.ok_or(Error::NotFound)?;
        if let Some(s) = slot {
            s.store(at, Relaxed);
        }
        let whole = self.format.complete(&self.src, dir, &found)?;
        // Whatever is below a doubtful folder is, too.
        let above = dir.doubt.map(|_| DOUBT);
        let doubt = above.or(found.object.doubt).or(whole.doubt);
        Ok(Object { doubt, ..whole })
    }

    /// Whether a found name is one that is not to be shown. If the file does not say so, or
    /// cannot be asked, that is [noted](Bad::note).
    fn is_second(&self, dir: &Object, f: &Found, bad: &Bad) -> bool {
        if !f.second || bad.is_enough() {
            return f.second;
        }
        match self.format.is_second(&self.src, dir, f) {
            Ok(second) => {
                if !second {
                    bad.mark(OTHER);
                }
                second
            }
            Err(e) => {
                let _ = bad.note(e);
                true
            }
        }
    }

    /// The first entry from `from` on with this very name, else one that differs only in case,
    /// if that does not matter here; its position; and whether it is this very name.
    fn search(&self, dir: &Object, from: u64, want: &Step) -> Result<Option<(Found, u64, bool)>> {
        if dir.kind != Kind::Dir {
            return Err(Error::NotDir);
        }
        let bad = Bad::new(dir.doubt);
        let mut found = None;
        let mut at = from;
        self.format
            .scan(&self.src, dir, from, &bad, &mut |f, next| {
                let here = core::mem::replace(&mut at, next);
                let (exact, alike) = match want {
                    Step::Raw(n) => (f.name == *n, false),
                    Step::Shown(name) => match self.shown(dir, &f.name) {
                        n if n == *name => (true, false),
                        n => (false, found.is_none() && self.fold && name::same(&n, name)),
                    },
                };
                if !(exact || alike) || self.is_second(dir, &f, &bad) {
                    return true;
                }
                found = Some((f, here, exact));
                !exact
            })?;
        match bad.error() {
            // It may be in the part that cannot be read, or that is not what it seems.
            Some(e) if found.is_none() => Err(e),
            _ => Ok(found),
        }
    }

    /// Calls `sink` with the entries of `dir` from position `from` (0: the first) on, with the
    /// position after each, until it returns false. A part of the folder that cannot be read
    /// does not hide the rest: the error comes after the last entry.
    pub fn read_dir(
        &self,
        dir: &Object,
        from: u64,
        sink: &mut dyn FnMut(Entry, u64) -> bool,
    ) -> Result<()> {
        if dir.kind != Kind::Dir {
            return Err(Error::NotDir);
        }
        let bad = Bad::new(match from & DAMAGED {
            0 => dir.doubt,
            _ => Some(Error::Corrupt("a part of this folder cannot be read")),
        });
        let mut enough = false;
        self.format
            .scan(&self.src, dir, from & !DAMAGED, &bad, &mut |f, next| {
                if self.is_second(dir, &f, &bad) {
                    return true;
                }
                let name = self.shown(dir, &f.name);
                // A file whose own record is damaged is still listed, as far as the folder tells.
                let whole = match f.sure || bad.is_enough() {
                    true => None,
                    false => match self.format.complete(&self.src, dir, &f) {
                        Ok(o) => Some(o),
                        Err(Error::Unsupported(_)) => None,
                        Err(e) => {
                            let _ = bad.note(e);
                            None
                        }
                    },
                };
                if let Some(doubt) = whole.as_ref().and_then(|o| o.doubt) {
                    bad.mark(doubt);
                }
                let o = whole.as_ref().unwrap_or(&f.object);
                let entry = Entry {
                    name: name.into_owned(),
                    kind: o.kind,
                    size: o.size,
                    modified: o.modified,
                };
                enough = !sink(
                    entry,
                    if bad.error().is_some() {
                        next | DAMAGED
                    } else {
                        next
                    },
                );
                !enough
            })?;
        match bad.error() {
            Some(e) if !enough => Err(e),
            _ => Ok(()),
        }
    }

    /// Reads `file` at byte `at`. Returns the bytes read: 0 at the end, or an error if that
    /// cannot be the end, or if some of what was read is not what was in the file; fewer than
    /// asked when the disk cannot be read further on (the next read, from there, says why).
    pub fn read(&self, file: &Object, hint: &mut Hint, at: u64, buf: &mut [u8]) -> Result<usize> {
        match file.kind {
            Kind::File => {}
            Kind::Dir => return Err(Error::IsDir),
            _ => return Err(Error::Unsupported("not a regular file")),
        }
        let left = file.size.saturating_sub(at);
        let n = usize::try_from(left).unwrap_or(usize::MAX).min(buf.len());
        if at == file.size && !buf.is_empty() {
            self.format.end(&self.src, file, hint)?;
            return file.doubt.map_or(Ok(0), Err);
        }
        let Some(buf) = buf.get_mut(..n).filter(|b| !b.is_empty()) else {
            return Ok(0);
        };
        let n = self.format.read(&self.src, file, hint, at, buf)?;
        if at == 0 {
            hint.through = 0; // it may be of another file
        }
        if at == hint.through {
            hint.through = add(at, n as u64)?;
        }
        Ok(n)
    }

    /// The object at `path`, from the root, following symbolic links **within this volume**: an
    /// absolute one starts at its root, and none leads out of it.
    pub fn resolve(&self, path: &[&str]) -> Result<Object> {
        // The folders on the way here, and what is left to walk, the next component last.
        let mut here = self.root()?;
        let mut above: Vec<Object> = Vec::new();
        let mut left: Vec<Step> = path.iter().rev().map(|c| Step::Shown(c)).collect();
        let (mut links, mut steps) = (0u32, 0u32);
        let mut doubt = None;
        while let Some(step) = left.pop() {
            steps = steps.saturating_add(1);
            if steps > MAX_STEPS {
                return Err(Error::Loop);
            }
            match step.text() {
                "" | "." => continue,
                ".." => {
                    here = above.pop().unwrap_or(here);
                    continue;
                }
                _ => {}
            }
            let next = self.find(&here, &step)?;
            if next.kind != Kind::Link {
                push(&mut above, core::mem::replace(&mut here, next))?;
                // Or a program that goes down the tree of a damaged volume would never end.
                if above.iter().any(|a| a.id == here.id) {
                    return Err(Error::Corrupt("a folder inside itself"));
                }
                continue;
            }
            doubt = doubt.or(next.doubt);
            links = links.saturating_add(1);
            if links > MAX_LINKS {
                return Err(Error::Loop);
            }
            let target = self.format.target(&self.src, &next)?;
            if target.starts_with(b"/") {
                here = self.root()?;
                above.clear();
            }
            for c in target.rsplit(|&b| b == b'/') {
                push(&mut left, Step::Raw(Name::from_bytes(c)))?;
            }
        }
        here.doubt = here.doubt.or(doubt);
        Ok(here)
    }
}

/// Which of the numbers kept for a few folders are those of `dir`.
fn slot(dir: &Object) -> usize {
    usize::try_from(dir.id).map_or(0, |n| n % SLOTS)
}

/// What marks the FAT in front of a volume encrypted by BitLocker To Go, which has only a program
/// to open the rest with.
pub(crate) const TO_GO: [[u8; 16]; 2] = [
    *b"\x3b\xd6\x67\x49\x29\x2e\xd8\x4a\x83\x99\xf6\xa3\x39\xe3\xd0\x01",
    *b"\x3b\x4d\xa8\x92\x80\xdd\x0e\x4d\x9e\x4e\xb1\xe3\x28\x4e\xae\xd8",
];

/// What is on a disk or a partition that [`Volume::open`] does not know, by its signature.
pub fn identify(src: &dyn Source) -> Option<&'static str> {
    /// A disk of a Linux RAID.
    const RAID: &[u8] = b"\xfc\x4e\x2b\xa9";
    const SIGNATURES: &[(u64, &[u8], &str)] = &[
        (3, b"-FVE-FS-", "bitlocker"),
        (3, b"EXFAT   ", "exfat"),
        (3, b"ReFS\0\0\0\0", "refs"),
        // The kind for pendrives, and one of which only what was in use is encrypted.
        (424, &TO_GO[0], "bitlocker"),
        (424, &TO_GO[1], "bitlocker"),
        (0, b"LUKS\xba\xbe", "luks"),
        (0, RAID, "raid"),
        (4096, RAID, "raid"),
        (0, b"XFSB", "xfs"),
        (32, b"NXSB", "apfs"),
        (512, b"LABELONE", "lvm"),
        (1024, b"H+\0\x04", "hfs+"),
        (1024, b"HX\0\x05", "hfs+"),
        (4086, b"SWAPSPACE2", "swap"),
        (32769, b"CD001", "iso9660"),
        (0x1_0040, b"_BHRfS_M", "btrfs"),
        (1080, b"\x53\xef", "a damaged ext"),
    ];
    let mut buf = [0u8; 16];
    SIGNATURES.iter().find_map(|&(at, magic, what)| {
        let b = buf.get_mut(..magic.len())?;
        let end = add(at, magic.len() as u64).ok()?;
        (end <= src.size() && src.read_at(at, b).is_ok() && b == magic).then_some(what)
    })
}
