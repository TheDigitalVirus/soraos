//! FAT12, FAT16 and FAT32, with long names.

use alloc::boxed::Box;
use alloc::string::String;
use alloc::vec::Vec;
use core::num::NonZeroU64;
use core::ops::Range;

use crate::bytes::{
    Piece, Place, add, byte, index, le16, le32, less, mul, read_pieces, sub, zeroed,
};
use crate::name::Name;
use crate::volume::{Bad, Data, FOREIGN, Format, Found, Hint, Info, Kind, Object, Options, TO_GO};
use crate::{Error, Result, Source};

const SLOT: u64 = 32;
/// The least that a disk reads.
const SECTOR: usize = 512;
/// A folder holds at most 65536 slots.
const MAX_DIR: u64 = 65536 * SLOT;

const SHORT: Error = Error::Corrupt("a cluster chain is too short");
const FOLDER: Error = Error::Corrupt("the entries of a folder");
const TABLES: Error = Error::Corrupt("the tables of a FAT volume");
/// What the volume says of where all is, and says again in the copy of FAT32: which is right?
const BOOT: Error = Error::Corrupt("the boot sector of a FAT volume, or its copy");
/// The number of clusters says that it is another kind of FAT than the boot sector does in words, or
/// than the table is of.
const SIZES: Error = Error::Corrupt("the sizes in the boot sector of a FAT volume");
/// The folders are not where they should be, and the files may not be either.
const PLACES: Error = Error::Corrupt("where the folders of a FAT volume are");
/// The two tables say different things of where a file is, and nobody knows which is right.
const DIFFER: Error = Error::Corrupt("the two tables of a FAT volume, for a file");
/// Its chain leads back into itself.
const ENDLESS: Error = Error::Corrupt("a folder without an end");

/// The first entry of a folder, for itself.
const OWN: &[u8; 11] = b".          ";

const DIRECTORY: u8 = 0x10;
const VOLUME_LABEL: u8 = 0x08;
const LONG_NAME: u8 = 0x0f;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Width {
    F12,
    F16,
    F32,
}

/// Takes an entry of a folder, its long name, its place on the volume in slots, and the number
/// of the slot after it in the folder. Returns whether it wants more.
type EachSlot<'a> = &'a mut dyn FnMut(&[u8], Option<Name>, u64, u64) -> Result<bool>;

struct Fat {
    width: Width,
    /// Bytes per cluster.
    cluster: NonZeroU64,
    /// Where the table in use starts, and its copy, for where the disk cannot read it.
    table: u64,
    copy: Option<u64>,
    /// Where cluster 2 starts.
    data: u64,
    /// Data clusters; they are numbered from 2.
    clusters: u32,
    root: Chain,
    /// Why the tables and the clusters may not be where the volume says that they are.
    doubt: Option<Error>,
    /// What the volume says is free (FAT32).
    free: Option<u32>,
    tz_minutes: i32,
}

/// Where the bytes of a file or folder start.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Chain {
    /// No cluster at all: an empty file.
    Empty,
    /// The first of a chain of clusters.
    From(u32),
    /// A fixed place: the root folder of FAT12 and FAT16.
    Fixed { at: u64, len: u64 },
}

pub(crate) fn open(src: &dyn Source, options: Options) -> Result<(Box<dyn Format>, Info)> {
    let mut bs = [0u8; 512];
    if src.size() < 512 {
        return Err(Error::Unknown);
    }
    src.read_at(0, &mut bs)?;
    let sector = u64::from(le16(&bs, 11)?);
    let per_cluster = byte(&bs, 13)?;
    let reserved = u64::from(le16(&bs, 14)?);
    let tables = u64::from(byte(&bs, 16)?);
    let root_slots = u64::from(le16(&bs, 17)?);
    let media = byte(&bs, 21)?;
    // No signature names a FAT for certain: its fields have to make sense together.
    if !matches!(byte(&bs, 0)?, 0xeb | 0xe9)
        || sub(&bs, 510, 2)? != [0x55, 0xaa]
        || !(512..=4096).contains(&sector)
        || !sector.is_power_of_two()
        || !per_cluster.is_power_of_two()
        || reserved == 0
        || !(1..=2).contains(&tables)
        || !(media == 0xf0 || media >= 0xf8)
        || TO_GO.iter().any(|g| sub(&bs, 424, 16) == Ok(g))
    {
        return Err(Error::Unknown);
    }
    let either = |small: u16, large: u32| match small {
        0 => u64::from(large),
        n => u64::from(n),
    };
    let total = either(le16(&bs, 19)?, le32(&bs, 32)?);
    let small_table = le16(&bs, 22)?;
    let table_len = either(small_table, le32(&bs, 36)?);
    if table_len == 0 || total == 0 {
        return Err(Error::Unknown);
    }
    const ROOT: Error = Error::Corrupt("the size of the root folder of a FAT volume");
    let root_len = mul(root_slots, SLOT)?;
    if root_len.checked_rem(sector) != Some(0) {
        return Err(ROOT);
    }
    let root_sectors = root_len.checked_div(sector).unwrap_or(0);
    let root_at = add(reserved, mul(tables, table_len)?)?;
    let data_at = add(root_at, root_sectors)?;
    let clusters = less(total, data_at)?
        .checked_div(u64::from(per_cluster))
        .and_then(|n| u32::try_from(n).ok())
        .filter(|n| (1..0x0fff_fff5).contains(n))
        .ok_or(Error::Corrupt("the FAT volume has no clusters"))?;
    let width = match (small_table, clusters) {
        (0, _) => Width::F32,
        (_, 0..=4084) => Width::F12,
        _ => Width::F16,
    };
    // Only the root folder of FAT32 has no place of its own.
    if (width == Width::F32) != (root_slots == 0) {
        return Err(ROOT);
    }
    // Clusters without an entry in the table do not count.
    let bits = match width {
        Width::F12 => 12,
        Width::F16 => 16,
        Width::F32 => 32,
    };
    let entries = |sectors: u64| -> Result<u64> {
        let bytes = mul(mul(sectors, sector)?, 8)?.checked_div(bits);
        Ok(bytes.unwrap_or(0).saturating_sub(2))
    };
    // Nor is there a tool that leaves out a whole sector of them.
    let fits = entries(add(table_len, 1)?)? >= u64::from(clusters);
    let clusters = clusters.min(u32::try_from(entries(table_len)?).unwrap_or(u32::MAX));
    // FAT32 can keep one table and leave the other behind.
    let flags = if width == Width::F32 {
        le16(&bs, 40)?
    } else {
        0
    };
    let (active, copies) = if flags & 0x80 != 0 {
        (u64::from(flags & 0x0f), false)
    } else {
        (0, tables == 2)
    };
    if active >= tables {
        return Err(Error::Corrupt("the FAT in use does not exist"));
    }
    let table = mul(add(reserved, mul(active, table_len)?)?, sector)?;
    let copy = copies.then_some(add(table, mul(table_len, sector)?)?);
    let cluster = mul(sector, u64::from(per_cluster))?;
    let mut fat = Fat {
        width,
        cluster: NonZeroU64::new(cluster).ok_or(Error::Unknown)?,
        table,
        copy,
        data: mul(data_at, sector)?,
        clusters,
        root: match width {
            Width::F32 => Chain::From(le32(&bs, 44)? & 0x0fff_ffff),
            _ => Chain::Fixed {
                at: mul(root_at, sector)?,
                len: root_len,
            },
        },
        doubt: None,
        free: None,
        tz_minutes: options.tz_minutes,
    };
    // A table starts with the numbers of two clusters that there are not: ones with the byte for the
    // medium, and ones, but for two bits that say how the volume was left.
    let state = match width {
        Width::F12 => 0,
        Width::F16 => 0xc000,
        Width::F32 => 0x0c00_0000,
    };
    let start = |at: u64| {
        let [medium, ones] = [0, 1].map(|c| fat.entry(src, at, c).ok());
        medium.zip(ones.map(|v| v | state))
    };
    let (one, two) = (start(table), copy.and_then(start));
    let odd = one.is_some_and(|one| one.0 < fat.end().saturating_sub(8));
    let apart = one.zip(two).is_some_and(|(one, two)| one != two);
    // After the only table there is no other.
    let after = add(table, mul(table_len, sector)?)?;
    let another = tables == 1 && one.is_some() && one == start(after);
    // Some devices write another byte for the medium. But then no table starts as it should where
    // this one would be with another byte in the number of the sectors before it.
    let usual = (fat.end() & !0xff | u32::from(media), fat.end() | 7);
    let base = less(table, mul(reserved, sector)?)?;
    let moved = one.is_some_and(|one| one != usual)
        && (0..=0xff)
            .flat_map(|b| [reserved & 0xff00 | b, reserved & 0xff | b << 8])
            .filter_map(|n| add(base, mul(n, sector).ok()?).ok())
            .any(|at| start(at) == Some(usual));
    let copy = mul(u64::from(le16(&bs, 50)?), sector)?;
    // The kind follows from the number of clusters. Most volumes also have its name.
    let named = match sub(&bs, 54, 8)? {
        b"FAT12   " => Width::F12,
        b"FAT16   " => Width::F16,
        _ => width,
    };
    fat.doubt = match () {
        _ if !fits || odd || apart || another || moved => Some(TABLES),
        _ if width == Width::F32 && !is_same(src, &bs, copy) => Some(BOOT),
        _ if named != width || fat.is_misread(src, entries(table_len)?)? => Some(SIZES),
        _ if !fat.leads_to_folders(src) => Some(PLACES),
        _ => None,
    };
    // The last fields, which the first versions of DOS did not have: a status, a signature that
    // says so, a serial number and, with the later signature, the label.
    let last = sub(&bs, if width == Width::F32 { 65 } else { 37 }, 17)?;
    let signature = byte(last, 1)?;
    let status = match signature {
        0x28 | 0x29 => byte(last, 0)?,
        _ => 0,
    };
    let stored = match signature {
        0x29 => oem(sub(last, 6, 11)?),
        _ => String::new(),
    };
    if width == Width::F32 {
        fat.free = fat.stored_free(src, mul(u64::from(le16(&bs, 48)?), sector)?);
    }
    let label = fat.label(src).unwrap_or(stored);
    let info = Info {
        fs: match width {
            Width::F12 => "fat12",
            Width::F16 => "fat16",
            Width::F32 => "fat32",
        },
        label: match label.trim_end() {
            "NO NAME" => String::new(),
            l => String::from(l),
        },
        block: u32::try_from(cluster).unwrap_or(0),
        blocks: u64::from(clusters),
        dirty: status & 1 != 0 || fat.dirty(src),
    };
    Ok((Box::new(fat), info))
}

/// Whether the copy at `at` of the boot sector `bs` of FAT32 says the same of where all is. The rest
/// of it may be another: what tells that the volume is in use, for one. Some tools make no copy.
fn is_same(src: &dyn Source, bs: &[u8; 512], at: u64) -> bool {
    const PLACES: [Range<usize>; 3] = [11..17, 32..40, 44..48];
    let mut copy = [0u8; 512];
    let is_one = src.read_at(at, &mut copy).is_ok()
        && matches!(copy[0], 0xeb | 0xe9)
        && copy[510..] == [0x55, 0xaa];
    !is_one || PLACES.into_iter().all(|p| copy.get(p.clone()) == bs.get(p))
}

impl Fat {
    /// FAT32's hint of its free clusters.
    fn stored_free(&self, src: &dyn Source, at: u64) -> Option<u32> {
        let mut b = [0u8; 512];
        src.read_at(at, &mut b).ok()?;
        (sub(&b, 0, 4).ok()? == b"RRaA" && sub(&b, 484, 4).ok()? == b"rrAa")
            .then(|| le32(&b, 488).ok())
            .flatten()
            .filter(|&n| n <= self.clusters)
    }

    /// Windows clears a bit of the table's second entry while the volume is in use.
    fn dirty(&self, src: &dyn Source) -> bool {
        let clean = match self.width {
            Width::F12 => return false,
            Width::F16 => 0x8000,
            Width::F32 => 0x0800_0000,
        };
        self.raw(src, 1).is_ok_and(|v| v & clean == 0)
    }

    /// Whether the table of FAT12 or FAT16, which has room for `clusters`, has numbers that no tool
    /// leaves there: of clusters that there are not, or in the place of those. If they are in both
    /// tables, those are not damaged, but what says what they are: a table of one kind read as one of
    /// the other has many. One alone is the mistake of whoever wrote it.
    fn is_misread(&self, src: &dyn Source, clusters: u64) -> Result<bool> {
        /// A whole number of entries of both kinds.
        const PART: usize = 6144;
        if self.width == Width::F32 {
            return Ok(false);
        }
        let last = self.clusters.saturating_add(1);
        let is_odd = |c: u32, v: u32| match c {
            0 | 1 => false,
            _ if c > last => (2..=last).contains(&v),
            _ => v == 1 || (v > last && v < self.end().saturating_sub(1)),
        };
        // No more than 65536 can have a number. After the only table comes the root folder, whose
        // entries have such numbers.
        let entries = clusters.saturating_add(2).min(65536 + 8192);
        let bits = if self.width == Width::F12 { 12 } else { 16 };
        let len = mul(entries, bits)?.div_ceil(8);
        let (mut one, mut other) = (zeroed(PART)?, zeroed(PART)?);
        let mut found = 0usize;
        for at in (0..len).step_by(PART) {
            let read = |table: u64, part: &mut [u8]| {
                part.fill(0);
                let n = index(less(len, at)?.min(PART as u64))?;
                src.read_at(add(table, at)?, part.get_mut(..n).ok_or(Error::NoMemory)?)
            };
            // What cannot be read says nothing.
            if read(self.table, &mut one).is_err()
                || read(self.copy.unwrap_or(self.table), &mut other).is_err()
            {
                continue;
            }
            let first = u32::try_from(mul(at, 8)?.checked_div(bits).unwrap_or(0)).unwrap_or(0);
            let numbers = (first..).zip(self.numbers(&one).zip(self.numbers(&other)));
            let odd = numbers.filter(|&(c, (a, b))| a == b && is_odd(c, a));
            found = found.saturating_add(odd.count());
        }
        Ok(found > 1)
    }

    /// The numbers in a part of a table of FAT12, two in three bytes, or FAT16.
    fn numbers<'b>(&self, part: &'b [u8]) -> impl Iterator<Item = u32> + use<'b> {
        let small = self.width == Width::F12;
        part.as_chunks::<6>().0.iter().flat_map(move |b| {
            let [a, b, c, d, e, f] = b.map(u32::from);
            let (n, all) = match small {
                true => (
                    4,
                    [
                        a | (b & 15) << 8,
                        b >> 4 | c << 4,
                        d | (e & 15) << 8,
                        e >> 4 | f << 4,
                    ],
                ),
                false => (3, [a | b << 8, c | d << 8, e | f << 8, 0]),
            };
            all.into_iter().take(n)
        })
    }

    /// Whether the first folders of the root are where their clusters are said to be. They know
    /// where they start; nothing else does, so without any the answer is yes. The first cluster is
    /// where it is with any size of a cluster: a folder there says nothing of the others, but it may
    /// have some.
    fn leads_to_folders(&self, src: &dyn Source) -> bool {
        const FIRST: u32 = 2;
        let Ok(root) = self.root(src) else {
            return true;
        };
        let inside = Object {
            data: Data::Fat(Chain::From(FIRST)),
            ..root.clone()
        };
        let (mut lost, mut has_first) = (false, false);
        for dir in [root, inside] {
            let (bad, mut left, mut found) = (Bad::new(None), 8u32, false);
            let _ = self.slots(src, &dir, 0, &bad, &mut |raw, _, _, _| {
                let is_folder = byte(raw, 11)? & (VOLUME_LABEL | DIRECTORY) == DIRECTORY;
                if !is_folder || raw.starts_with(b".") {
                    return Ok(true);
                }
                let first = self.first(raw)?;
                let mut start = [0u8; 32];
                if self.is_cluster(first) {
                    let at = mul(u64::from(first.saturating_sub(2)), self.cluster.get())?;
                    if src.read_at(add(self.data, at)?, &mut start).is_err() {
                        return Ok(true); // which says nothing
                    }
                }
                match start.starts_with(OWN) && self.first(&start) == Ok(first) {
                    true if first == FIRST => has_first = true,
                    true => found = true,
                    false => lost = true,
                }
                left = left.saturating_sub(1);
                Ok(!found && left > 0)
            });
            if found {
                return true;
            }
            if !has_first {
                // Something else may be there than the root folder, or after it.
                return !lost && bad.error() != Some(FOLDER);
            }
        }
        !lost
    }

    /// The label kept in the root folder.
    fn label(&self, src: &dyn Source) -> Option<String> {
        let mut label = None;
        let root = self.root(src).ok()?;
        let _ = self.slots(src, &root, 0, &Bad::new(None), &mut |raw, _, _, _| {
            if byte(raw, 11)? & (VOLUME_LABEL | DIRECTORY) == VOLUME_LABEL {
                label = Some(oem(sub(raw, 0, 11)?));
            }
            Ok(label.is_none())
        });
        label
    }

    // ---- clusters

    /// Reads the table at byte `at` of it.
    fn read_table(&self, src: &dyn Source, at: u64, buf: &mut [u8]) -> Result<()> {
        match (src.read_at(add(self.table, at)?, buf), self.copy) {
            (Err(_), Some(copy)) => src.read_at(add(copy, at)?, buf),
            (r, _) => r,
        }
    }

    /// The entry `c` of the table at `table`.
    fn entry(&self, src: &dyn Source, table: u64, c: u32) -> Result<u32> {
        let c = u64::from(c);
        let (at, len) = match self.width {
            Width::F12 => (add(c, c / 2)?, 2),
            Width::F16 => (mul(c, 2)?, 2),
            Width::F32 => (mul(c, 4)?, 4),
        };
        let mut b = [0u8; 4];
        let bytes = b.get_mut(..len).ok_or(Error::Unknown)?;
        src.read_at(add(table, at)?, bytes)?;
        let v = le32(&b, 0)?;
        Ok(match self.width {
            Width::F12 if c % 2 == 1 => v >> 4,
            Width::F12 => v & 0xfff,
            Width::F16 => v,
            Width::F32 => v & 0x0fff_ffff,
        })
    }

    /// The entry `c` of the table, or of its copy where the disk cannot read it.
    fn raw(&self, src: &dyn Source, c: u32) -> Result<u32> {
        match (self.entry(src, self.table, c), self.copy) {
            (Err(_), Some(copy)) => self.entry(src, copy, c),
            (r, _) => r,
        }
    }

    /// The entry `c`, if the table and its copy say the same of it or only one can be read.
    fn agreed(&self, src: &dyn Source, c: u32) -> Option<u32> {
        let Some(copy) = self.copy else {
            return self.raw(src, c).ok();
        };
        match [self.table, copy].map(|t| self.entry(src, t, c)) {
            [Ok(a), Ok(b)] if a != b => None,
            [Ok(v), _] | [_, Ok(v)] => Some(v),
            _ => None,
        }
    }

    /// The least that marks the end of a chain.
    fn end(&self) -> u32 {
        match self.width {
            Width::F12 => 0xff8,
            Width::F16 => 0xfff8,
            Width::F32 => 0x0fff_fff8,
        }
    }

    fn is_cluster(&self, c: u32) -> bool {
        c >= 2 && c < self.clusters.saturating_add(2)
    }

    /// The cluster after `c`; none at the end of the chain.
    fn next(&self, src: &dyn Source, c: u32) -> Result<Option<u32>> {
        match self.raw(src, c)? {
            v if v >= self.end() => Ok(None),
            v if self.is_cluster(v) => Ok(Some(v)),
            _ => Err(Error::Corrupt("a cluster chain leaves the volume")),
        }
    }

    /// Where byte `at` of a chain is, and what follows it there, as far as `need` bytes go. The
    /// hint is left at the last cluster looked at: not after what the next read starts with.
    fn piece(
        &self,
        src: &dyn Source,
        chain: &Chain,
        hint: &mut Hint,
        at: u64,
        need: u64,
    ) -> Result<Piece> {
        let first = match *chain {
            Chain::Empty => return Err(SHORT),
            Chain::Fixed { at: start, len } => {
                return Ok(Piece {
                    place: Place::At(add(start, at)?),
                    len: len.checked_sub(at).filter(|&l| l > 0).ok_or(SHORT)?,
                });
            }
            Chain::From(c) => c,
        };
        let (want, within) = (at / self.cluster, at % self.cluster);
        // The hint may be any other file's.
        let (mut i, mut c) = match *hint {
            Hint {
                index,
                cluster,
                chain,
                ..
            } if chain == first && index <= want => (index, cluster),
            _ => (0, first),
        };
        if !self.is_cluster(c) {
            return Err(Error::Corrupt("a cluster chain starts outside the volume"));
        }
        while i < want {
            c = self.next(src, c)?.ok_or(SHORT)?;
            i = i.saturating_add(1);
        }
        let start = c;
        let mut len = self.cluster.get();
        // As far as the clusters are neighbours.
        while less(len, within)? < need {
            match self.next(src, c) {
                Ok(Some(n)) if n == c.saturating_add(1) => c = n,
                _ => break,
            }
            i = i.saturating_add(1);
            len = len.saturating_add(self.cluster.get());
        }
        *hint = Hint {
            index: i,
            cluster: c,
            chain: first,
            ..*hint
        };
        let from = mul(u64::from(start.saturating_sub(2)), self.cluster.get())?;
        Ok(Piece {
            place: Place::At(add(add(self.data, from)?, within)?),
            len: less(len, within)?,
        })
    }

    // ---- folders

    /// The first cluster of an entry; 0: none.
    fn first(&self, raw: &[u8]) -> Result<u32> {
        let high = match self.width {
            Width::F32 => le16(raw, 20)?,
            _ => 0,
        };
        Ok(u32::from(high) << 16 | u32::from(le16(raw, 26)?))
    }

    /// Whether the folder that starts at cluster `first` (0: the root) has slot `id` of the
    /// volume.
    fn has(&self, src: &dyn Source, first: u32, id: u64) -> Result<bool> {
        let mut c = match (first, self.root) {
            (0, Chain::From(root)) => root,
            (0, _) => return Ok(mul(id, SLOT)? < self.data),
            _ => first,
        };
        let Some(within) = mul(id, SLOT)?.checked_sub(self.data) else {
            return Ok(false);
        };
        let cluster = add(within / self.cluster, 2)?;
        for _ in 0..MAX_DIR / self.cluster {
            if u64::from(c) == cluster {
                return Ok(true);
            }
            match self.is_cluster(c).then(|| self.next(src, c)) {
                Some(Ok(Some(next))) => c = next,
                _ => break,
            }
        }
        Ok(false)
    }

    /// Whether one of the first clusters is in use, but for the root folder: a volume is filled
    /// from its start.
    fn holds_something(&self, src: &dyn Source) -> bool {
        let last = self.clusters.min(1024).saturating_add(1);
        let bad = self.end().saturating_sub(1);
        (2..=last)
            .filter(|c| self.root != Chain::From(*c))
            .any(|c| self.raw(src, c).is_ok_and(|v| v != 0 && v != bad))
    }

    /// Calls `each` with the entries from slot `from` on, until it returns false.
    fn slots(
        &self,
        src: &dyn Source,
        folder: &Object,
        from: u64,
        bad: &Bad,
        each: EachSlot,
    ) -> Result<()> {
        let dir = chain(folder)?;
        let end = match dir {
            Chain::Empty => return Err(FOLDER), // the smallest has a cluster
            Chain::Fixed { len, .. } => *len,
            Chain::From(_) => u64::MAX,
        };
        // One part at a time; its size divides a cluster.
        let mut part = zeroed(index(self.cluster.get().min(4096))?)?;
        let size = part.len() as u64;
        let mut hint = Hint::default();
        let mut long = LongName::default();
        let mut ended = false;
        let first = mul(from, SLOT)?;
        let mut base = less(first, first.checked_rem(size).unwrap_or(0))?;
        // The root folder, which does not say so itself, as far as it is only zeros.
        let mut blank = from == 0 && *dir == self.root;
        if let Some(why) = self.doubt.filter(|_| blank) {
            bad.mark(why);
        }
        while base < end {
            if base >= MAX_DIR && matches!(dir, Chain::From(_)) {
                // Unless its last cluster is full, this is a chain that leads back into itself.
                return match self.piece(src, dir, &mut hint, base, size) {
                    Err(SHORT) => Ok(()),
                    _ => Err(ENDLESS),
                };
            }
            let at = match self.piece(src, dir, &mut hint, base, size) {
                Ok(Piece {
                    place: Place::At(at),
                    ..
                }) => at,
                Ok(_) => break,
                Err(SHORT) if base > 0 => break,
                Err(e) => return Err(e),
            };
            // Nothing else says how long a folder is.
            let starts = matches!(dir, Chain::From(_)) && base % self.cluster == 0;
            if starts && self.agreed(src, hint.cluster).is_none() {
                bad.mark(FOLDER);
            }
            let n = index(size.min(less(end, base)?))?;
            let bytes = part.get_mut(..n).ok_or(Error::NoMemory)?;
            // A bad sector costs the entries in it, not the others.
            let mut lost = [false; 8];
            if src.read_at(at, bytes).is_err() {
                let sectors = (0u64..).zip(bytes.chunks_mut(SECTOR));
                for (lost, (i, sector)) in lost.iter_mut().zip(sectors) {
                    if let Err(e) = src.read_at(add(at, mul(i, SECTOR as u64)?)?, sector) {
                        bad.note(e)?;
                        *lost = true;
                    }
                }
            }
            let sectors = lost.iter().zip(bytes.chunks(SECTOR));
            let slots = sectors.flat_map(|(l, s)| s.chunks_exact(32).map(move |raw| (*l, raw)));
            for (i, (lost, raw)) in (0u64..).zip(slots) {
                let slot = add(base / SLOT, i)?;
                if slot < from {
                    continue;
                }
                blank &= !lost;
                if lost {
                    long = LongName::default();
                    continue;
                }
                // All but the root folder start with their names for themselves and for the one
                // above. The other names like those are of files whose own was damaged.
                let own = match (slot, *dir != self.root) {
                    (0, true) => Some(OWN),
                    (1, true) => Some(b"..         "),
                    _ => None,
                };
                if own.is_some_and(|n| raw.starts_with(n)) {
                    let first = self.first(raw)?;
                    let right = match slot {
                        0 => *dir == Chain::From(first),
                        _ => self.has(src, first, folder.id)?,
                    };
                    if !right {
                        bad.mark(FOLDER);
                    }
                    continue;
                }
                if raw.starts_with(OWN) && *dir == Chain::From(self.first(raw)?) {
                    return Err(ENDLESS); // this is its start again
                }
                let odd = [OWN, b"..         "].map(|n| raw.starts_with(n));
                if own.is_some() || odd.contains(&true) {
                    bad.mark(FOLDER);
                }
                let head = byte(raw, 0)?;
                blank &= head == 0;
                if head == 0xe5 {
                    long = LongName::default(); // of a file that was deleted
                    continue;
                }
                // At the end of a folder there are only zeros, or something was lost.
                let nothing = raw.iter().all(|&b| b == 0);
                if (core::mem::take(&mut ended) || head == 0) && !nothing {
                    bad.mark(FOLDER);
                }
                if head == 0 {
                    ended = true;
                    long = LongName::default();
                    continue;
                }
                if LongName::is_piece(raw)? {
                    long.add(raw)?;
                    continue;
                }
                let long = core::mem::take(&mut long).finish(raw)?;
                if !each(raw, long, add(at / SLOT, i)?, add(slot, 1)?)? {
                    return Ok(());
                }
            }
            base = add(base, size)?;
        }
        if blank && self.holds_something(src) {
            bad.mark(FOLDER);
        }
        Ok(())
    }

    /// A date and a time of FAT, which are local, as nanoseconds since 1970.
    fn time(&self, date: u16, time: u16) -> u64 {
        let (date, time) = (u32::from(date), u32::from(time));
        let (day, month) = (date & 31, date >> 5 & 15);
        if day == 0 || !(1..=12).contains(&month) {
            return 0;
        }
        let days = days(1980u32.saturating_add(date >> 9), month, day);
        let seconds = (time & 31).saturating_mul(2);
        let minutes = (time >> 11)
            .saturating_mul(60)
            .saturating_add(time >> 5 & 63);
        let minutes = i64::from(minutes).saturating_sub(i64::from(self.tz_minutes));
        i64::from(days)
            .saturating_mul(86400)
            .saturating_add(minutes.saturating_mul(60))
            .saturating_add(i64::from(seconds))
            .try_into()
            .unwrap_or(0u64)
            .saturating_mul(1_000_000_000)
    }
}

impl Format for Fat {
    fn root(&self, _: &dyn Source) -> Result<Object> {
        Ok(Object {
            id: 0,
            kind: Kind::Dir,
            size: 0,
            modified: 0,
            created: 0,
            links: 1,
            doubt: None,
            data: Data::Fat(self.root),
        })
    }

    fn free(&self, src: &dyn Source) -> Result<u64> {
        if let Some(n) = self.free {
            return Ok(u64::from(n));
        }
        // Entries of 0 in the table, whose first two are not for clusters.
        let end = u64::from(self.clusters).saturating_add(2);
        let mut free = 0u64;
        if self.width == Width::F12 {
            for c in 2..u32::try_from(end).unwrap_or(0) {
                free = add(free, u64::from(self.raw(src, c)? == 0))?;
            }
            return Ok(free);
        }
        // The bytes of an entry, how many go in a part, and those that matter in the last byte.
        let (each, most, top) = match self.width {
            Width::F16 => (2, 32768, 0xff),
            _ => (4, 16384, 0x0f),
        };
        let mut part = zeroed(65536)?;
        let mut c = 2u64;
        while c < end {
            let n = less(end, c)?.min(most);
            let b = part
                .get_mut(..index(mul(n, each)?)?)
                .ok_or(Error::NoMemory)?;
            self.read_table(src, mul(c, each)?, b)?;
            let zero = |e: &&[u8]| {
                let last = e.last().is_some_and(|b| b & top == 0);
                last && e.iter().rev().skip(1).all(|&b| b == 0)
            };
            free = add(
                free,
                b.chunks_exact(index(each)?).filter(zero).count() as u64,
            )?;
            c = add(c, n)?;
        }
        Ok(free)
    }

    /// A position is the number of a slot of the folder.
    fn scan(
        &self,
        src: &dyn Source,
        dir: &Object,
        from: u64,
        bad: &Bad,
        each: &mut dyn FnMut(Found, u64) -> bool,
    ) -> Result<()> {
        self.slots(src, dir, from, bad, &mut |raw, long, id, next| {
            let attributes = byte(raw, 11)?;
            let size = le32(raw, 28)?;
            if attributes & VOLUME_LABEL != 0 {
                // The label of the volume has nothing in it, and is in the root folder.
                if le16(raw, 26)? == 0 && size == 0 && *chain(dir)? == self.root {
                    return Ok(true);
                }
                bad.mark(FOLDER);
            }
            let dir = attributes & DIRECTORY != 0;
            // A folder has a cluster but no size, and a file has both or none.
            if (self.first(raw)? != 0) != (dir || size != 0) || (dir && size != 0) {
                bad.mark(FOLDER);
            }
            let object = Object {
                id,
                kind: if dir { Kind::Dir } else { Kind::File },
                size: if dir { 0 } else { u64::from(size) },
                modified: self.time(le16(raw, 24)?, le16(raw, 22)?),
                created: self.time(le16(raw, 16)?, le16(raw, 14)?),
                links: 1,
                doubt: self.doubt,
                data: Data::Fat(match self.first(raw)? {
                    0 => Chain::Empty,
                    first => Chain::From(first),
                }),
            };
            let name = match long {
                Some(n) => n,
                None => Name::new(short_name(raw)?),
            };
            Ok(each(
                Found {
                    name,
                    object,
                    sure: true,
                    second: false,
                },
                next,
            ))
        })
    }

    fn complete(&self, _: &dyn Source, _: &Object, found: &Found) -> Result<Object> {
        Ok(found.object.clone())
    }

    fn read(
        &self,
        src: &dyn Source,
        file: &Object,
        hint: &mut Hint,
        at: u64,
        buf: &mut [u8],
    ) -> Result<usize> {
        let chain = chain(file)?;
        let end = add(at, buf.len() as u64)?;
        read_pieces(src, at, buf, |at| {
            self.piece(src, chain, hint, at, less(end, at)?)
        })
    }

    /// The clusters for its size have to be all there are, and the two tables have to say the
    /// same of each.
    fn end(&self, src: &dyn Source, file: &Object, hint: &Hint) -> Result<()> {
        let chain = chain(file)?;
        let more = match file.size.checked_sub(1) {
            None => *chain != Chain::Empty,
            Some(last) => {
                let mut hint = *hint;
                self.piece(src, chain, &mut hint, last, 1)?;
                self.next(src, hint.cluster)?.is_some()
            }
        };
        if more {
            return Err(Error::Corrupt("the size of a file"));
        }
        // This takes the whole chain: little for somebody who read the file.
        let &Chain::From(mut c) = chain else {
            return Ok(());
        };
        if hint.through < file.size {
            return Ok(());
        }
        for _ in 0..file.size.div_ceil(self.cluster.get()) {
            c = self.agreed(src, c).ok_or(DIFFER)?;
        }
        Ok(())
    }

    fn target(&self, _: &dyn Source, _: &Object) -> Result<Vec<u8>> {
        Err(FOREIGN) // FAT has no links
    }
}

fn chain(o: &Object) -> Result<&Chain> {
    match &o.data {
        Data::Fat(c) => Ok(c),
        _ => Err(FOREIGN),
    }
}

/// Days from 1970-01-01 to a date from 1970 to 2107.
fn days(year: u32, month: u32, day: u32) -> u32 {
    let leap = |y: u32| y.is_multiple_of(4) && y != 2100;
    let years: u32 = (1970..year).map(|y| if leap(y) { 366 } else { 365 }).sum();
    let months: u32 = (1..month)
        .map(|m| match m {
            2 if leap(year) => 29,
            2 => 28,
            4 | 6 | 9 | 11 => 30,
            _ => 31,
        })
        .sum();
    years
        .saturating_add(months)
        .saturating_add(day.saturating_sub(1))
}

/// A long name, whose pieces come last to first in the slots before the entry they name.
#[derive(Default)]
struct LongName {
    /// 13 UTF-16 units each, in the order of the name; empty until the last piece came.
    pieces: Vec<[u8; 26]>,
    /// Pieces still to come.
    missing: u8,
    checksum: u8,
}

impl LongName {
    /// Whether an entry is a piece of a long name. Those have no cluster, and after the end of
    /// the name nothing; otherwise it is a file whose attributes were damaged.
    fn is_piece(raw: &[u8]) -> Result<bool> {
        if byte(raw, 11)? & 0x3f != LONG_NAME || le16(raw, 26)? != 0 {
            return Ok(false);
        }
        let mut units = Self::text(raw)?.skip_while(|u| *u != [0, 0]);
        Ok(units.all(|u| matches!(u, [0, 0] | [0xff, 0xff])))
    }

    /// The 13 UTF-16 units of a piece.
    fn text(raw: &[u8]) -> Result<impl Iterator<Item = [u8; 2]>> {
        let parts = [sub(raw, 1, 10)?, sub(raw, 14, 12)?, sub(raw, 28, 4)?];
        Ok(parts
            .into_iter()
            .flat_map(|p| p.as_chunks::<2>().0)
            .copied())
    }

    fn add(&mut self, raw: &[u8]) -> Result<()> {
        let (order, checksum) = (byte(raw, 0)?, byte(raw, 13)?);
        let number = order & 0x3f;
        if order & 0x40 != 0 && (1..=20).contains(&number) {
            *self = LongName {
                pieces: alloc::vec![[0; 26]; usize::from(number)],
                missing: number,
                checksum,
            };
        } else if self.missing == 0 || number != self.missing || checksum != self.checksum {
            *self = LongName::default(); // pieces without a beginning, or of another name
            return Ok(());
        }
        self.missing = number.saturating_sub(1);
        if let Some(p) = self.pieces.get_mut(usize::from(self.missing)) {
            for (to, from) in p.as_chunks_mut::<2>().0.iter_mut().zip(Self::text(raw)?) {
                *to = from;
            }
        }
        Ok(())
    }

    /// The name, if it is whole and belongs to the entry `raw`.
    fn finish(self, raw: &[u8]) -> Result<Option<Name>> {
        let sum = sub(raw, 0, 11)?
            .iter()
            .fold(0u8, |s, &b| s.rotate_right(1).wrapping_add(b));
        if self.pieces.is_empty() || self.missing != 0 || sum != self.checksum {
            return Ok(None);
        }
        let text = self.pieces.as_flattened();
        let len = text.chunks_exact(2).position(|c| c == [0, 0]);
        let units = len.map_or(text, |n| text.get(..n.saturating_mul(2)).unwrap_or(text));
        // An empty one is damaged: there is the short name.
        Ok((!units.is_empty()).then(|| Name::from_utf16(units)))
    }
}

/// The 8.3 name of an entry. Windows marks an all-lowercase base or extension in byte 12.
fn short_name(raw: &[u8]) -> Result<String> {
    let case = byte(raw, 12)?;
    let part = |at: usize, len: usize, lower: bool| {
        let mut b = [0u8; 8];
        for (to, from) in b.iter_mut().zip(sub(raw, at, len)?) {
            *to = *from;
        }
        // 0xe5 marks a free slot, so a name that starts with that letter has 5 in its place.
        if let Some(first) = b.first_mut().filter(|b| at == 0 && **b == 5) {
            *first = 0xe5;
        }
        // Only spaces fill it up: 0xff looks like one, but is a letter.
        let s = oem(b.get(..len).unwrap_or(&b));
        let s = s.trim_end_matches(' ');
        Ok::<_, Error>(if lower {
            s.to_lowercase()
        } else {
            String::from(s)
        })
    };
    let mut name = part(0, 8, case & 0x08 != 0)?;
    let extension = part(8, 3, case & 0x10 != 0)?;
    if !extension.is_empty() {
        name.push('.');
        name.push_str(&extension);
    }
    Ok(name)
}

/// Text in the DOS character set of Western Europe and Brazil (code page 850).
fn oem(b: &[u8]) -> String {
    const HIGH: &str = "ÇüéâäàåçêëèïîìÄÅÉæÆôöòûùÿÖÜø£Ø×ƒáíóúñÑªº¿®¬½¼¡«»░▒▓│┤ÁÂÀ©╣║╗╝¢¥┐└┴┬├─┼ãÃ╚╔╩╦╠═╬¤\
                        ðÐÊËÈıÍÎÏ┘┌█▄¦Ì▀ÓßÔÒõÕµþÞÚÛÙýÝ¯´\u{ad}±‗¾¶§÷¸°¨·¹³²■\u{a0}";
    b.iter()
        .map(|&b| match b {
            0..=127 => char::from(b),
            _ => HIGH
                .chars()
                .nth(usize::from(b & 0x7f))
                .unwrap_or(char::REPLACEMENT_CHARACTER),
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn code_page_850() {
        assert_eq!(oem(&[0x80, 0x87, 0xc6, 0xe4, 0xff, b'A']), "Ççãõ\u{a0}A");
        assert_eq!(oem(&(128..=255).collect::<Vec<u8>>()).chars().count(), 128);
    }

    #[test]
    fn dates() {
        assert_eq!(days(1970, 1, 1), 0);
        assert_eq!(days(1980, 1, 1), 3652);
        assert_eq!(days(2000, 3, 1), 11017);
        assert_eq!(days(2026, 1, 2), 20455);
        assert_eq!(days(2101, 1, 1), 47847);
    }

    #[test]
    fn short_names() {
        let raw = |n: &[u8; 11], case: u8| {
            let mut r = [0u8; 32];
            r[..11].copy_from_slice(n);
            r[12] = case;
            short_name(&r).unwrap()
        };
        assert_eq!(raw(b"README  TXT", 0), "README.TXT");
        assert_eq!(raw(b"README  TXT", 0x18), "readme.txt");
        assert_eq!(raw(b"README  TXT", 0x10), "README.txt");
        assert_eq!(raw(b"NOEXT      ", 0), "NOEXT");
        assert_eq!(raw(b"\x05BC     \x80  ", 0), "õBC.Ç".replace('õ', "Õ"));
        assert_eq!(raw(b"A\xff      \xff  ", 0), "A\u{a0}.\u{a0}");
        assert_eq!(raw(b"           ", 0), "");
    }
}
