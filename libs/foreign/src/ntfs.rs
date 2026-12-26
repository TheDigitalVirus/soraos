//! NTFS. Its journal is not replayed; [`Info::dirty`] tells when it would have to be.

use alloc::boxed::Box;
use alloc::sync::Arc;
use alloc::vec::Vec;
use core::num::NonZeroU64;

use crate::bytes::{
    Piece, Place, add, byte, index, le16, le32, le64, less, mul, push, read_pieces, sub, zeroed,
};
use crate::name::Name;
use crate::volume::{Bad, Data, FOREIGN, Format, Found, Hint, Info, Kind, LARGER, OTHER, Object};
use crate::{Error, Result, Source};

/// Records of the master file table with a fixed use. Those below [`FIRST_USER`] are the file
/// system's own and are not shown. (Windows gives its users those from 24 on, but others may
/// have used the ones in between.)
const LOG: u64 = 2;
const VOLUME: u64 = 3;
const ROOT: u64 = 5;
const BITMAP: u64 = 6;
const FIRST_USER: u64 = 16;

/// A reference to a record: its number, and above it how many times the record was used before.
const NUMBER: u64 = 0x0000_ffff_ffff_ffff;

/// The kind of the short name that a file with a long one may have too, for old programs.
const DOS: u8 = 2;

/// File attributes.
const OFFLINE: u32 = 0x1000;
const DIRECTORY: u32 = 0x1000_0000;
const REPARSE_POINT: u32 = 0x400;
const ALL_ENCRYPTED: u32 = 0x4000;
/// Attribute flags: how the data is stored.
const COMPRESSION: u16 = 0x00ff;
const ENCRYPTED: u16 = 0x4000;
const SPARSE: u16 = 0x8000;

/// Bytes covered by each number of an update sequence, whatever the sector size.
const STRIDE: usize = 512;
/// Most stretches of clusters kept for a file.
const MAX_RUNS: usize = 1 << 18;
/// Largest attribute list (Windows has the same limit) and index bitmap (two million nodes).
const MAX_LIST: u64 = 256 * 1024;
/// Largest compression unit: 16 clusters of 4 KiB.
const MAX_UNIT: u64 = 64 * 1024;

struct Ntfs {
    /// Bytes per cluster.
    cluster: NonZeroU64,
    clusters: u64,
    /// Bytes per record.
    record: usize,
    /// The master file table.
    table: Stream,
}

/// The value of an attribute.
#[derive(Default)]
pub struct Stream {
    size: u64,
    /// From this byte on it reads as zeros.
    valid: u64,
    /// Clusters per compression unit; 0 if it is not compressed.
    unit: u64,
    flags: u16,
    /// Its fields do not go together: some of it may be wrong.
    odd: bool,
    body: Body,
}

enum Body {
    /// In the record itself.
    Here(Vec<u8>),
    /// In clusters, in order.
    Runs(Vec<Run>),
}

impl Default for Body {
    fn default() -> Body {
        Body::Here(Vec::new())
    }
}

/// Neighbouring clusters.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Run {
    /// The first cluster of the stream after them.
    end: u64,
    /// Where they start on the volume; none: a hole.
    at: Option<u64>,
}

/// What a file or folder has to read.
pub struct Content {
    data: Option<Stream>,
    /// A folder's index: the node in its record, the others, and which of those are in use.
    root: Option<Stream>,
    nodes: Option<Stream>,
    used: Option<Stream>,
    /// Why the data cannot be read.
    refuse: Option<&'static str>,
}

/// The attributes this crate looks at.
#[derive(Default)]
struct Attributes {
    info: Option<Stream>,
    list: Option<Stream>,
    label: Option<Stream>,
    state: Option<Stream>,
    data: Option<Stream>,
    root: Option<Stream>,
    nodes: Option<Stream>,
    used: Option<Stream>,
    reparse: Option<Stream>,
}

const LIST: u32 = 0x20;
const NAME: u32 = 0x30;

impl Attributes {
    /// Whether an attribute is one of those.
    fn has(ty: u32, name: &[u8]) -> bool {
        Attributes::default().slot(ty, name).is_some()
    }

    fn slot(&mut self, ty: u32, name: &[u8]) -> Option<&mut Option<Stream>> {
        const FOLDER: &[u8] = b"$\0I\x003\x000\0";
        Some(match (ty, name) {
            (0x10, b"") => &mut self.info,
            (LIST, b"") => &mut self.list,
            (0x60, b"") => &mut self.label,
            (0x70, b"") => &mut self.state,
            (0x80, b"") => &mut self.data,
            (0x90, FOLDER) => &mut self.root,
            (0xa0, FOLDER) => &mut self.nodes,
            (0xb0, FOLDER) => &mut self.used,
            (0xc0, b"") => &mut self.reparse,
            _ => return None,
        })
    }

    /// Takes in the attribute `a` of a record, or the next part of one.
    fn take(&mut self, a: &[u8], clusters: u64) -> Result<()> {
        const BAD: Error = Error::Corrupt("the attributes of a file");
        let Some(slot) = self.slot(le32(a, 0)?, attribute_name(a)?) else {
            return Ok(());
        };
        let flags = le16(a, 12)?;
        let resident = byte(a, 8)? == 0;
        // There is one of each, and nobody can tell which of two that is.
        if let Some(s) = slot
            && (resident || le64(a, 16)? == 0)
        {
            s.odd = true;
            return Ok(());
        }
        if resident {
            let (value, whole) = value(a)?;
            let size = value.len() as u64;
            *slot = Some(Stream {
                size,
                valid: size,
                unit: 0,
                flags,
                odd: !whole,
                body: Body::Here(value.to_vec()),
            });
            return Ok(());
        }
        let (first, last) = (le64(a, 16)?, le64(a, 24)?);
        if first == 0 {
            let size = le64(a, 48)?;
            // Units have 16 clusters, though there is a field for it.
            let unit = match (flags & COMPRESSION, byte(a, 34)?) {
                (0, _) => 0,
                (1, 4) => 16,
                _ => return Err(Error::Unsupported("a file with an unknown compression")),
            };
            let valid = le64(a, 56)?;
            *slot = Some(Stream {
                size: Some(size)
                    .filter(|&s| i64::try_from(s).is_ok())
                    .ok_or(BAD)?,
                valid: valid.min(size),
                unit,
                flags,
                odd: valid > size,
                body: Body::Runs(Vec::new()),
            });
        }
        let Some(Stream {
            flags,
            odd,
            body: Body::Runs(runs),
            ..
        }) = slot
        else {
            return Err(BAD);
        };
        if first != end(runs) {
            return Err(BAD);
        }
        append(
            runs,
            a.get(usize::from(le16(a, 32)?)..).ok_or(BAD)?,
            clusters,
        )?;
        // Of an empty one, the last cluster is -1.
        if end(runs) != last.wrapping_add(1) {
            return Err(BAD);
        }
        // Only these have clusters that are nowhere.
        if *flags & (COMPRESSION | SPARSE) == 0 {
            *odd |= runs.iter().any(|r| r.at.is_none());
        }
        Ok(())
    }
}

/// The name of an attribute, in UTF-16.
fn attribute_name(a: &[u8]) -> Result<&[u8]> {
    match usize::from(byte(a, 9)?) {
        0 => Ok(&[]),
        n => sub(a, usize::from(le16(a, 10)?), n.saturating_mul(2)),
    }
}

/// The value of an attribute that is kept in its record, and whether it is where it should be: from
/// a multiple of 8 bytes to the end of the attribute.
fn value(a: &[u8]) -> Result<(&[u8], bool)> {
    let at = usize::from(le16(a, 20)?);
    let value = sub(a, at, index(u64::from(le32(a, 16)?))?)?;
    let end = at.saturating_add(value.len()).next_multiple_of(8);
    Ok((value, at.is_multiple_of(8) && end == a.len()))
}

/// The clusters in `runs`.
fn end(runs: &[Run]) -> u64 {
    runs.last().map_or(0, |r| r.end)
}

/// Adds to `runs` the packed list `b`: for each stretch, how many bytes its length and its place
/// take, the length, and the place relative to the one before (none: a hole).
fn append(runs: &mut Vec<Run>, mut b: &[u8], clusters: u64) -> Result<()> {
    const BAD: Error = Error::Corrupt("the clusters of a file");
    let mut at = 0i64;
    while let Some((&head, rest)) = b.split_first().filter(|(h, _)| **h != 0) {
        let (n, m) = (usize::from(head & 15), usize::from(head >> 4));
        if n == 0 || n > 8 || m > 8 {
            return Err(BAD);
        }
        let bits = |b: &[u8]| b.iter().rev().fold(0u64, |v, &b| v << 8 | u64::from(b));
        let len = bits(sub(rest, 0, n)?);
        let delta = sub(rest, n, m)?;
        let place = match delta.last() {
            None => None,
            Some(&top) => {
                // Signed, in as few bytes as it fits.
                let unused = (8usize.saturating_sub(m) as u32).saturating_mul(8);
                let fill = if top & 0x80 != 0 { u64::MAX } else { 0 };
                let high = fill.checked_shl(64u32.saturating_sub(unused)).unwrap_or(0);
                at = at
                    .checked_add((bits(delta) | high).cast_signed())
                    .ok_or(BAD)?;
                let start = u64::try_from(at).map_err(|_| BAD)?;
                if add(start, len)? > clusters {
                    return Err(Error::Corrupt("a file lies outside the volume"));
                }
                Some(start)
            }
        };
        if len == 0 {
            return Err(BAD);
        }
        if runs.len() >= MAX_RUNS {
            return Err(Error::Unsupported("a file in too many pieces"));
        }
        let end = add(end(runs), len)?;
        push(runs, Run { end, at: place })?;
        b = rest.get(n.saturating_add(m)..).unwrap_or(&[]);
    }
    Ok(())
}

/// Checks a record or an index node and undoes its update sequence: the last two bytes of every
/// [`STRIDE`] hold the same number, so that a write cut halfway shows; what was there is kept at
/// the start.
fn restore(b: &mut [u8], signature: &[u8; 4]) -> Result<()> {
    const TORN: Error = Error::Corrupt("a structure of NTFS is damaged or half written");
    if sub(b, 0, 4)? != signature {
        return Err(TORN);
    }
    let (at, count) = (usize::from(le16(b, 4)?), usize::from(le16(b, 6)?));
    let sequence = sub(b, at, count.saturating_mul(2))?.to_vec();
    if count.checked_sub(1) != b.len().checked_div(STRIDE) {
        return Err(TORN);
    }
    let mut numbers = sequence.chunks_exact(2);
    let check = numbers.next().ok_or(TORN)?;
    for (part, original) in b.chunks_exact_mut(STRIDE).zip(numbers) {
        let end = part.last_chunk_mut::<2>().ok_or(TORN)?;
        if end != check {
            return Err(TORN);
        }
        end.copy_from_slice(original);
    }
    Ok(())
}

/// Calls `each` with the attributes of a record.
fn attributes(record: &[u8], mut each: impl FnMut(&[u8]) -> Result<()>) -> Result<()> {
    let mut at = usize::from(le16(record, 20)?);
    let mut before = 0;
    loop {
        let ty = le32(record, at)?;
        if ty == u32::MAX {
            return Ok(());
        }
        let len = index(u64::from(le32(record, at.saturating_add(4))?))?;
        // They go by their type, a multiple of 16.
        if len < 24 || ty < before.max(16) || ty % 16 != 0 {
            return Err(Error::Corrupt("the attributes of a file"));
        }
        before = ty;
        each(sub(record, at, len)?)?;
        at = at.saturating_add(len);
    }
}

/// Windows counts 100 ns from 1601.
fn time(t: u64) -> u64 {
    t.saturating_sub(116_444_736_000_000_000)
        .saturating_mul(100)
}

pub(crate) fn open(src: &dyn Source) -> Result<(Box<dyn Format>, Info)> {
    const BAD: Error = Error::Corrupt("the boot sector of NTFS");
    let mut bs = [0u8; 512];
    if src.size() < 512 {
        return Err(Error::Unknown);
    }
    src.read_at(0, &mut bs)?;
    if sub(&bs, 3, 8)? != b"NTFS    " {
        return Err(Error::Unknown);
    }
    // Counts too large for a byte are written as a negative power of two.
    let power = |b: u8| 1u64.checked_shl(u32::from(b.wrapping_neg())).unwrap_or(0);
    let sector = u64::from(le16(&bs, 11)?);
    let cluster = match byte(&bs, 13)? {
        n if n > 0x80 => mul(power(n), sector)?,
        n => mul(u64::from(n), sector)?,
    };
    let record = match byte(&bs, 64)? {
        n if n > 0x80 => power(n),
        n => mul(u64::from(n), cluster)?,
    };
    if !(256..=4096).contains(&sector)
        || !cluster.is_power_of_two()
        || !(512..=2 << 20).contains(&cluster)
        || !record.is_power_of_two()
        || !(512..=65536).contains(&record)
    {
        return Err(BAD);
    }
    let cluster = NonZeroU64::new(cluster).ok_or(BAD)?;
    let size = mul(le64(&bs, 40)?, sector)?;
    if size > src.size() {
        return Err(LARGER);
    }
    let mut ntfs = Ntfs {
        cluster,
        clusters: size / cluster,
        record: index(record)?,
        table: Stream::default(),
    };
    // The table is described by its own first record, of which there is a copy elsewhere.
    let first = [48, 56].map(|at| {
        let mut b = zeroed(ntfs.record)?;
        src.read_at(mul(le64(&bs, at)?, cluster.get())?, &mut b)?;
        restore(&mut b, b"FILE").map(|()| b)
    });
    let [main, copy] = first;
    ntfs.open_table(src, &main.or(copy)?)?;

    let volume = ntfs.attributes(src, VOLUME).unwrap_or_default();
    let label = volume.label.and_then(|l| ntfs.whole(src, &l, 1024).ok());
    let state = volume.state.and_then(|s| ntfs.whole(src, &s, 1024).ok());
    let flagged = state.is_some_and(|s| le16(&s, 10).is_ok_and(|f| f & 1 != 0));
    let info = Info {
        fs: "ntfs",
        label: label.map(|l| Name::from_utf16(&l).text).unwrap_or_default(),
        block: u32::try_from(cluster.get()).unwrap_or(0),
        blocks: ntfs.clusters,
        dirty: flagged || ntfs.in_use(src).unwrap_or(false),
    };
    Ok((Box::new(ntfs), info))
}

impl Ntfs {
    /// Finds the whole master file table from its first record.
    fn open_table(&mut self, src: &dyn Source, first: &[u8]) -> Result<()> {
        // When it is in many pieces, the list of the later ones is in the table too, in the
        // pieces before: each round reaches further.
        for _ in 0..16 {
            let mut a = Attributes::default();
            let result = self.gather(src, 0, first, &mut a);
            let known = |s: &Stream| match &s.body {
                Body::Runs(r) => end(r),
                Body::Here(_) => 0,
            };
            let table = a.data.unwrap_or_default();
            let grown = known(&table) > known(&self.table);
            if grown {
                self.table = table;
            }
            match result {
                Ok(()) if known(&self.table) > 0 => return Ok(()),
                Err(e) if !grown => return Err(e),
                _ => {}
            }
        }
        Err(Error::Corrupt("the master file table"))
    }

    /// Whether Windows left work in its journal: turned off without shutting down, or
    /// hibernated, which is what its fast startup does.
    fn in_use(&self, src: &dyn Source) -> Result<bool> {
        let log = self.attributes(src, LOG)?.data.unwrap_or_default();
        let mut page = zeroed(4096)?;
        // It starts with two pages that say so, written in turns: the newer one counts. There
        // are none after a tool emptied it, which leaves the volume in order.
        let mut newest = (0, false);
        for at in [0, 4096] {
            self.read_stream(src, &log, at, &mut page)?;
            if restore(&mut page, b"RSTR").is_err() {
                continue;
            }
            let area = usize::from(le16(&page, 24)?);
            let age = le64(&page, area)?;
            let users = le16(&page, area.saturating_add(12))?;
            let clean = le16(&page, area.saturating_add(14))? & 2 != 0;
            if age >= newest.0 {
                newest = (age, users != u16::MAX && !clean);
            }
        }
        Ok(newest.1)
    }

    // ---- records

    /// The record a reference leads to.
    fn record(&self, src: &dyn Source, reference: u64) -> Result<Vec<u8>> {
        let mut b = zeroed(self.record)?;
        let at = mul(reference & NUMBER, self.record as u64)?;
        if add(at, self.record as u64)? > self.table.valid {
            return Err(Error::Corrupt("a file without a record"));
        }
        self.read_all(src, &self.table, at, &mut b)?;
        restore(&mut b, b"FILE")?;
        let (uses, wanted) = (u64::from(le16(&b, 16)?), reference >> 48);
        if le16(&b, 22)? & 1 == 0 || (wanted != 0 && wanted != uses) {
            return Err(Error::Corrupt("a name of a deleted file"));
        }
        Ok(b)
    }

    fn attributes(&self, src: &dyn Source, reference: u64) -> Result<Attributes> {
        let mut out = Attributes::default();
        self.gather(
            src,
            reference & NUMBER,
            &self.record(src, reference)?,
            &mut out,
        )?;
        Ok(out)
    }

    /// Collects the attributes of file `number`, whose record is `base`, from the other records
    /// it uses too. On an error, `out` has those before it.
    fn gather(
        &self,
        src: &dyn Source,
        number: u64,
        base: &[u8],
        out: &mut Attributes,
    ) -> Result<()> {
        self.walk(src, number, base, &Attributes::has, &mut |a| {
            out.take(a, self.clusters)
        })
    }

    /// Whether `is` is true of a name of file `number`, whose record is `base`: the folder it is
    /// in, its kind and the name.
    fn is_named(
        &self,
        src: &dyn Source,
        number: u64,
        base: &[u8],
        is: &dyn Fn(u64, u8, &Name) -> bool,
    ) -> Result<bool> {
        let mut found = false;
        self.walk(src, number, base, &|ty, _| ty == NAME, &mut |a| {
            if !found && le32(a, 0)? == NAME {
                let key = value(a)?.0;
                let chars = usize::from(byte(key, 64)?);
                let name = Name::from_utf16(sub(key, 66, chars.saturating_mul(2))?);
                found = is(le64(key, 0)? & NUMBER, byte(key, 65)?, &name);
            }
            Ok(())
        })?;
        Ok(found)
    }

    /// Calls `each` with the attributes of file `number`, whose record is `base`, from the other
    /// records it uses too: all those `wanted` by their type and name, and maybe others.
    fn walk(
        &self,
        src: &dyn Source,
        number: u64,
        base: &[u8],
        wanted: &dyn Fn(u32, &[u8]) -> bool,
        each: &mut dyn FnMut(&[u8]) -> Result<()>,
    ) -> Result<()> {
        let mut lists = Attributes::default();
        attributes(base, |a| match le32(a, 0)? {
            LIST => lists.take(a, self.clusters),
            _ => Ok(()),
        })?;
        let Some(list) = lists.list else {
            return attributes(base, each);
        };
        const BAD: Error = Error::Corrupt("the list of a file's attributes");
        if list.odd {
            return Err(BAD);
        }
        let list = self.whole(src, &list, MAX_LIST)?;
        let mut left = &list[..];
        let mut other = (number, Vec::new());
        while !left.is_empty() {
            let len = usize::from(le16(left, 4)?);
            let e = sub(left, 0, len)?;
            left = left.get(len..).unwrap_or(&[]);
            // This is its last field: it has a length.
            let (ty, id) = (le32(e, 0)?, le16(e, 24)?);
            let chars = usize::from(byte(e, 6)?);
            let name = sub(e, usize::from(byte(e, 7)?), chars.saturating_mul(2))?;
            if !wanted(ty, name) {
                continue;
            }
            let reference = le64(e, 16)?;
            let record = match reference & NUMBER {
                n if n == number => base,
                n => {
                    if other.0 != n {
                        other = (n, self.record(src, reference)?);
                        if le64(&other.1, 32)? & NUMBER != number {
                            return Err(BAD);
                        }
                    }
                    &other.1
                }
            };
            let mut found = false;
            attributes(record, |a| {
                if found || le32(a, 0)? != ty || le16(a, 14)? != id {
                    return Ok(());
                }
                found = true;
                each(a)
            })?;
            if !found {
                return Err(BAD);
            }
        }
        Ok(())
    }

    fn object(&self, src: &dyn Source, reference: u64, base: &[u8]) -> Result<Object> {
        let mut a = Attributes::default();
        self.gather(src, reference & NUMBER, base, &mut a)?;
        // Every one has this, with its times.
        let info = a.info.unwrap_or_default();
        let mut odd = info.odd || info.size == 0;
        let info = self.whole(src, &info, 1024)?;
        let folder = le16(base, 22)? & 2 != 0;
        let mut kind = if folder { Kind::Dir } else { Kind::File };
        // What says that the data is not what it looks like is there twice.
        let attributes = le32(&info, 32).unwrap_or(0);
        let data = a.data.as_ref().filter(|d| d.size > 0);
        let encrypted = data.is_some_and(|d| d.flags & ENCRYPTED != 0);
        odd |= attributes & REPARSE_POINT != 0 && a.reparse.is_none();
        odd |= attributes & ALL_ENCRYPTED != 0 && data.is_some() && !encrypted;
        let mut refuse = encrypted.then_some("an encrypted file");
        if let Some(r) = a.reparse {
            let mut tag = [0u8; 4];
            self.read_stream(src, &r, 0, &mut tag)?;
            let tag = u32::from_le_bytes(tag);
            // A bit says that the file only stands for another one.
            if tag & 0x2000_0000 != 0 {
                kind = Kind::Link;
            } else if !folder {
                refuse = refuse.or(elsewhere(tag, attributes, a.data.as_ref()));
            }
        }
        // Even an empty file has data, of no bytes, and an empty folder an index.
        if kind == Kind::File && a.data.is_none() {
            return Err(Error::Corrupt("a file without data"));
        }
        if a.root.is_some() != folder {
            return Err(INDEX);
        }
        for s in [&a.data, &a.root, &a.nodes, &a.used].into_iter().flatten() {
            odd |= s.odd || s.size > self.room(s);
        }
        Ok(Object {
            id: reference,
            kind,
            size: match kind {
                Kind::File => a.data.as_ref().map_or(0, |d| d.size),
                _ => 0,
            },
            created: le64(&info, 0).map_or(0, time),
            modified: le64(&info, 8).map_or(0, time),
            links: u32::from(le16(base, 18)?),
            doubt: odd.then_some(ODD),
            data: Data::Ntfs(Arc::new(Content {
                data: a.data,
                root: a.root,
                nodes: a.nodes,
                used: a.used,
                refuse,
            })),
        })
    }

    // ---- streams

    /// How many bytes there are clusters for, or holes.
    fn room(&self, s: &Stream) -> u64 {
        match &s.body {
            Body::Here(v) => v.len() as u64,
            Body::Runs(runs) => end(runs).saturating_mul(self.cluster.get()),
        }
    }

    /// Where cluster `c` of a stream is, and how many neighbours follow it, itself included.
    fn run(&self, runs: &[Run], c: u64) -> Result<(Option<u64>, u64)> {
        let i = runs.partition_point(|r| r.end <= c);
        let run = runs.get(i).ok_or(ENDS)?;
        let start = i
            .checked_sub(1)
            .and_then(|i| runs.get(i))
            .map_or(0, |r| r.end);
        let at = run.at.map(|at| add(at, less(c, start)?)).transpose()?;
        Ok((at, less(run.end, c)?))
    }

    /// Reads `s` at byte `at`; past its end, or its valid part, there are zeros.
    fn read_stream(&self, src: &dyn Source, s: &Stream, at: u64, buf: &mut [u8]) -> Result<usize> {
        let runs = match &s.body {
            Body::Here(v) => {
                let from = usize::try_from(at)
                    .ok()
                    .and_then(|at| v.get(at..))
                    .unwrap_or(&[]);
                let mut from = from.iter();
                buf.fill_with(|| from.next().copied().unwrap_or(0));
                return Ok(buf.len());
            }
            Body::Runs(runs) => runs,
        };
        if s.unit > 0 {
            return self.read_packed(src, s, runs, at, buf);
        }
        read_pieces(src, at, buf, |at| {
            // There are clusters for what was not written yet, too.
            let (c, within) = (at / self.cluster, at % self.cluster);
            let (start, count) = self.run(runs, c)?;
            let len = less(mul(count, self.cluster.get())?, within)?;
            Ok(match (start, s.valid.checked_sub(at)) {
                (Some(c), Some(valid)) if valid > 0 => Piece {
                    place: Place::At(add(mul(c, self.cluster.get())?, within)?),
                    len: len.min(valid),
                },
                _ => Piece {
                    place: Place::Hole,
                    len,
                },
            })
        })
    }

    /// [`Ntfs::read_stream`] of all of `buf`, or an error.
    fn read_all(&self, src: &dyn Source, s: &Stream, at: u64, buf: &mut [u8]) -> Result<()> {
        match self.read_stream(src, s, at, buf)? {
            n if n == buf.len() => Ok(()),
            _ => Err(Error::Io),
        }
    }

    /// The whole of a small stream.
    fn whole(&self, src: &dyn Source, s: &Stream, max: u64) -> Result<Vec<u8>> {
        if s.size > max {
            return Err(Error::Corrupt("a structure of NTFS is too large"));
        }
        let mut b = zeroed(index(s.size)?)?;
        self.read_all(src, s, 0, &mut b)?;
        Ok(b)
    }

    /// Reads a compressed stream, a unit at a time.
    fn read_packed(
        &self,
        src: &dyn Source,
        s: &Stream,
        runs: &[Run],
        at: u64,
        buf: &mut [u8],
    ) -> Result<usize> {
        let size = mul(s.unit, self.cluster.get())?;
        if size > MAX_UNIT {
            return Err(Error::Unsupported("a file with an unknown compression"));
        }
        let (mut plain, mut packed) = (zeroed(index(size)?)?, zeroed(index(size)?)?);
        let mut done = 0usize;
        while let Some(rest) = buf.get_mut(done..).filter(|r| !r.is_empty()) {
            let at = add(at, done as u64)?;
            let within = at.checked_rem(size).unwrap_or(0);
            let first = less(at, within)? / self.cluster;
            if at >= s.valid {
                // There are clusters, or a hole, for what was not written yet, too.
                let left = self.room(s).saturating_sub(at);
                let n = index(left.min(rest.len() as u64))?;
                rest.iter_mut().take(n).for_each(|b| *b = 0);
                return match add(done as u64, n as u64)? {
                    0 => Err(ENDS),
                    n => index(n),
                };
            }
            if let Err(e) = self.unpack(src, s, runs, first, &mut plain, &mut packed) {
                return if done > 0 { Ok(done) } else { Err(e) };
            }
            let valid = index(less(s.valid, at)?.min(size))?;
            let from = plain
                .get(index(within)?..)
                .unwrap_or(&[])
                .iter()
                .take(valid);
            let mut n = 0usize;
            for (to, from) in rest.iter_mut().zip(from) {
                *to = *from;
                n = n.saturating_add(1);
            }
            done = done.saturating_add(n);
        }
        Ok(done)
    }

    /// Fills `plain` with the compression unit that starts at cluster `first` of the stream.
    fn unpack(
        &self,
        src: &dyn Source,
        s: &Stream,
        runs: &[Run],
        first: u64,
        plain: &mut [u8],
        packed: &mut [u8],
    ) -> Result<()> {
        // What compression saved is a hole at the end of the unit.
        let mut stored = 0u64;
        while stored < s.unit {
            let (Some(at), count) = self.run(runs, add(first, stored)?)? else {
                break;
            };
            let count = count.min(less(s.unit, stored)?);
            let part = sub_mut(
                packed,
                mul(stored, self.cluster.get())?,
                mul(count, self.cluster.get())?,
            )?;
            src.read_at(mul(at, self.cluster.get())?, part)?;
            stored = add(stored, count)?;
        }
        let mut saved = stored;
        while saved < s.unit {
            let (None, count) = self.run(runs, add(first, saved)?)? else {
                return Err(UNPACK);
            };
            saved = add(saved, count)?;
        }
        match stored {
            0 => plain.fill(0),
            n if n == s.unit => plain.copy_from_slice(packed),
            n => lznt1(sub(packed, 0, index(mul(n, self.cluster.get())?)?)?, plain)?,
        }
        Ok(())
    }
}

/// The index of a folder, in parts (nodes): the one in its record, and others.
struct Index<'a> {
    /// The record of the folder.
    folder: u64,
    /// How many others there are, and a bit for each, set if it is in use.
    count: u64,
    used: &'a [u8],
    /// They refer to each other by the clusters (or the sectors) before them: how many each has.
    units: u64,
    bad: &'a Bad,
}

const ENDS: Error = Error::Corrupt("a file ends before its size");
const INDEX: Error = Error::Corrupt("the index of a folder");
const ODD: Error = Error::Corrupt("the size of a file, or how it is stored");

impl Index<'_> {
    fn in_use(&self, part: u64) -> bool {
        let byte = usize::try_from(part / 8).map(|i| self.used.get(i));
        part < self.count && byte.is_ok_and(|b| b.is_some_and(|b| b >> (part % 8) & 1 == 1))
    }

    /// Whether there is a bit for each part, and none is set for a part that there is not.
    fn fits(&self) -> bool {
        let (whole, rest) = (self.count / 8, self.count % 8);
        let over = |(i, b): (u64, &u8)| match i.checked_sub(whole) {
            None => false,
            Some(0) => b >> rest != 0,
            Some(_) => *b != 0,
        };
        self.count <= (self.used.len() as u64).saturating_mul(8) && !(0..).zip(self.used).any(over)
    }

    /// Calls `each` with the entries of an index node from byte `from` of it on: there is room for
    /// them from byte `first` on. `node` goes in their positions. Returns false once `each` did.
    fn entries(
        &self,
        b: &[u8],
        first: usize,
        (node, from): (u64, u64),
        each: &mut dyn FnMut(Found, u64) -> bool,
    ) -> Result<bool> {
        const HAS_PART: u16 = 1;
        const LAST: u16 = 2;
        let b = sub(b, 0, index(u64::from(le32(b, 4)?))?)?;
        let mut at = index(u64::from(le32(b, 0)?))?;
        // Windows leaves some room before the first of the root folder, and Linux of any other. If
        // there is something there, this leaves entries out.
        let room = b.get(first..at);
        if room.is_some_and(|room| room.iter().any(|&b| b != 0)) {
            self.bad.mark(INDEX);
        }
        loop {
            let e = b.get(at..).ok_or(INDEX)?;
            let (len, key) = (usize::from(le16(e, 8)?), usize::from(le16(e, 10)?));
            let flags = le16(e, 12)?;
            let e = sub(e, 0, len)?;
            let next = at.saturating_add(len);
            // Those with names before this one's are in another part.
            if flags & HAS_PART != 0 {
                let part = le64(e, len.checked_sub(8).ok_or(INDEX)?)?;
                let whole = part.checked_rem(self.units) == Some(0);
                if !whole || !self.in_use(part.checked_div(self.units).unwrap_or(0)) {
                    self.bad.mark(INDEX);
                }
            }
            if flags & LAST != 0 {
                // It names nothing, and leaves no room for more.
                return match b.len().saturating_sub(next) {
                    0..16 => Ok(true),
                    _ => Err(INDEX),
                };
            }
            // A longer one would hide those after it.
            let part = if flags & HAS_PART != 0 { 8 } else { 0 };
            if len
                != key
                    .saturating_add(16)
                    .next_multiple_of(8)
                    .saturating_add(part)
            {
                return Err(INDEX);
            }
            let key = sub(e, 16, key)?;
            if at as u64 >= from {
                // Its length was right, so whatever else is wrong costs only this name.
                let found = entry(le64(e, 0)?, key, self.folder).unwrap_or_else(|e| {
                    self.bad.mark(e);
                    None
                });
                if let Some(found) = found
                    && !each(found, node << 16 | next as u64)
                {
                    return Ok(false);
                }
            }
            at = next;
        }
    }
}

/// A file named in `folder` by `key`; none for one of the file system's own. There are copies of
/// its size and times in `key`, which Windows lists too: they may be late, and then the size is
/// often 0.
fn entry(reference: u64, key: &[u8], folder: u64) -> Result<Option<Found>> {
    let chars = usize::from(byte(key, 64)?);
    let name = sub(key, 66, chars.saturating_mul(2))?;
    // The key ends with the name: one of another length may be another file's.
    if chars == 0
        || key.len() != 66usize.saturating_add(name.len())
        || le64(key, 0)? & NUMBER != folder
    {
        return Err(INDEX);
    }
    // The root has the file system's own.
    if reference & NUMBER < FIRST_USER {
        let own = folder == ROOT && (name == b".\0" || name.starts_with(b"$\0"));
        return own.then_some(None).ok_or(INDEX);
    }
    let attributes = le32(key, 56)?;
    let folder = attributes & DIRECTORY != 0;
    let size = le64(key, 48)?;
    let object = Object {
        id: reference,
        kind: if folder { Kind::Dir } else { Kind::File },
        size: if folder { 0 } else { size },
        modified: time(le64(key, 16)?),
        created: time(le64(key, 8)?),
        links: 1,
        doubt: None,
        data: Data::Unread,
    };
    Ok(Some(Found {
        name: Name::from_utf16(name),
        object,
        sure: folder == (size == 0) && attributes & REPARSE_POINT == 0,
        second: byte(key, 65)? == DOS,
    }))
}

/// Why the data of a file with this reparse tag is not (all) in it, if so.
fn elsewhere(tag: u32, attributes: u32, data: Option<&Stream>) -> Option<&'static str> {
    const NOT_HERE: u32 = OFFLINE | 0x4_0000 | 0x40_0000;
    match tag {
        0x8000_0017 => Some("a file compressed by Windows (compact)"),
        0x8000_0013 => Some("a deduplicated file"),
        // OneDrive and the like: with the data here, or only the name.
        t if t & 0xffff_0fff == 0x9000_001a => {
            let hole = data.is_some_and(|d| match &d.body {
                Body::Runs(r) => d.valid < d.size || r.iter().any(|r| r.at.is_none()),
                Body::Here(_) => false,
            });
            (hole || attributes & NOT_HERE != 0).then_some("a file kept in the cloud")
        }
        _ => Some("a file whose data is kept elsewhere"),
    }
}

fn sub_mut(b: &mut [u8], at: u64, len: u64) -> Result<&mut [u8]> {
    let (at, len) = (index(at)?, index(len)?);
    b.get_mut(at..).and_then(|b| b.get_mut(..len)).ok_or(UNPACK)
}

const UNPACK: Error = Error::Corrupt("a compressed file");

/// Unpacks LZNT1: chunks of 4096 bytes, each with a header. After the last there are zeros: a
/// file may have grown since. But nobody keeps a unit of zeros as one without chunks.
fn lznt1(mut packed: &[u8], out: &mut [u8]) -> Result<()> {
    if le16(packed, 0)? == 0 {
        return Err(UNPACK);
    }
    for chunk in out.chunks_mut(4096) {
        let head = le16(packed, 0).unwrap_or(0);
        if head == 0 {
            chunk.fill(0); // and so do the others
            continue;
        }
        if head >> 12 & 7 != 3 {
            return Err(UNPACK);
        }
        let len = usize::from(head & 0xfff).saturating_add(1);
        let body = sub(packed, 2, len)?;
        packed = packed.get(len.saturating_add(2)..).unwrap_or(&[]);
        if head & 0x8000 == 0 {
            let mut from = body.iter();
            chunk.fill_with(|| from.next().copied().unwrap_or(0));
        } else {
            unpack_chunk(body, chunk)?;
        }
    }
    Ok(())
}

/// A byte of flags, then eight items: bytes, or pairs of how far back to copy from and how much.
fn unpack_chunk(body: &[u8], out: &mut [u8]) -> Result<()> {
    let (mut i, mut at) = (0usize, 0usize);
    while let Some(&flags) = body.get(i) {
        i = i.saturating_add(1);
        for bit in 0..8 {
            if i >= body.len() {
                break;
            }
            if flags >> bit & 1 == 0 {
                *out.get_mut(at).ok_or(UNPACK)? = byte(body, i)?;
                (i, at) = (i.saturating_add(1), at.saturating_add(1));
                continue;
            }
            let pair = le16(body, i)?;
            i = i.saturating_add(2);
            // The further into the chunk, the more bits tell how far back.
            let before = at.checked_sub(1).ok_or(UNPACK)?;
            let far = (before >> 4)
                .checked_ilog2()
                .map_or(0, |n| n.saturating_add(1))
                .min(8);
            let bits = 12u32.saturating_sub(far);
            let back = usize::from(pair >> bits).saturating_add(1);
            let len = usize::from(pair & (0xfff >> far)).saturating_add(3);
            for _ in 0..len {
                let b = at
                    .checked_sub(back)
                    .and_then(|a| out.get(a))
                    .copied()
                    .ok_or(UNPACK)?;
                *out.get_mut(at).ok_or(UNPACK)? = b;
                at = at.saturating_add(1);
            }
        }
    }
    out.iter_mut().skip(at).for_each(|b| *b = 0);
    Ok(())
}

fn content(o: &Object) -> Result<&Content> {
    match &o.data {
        Data::Ntfs(c) => Ok(c),
        _ => Err(FOREIGN),
    }
}

impl Format for Ntfs {
    fn root(&self, src: &dyn Source) -> Result<Object> {
        self.object(src, ROOT, &self.record(src, ROOT)?)
    }

    fn free(&self, src: &dyn Source) -> Result<u64> {
        // A bit for each cluster, set if it is in use.
        let map = self.attributes(src, BITMAP)?.data.unwrap_or_default();
        let mut part = zeroed(65536)?;
        let (mut at, mut free) = (0u64, 0u64);
        while at < self.clusters / 8 {
            let n = index(less(self.clusters / 8, at)?.min(65536))?;
            let b = part.get_mut(..n).ok_or(Error::NoMemory)?;
            self.read_all(src, &map, at, b)?;
            free = b
                .iter()
                .fold(free, |f, b| f.saturating_add(u64::from(b.count_zeros())));
            at = add(at, n as u64)?;
        }
        let mut last = [0u8; 1];
        self.read_stream(src, &map, at, &mut last)?;
        let rest = (0..self.clusters % 8)
            .filter(|i| u64::from(last[0]) >> i & 1 == 0)
            .count();
        add(free, rest as u64)
    }

    /// A position is a node (0: the one in the record) and, in its low 16 bits, a byte of it.
    /// The nodes go in the order they are stored in, not in that of the names.
    fn scan(
        &self,
        src: &dyn Source,
        dir: &Object,
        from: u64,
        bad: &Bad,
        each: &mut dyn FnMut(Found, u64) -> bool,
    ) -> Result<()> {
        let c = content(dir)?;
        let Some(Stream {
            body: Body::Here(root),
            ..
        }) = &c.root
        else {
            return Err(INDEX);
        };
        let size = u64::from(le32(root, 8)?);
        if !size.is_power_of_two() || !(512..=65536).contains(&size) {
            return Err(INDEX);
        }
        let used = c.used.as_ref().map(|u| self.whole(src, u, MAX_LIST));
        let (used, unread) = match used.transpose() {
            Ok(u) => (u.unwrap_or_default(), None),
            Err(e) => (Vec::new(), Some(e)),
        };
        let index = Index {
            folder: dir.id & NUMBER,
            count: c
                .nodes
                .as_ref()
                .and_then(|n| n.size.checked_div(size))
                .unwrap_or(0),
            used: &used,
            units: match size >= self.cluster.get() {
                true => size / self.cluster,
                false => size / 512,
            },
            bad,
        };
        let (mut node, mut at) = (from >> 16, from & 0xffff);
        if node == 0 {
            match index.entries(root.get(16..).ok_or(INDEX)?, 16, (0, at), each) {
                Ok(true) => {}
                Ok(false) => return Ok(()),
                Err(e) => bad.note(e)?,
            }
            (node, at) = (1, 0);
        }
        if let Some(e) = unread {
            return Err(e);
        }
        if !index.fits() {
            bad.mark(INDEX);
        }
        let Some(nodes) = &c.nodes else {
            // Then the one in the record has to be all of them.
            return match le32(root, 28)? & 1 {
                0 => Ok(()),
                _ => Err(INDEX),
            };
        };
        let count = index.count.min(mul(used.len() as u64, 8)?);
        let mut b = zeroed(crate::bytes::index(size)?)?;
        while node <= count {
            let i = node.saturating_sub(1);
            if index.in_use(i) {
                let read = self
                    .read_all(src, nodes, mul(i, size)?, &mut b)
                    .and_then(|()| restore(&mut b, b"INDX"))
                    .and_then(|()| {
                        // It knows which one it is.
                        if le64(&b, 16)? != mul(i, index.units)? {
                            return Err(INDEX);
                        }
                        // Its entries come after what `restore` used.
                        let kept = usize::from(le16(&b, 6)?).saturating_mul(2);
                        let first = usize::from(le16(&b, 4)?).saturating_add(kept);
                        let first = first.next_multiple_of(8).saturating_sub(24);
                        index.entries(b.get(24..).ok_or(INDEX)?, first, (node, at), each)
                    });
                match read {
                    Ok(true) => {}
                    Ok(false) => return Ok(()),
                    Err(e) => bad.note(e)?,
                }
            }
            (node, at) = (node.saturating_add(1), 0);
        }
        Ok(())
    }

    /// A file has all its names in its record too, each with the folder it is in.
    fn complete(&self, src: &dyn Source, dir: &Object, found: &Found) -> Result<Object> {
        let id = found.object.id;
        let base = self.record(src, id)?;
        let object = self.object(src, id, &base)?;
        let named = self.is_named(src, id & NUMBER, &base, &|folder, _, name| {
            folder == dir.id & NUMBER && *name == found.name
        });
        match named {
            Ok(true) => Ok(object),
            _ => Ok(Object {
                doubt: Some(OTHER),
                ..object
            }),
        }
    }

    fn is_second(&self, src: &dyn Source, dir: &Object, found: &Found) -> Result<bool> {
        let id = found.object.id;
        self.is_named(
            src,
            id & NUMBER,
            &self.record(src, id)?,
            &|folder, kind, name| folder == dir.id & NUMBER && kind == DOS && *name == found.name,
        )
    }

    fn read(
        &self,
        src: &dyn Source,
        file: &Object,
        _: &mut Hint,
        at: u64,
        buf: &mut [u8],
    ) -> Result<usize> {
        let c = content(file)?;
        match (c.refuse, &c.data) {
            (Some(why), _) => Err(Error::Unsupported(why)),
            (None, Some(d)) => self.read_stream(src, d, at, buf),
            (None, None) => Err(Error::Corrupt("a file without data")),
        }
    }

    fn target(&self, _: &dyn Source, _: &Object) -> Result<Vec<u8>> {
        // They name a drive letter, which says nothing here.
        Err(Error::Unsupported("a link of Windows"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lznt1_of_the_specification() {
        // The example of [MS-XCA] 3.3.
        let packed = [
            0x38, 0xb0, 0x88, 0x46, 0x23, 0x20, 0x00, 0x20, 0x47, 0x20, 0x41, 0x00, 0x10, 0xa2,
            0x47, 0x01, 0xa0, 0x45, 0x20, 0x44, 0x00, 0x08, 0x45, 0x01, 0x50, 0x79, 0x00, 0xc0,
            0x45, 0x20, 0x05, 0x24, 0x13, 0x88, 0x05, 0xb4, 0x02, 0x4a, 0x44, 0xef, 0x03, 0x58,
            0x02, 0x8c, 0x09, 0x16, 0x01, 0x48, 0x45, 0x00, 0xbe, 0x00, 0x9e, 0x00, 0x04, 0x01,
            0x18, 0x90, 0x00,
        ];
        let plain = b"F# F# G A A G F# E D D E F# F# E E F# F# G A A G F# E D D E F# E D D E \
            E F# D E F# G F# D E F# G F# E D E A F# F# G A A G F# E D D E F# E D D\0";
        let mut out = vec![0xff; 8192];
        lznt1(&packed, &mut out).unwrap();
        assert_eq!(&out[..plain.len()], plain);
        assert!(out[plain.len()..].iter().all(|&b| b == 0));
        // Copying from before the start, past the end, a chunk cut short, one of nothing that
        // this is, and none.
        for bad in [
            &[0, 0, 0x38, 0xb0][..],
            &[0x02, 0xb0, 0x01, 0x00, 0x00],
            &[0x05, 0xb0, 0x02, 0x41, 0xff, 0x0f],
            &[0xff, 0xb0],
            &b"text".repeat(3000),
        ] {
            assert!(lznt1(bad, &mut out).is_err(), "{:x?}", &bad[..2]);
        }
    }

    #[test]
    fn lists_of_clusters() {
        let list = |b: &[u8]| {
            let mut r = Vec::new();
            append(&mut r, b, 0x10000).map(|()| r)
        };
        let run = |end, at| Run { end, at };
        // 24 clusters at 0x5634; 16 at 16 before that; a hole of 8; 1 after it, relative to the
        // one before the hole.
        let b = [
            0x21, 0x18, 0x34, 0x56, 0x11, 0x10, 0xf0, 0x01, 0x08, 0x11, 0x01, 0x20, 0x00, 0x99,
        ];
        let want = [
            run(24, Some(0x5634)),
            run(40, Some(0x5624)),
            run(48, None),
            run(49, Some(0x5644)),
        ];
        assert_eq!(list(&b).unwrap(), want);
        assert_eq!(list(&[]), Ok(vec![]));
        // More than anybody has.
        let many = [0x11, 1, 0].repeat(MAX_RUNS);
        assert_eq!(list(&many).unwrap().len(), MAX_RUNS);
        let more = Error::Unsupported("a file in too many pieces");
        assert_eq!(list(&[&many[..], &[0x11, 1, 0]].concat()), Err(more));
        // Eight bytes of each; before the start of the volume; past its end; of no length.
        assert!(list(&[0x88, 1, 0, 0, 0, 0, 0, 0, 0, 0xff, 0, 0, 0, 0, 0, 0, 0]).is_ok());
        for bad in [
            &[0x11, 1, 0xff][..],
            &[0x31, 2, 0xff, 0xff, 0],
            &[0x11, 0, 1],
            &[0x91, 1],
            &[0x21, 1, 1],
        ] {
            assert!(list(bad).is_err(), "{bad:x?}");
        }
        // Numbers of more bytes than there are, and a length of none.
        for head in [0x19, 0x91, 0x10] {
            let b = [&[head, 1], &[0; 20][..]].concat();
            let why = Error::Corrupt("the clusters of a file");
            assert_eq!(list(&b), Err(why), "{head:x}");
        }
    }

    #[test]
    fn half_written_structures_show() {
        let mut b = vec![0u8; 1024];
        b[..8].copy_from_slice(&[b'F', b'I', b'L', b'E', 48, 0, 3, 0]);
        b[48..54].copy_from_slice(&[7, 0, b'a', b'b', b'c', b'd']);
        for end in [510, 1022] {
            b[end..end + 2].copy_from_slice(&[7, 0]);
        }
        let mut good = b.clone();
        restore(&mut good, b"FILE").unwrap();
        assert_eq!((&good[510..512], &good[1022..]), (&b"ab"[..], &b"cd"[..]));
        assert!(restore(&mut good, b"INDX").is_err());
        for at in [510, 1022, 6, 4] {
            let mut torn = b.clone();
            torn[at] = 9;
            assert!(restore(&mut torn, b"FILE").is_err(), "{at}");
        }
    }

    struct Ram(Vec<u8>);

    impl Source for Ram {
        fn size(&self) -> u64 {
            self.0.len() as u64
        }
        fn read_at(&self, at: u64, buf: &mut [u8]) -> Result<()> {
            let at = at as usize;
            buf.copy_from_slice(self.0.get(at..at + buf.len()).ok_or(Error::Io)?);
            Ok(())
        }
    }

    /// A file that was made larger but not written yet has old data of others after its valid
    /// part: it must not show.
    #[test]
    fn what_was_not_written_reads_as_zeros() {
        let ntfs = volume(32);
        let stream = |unit| Stream {
            size: 4000,
            valid: 1000,
            unit,
            flags: 0,
            odd: false,
            body: Body::Runs(vec![Run {
                end: 16,
                at: Some(4),
            }]),
        };
        for unit in [0, 2, 16] {
            let mut buf = vec![1u8; 4000];
            let disk = Ram(vec![0xaa; 16384]);
            assert_eq!(
                ntfs.read_stream(&disk, &stream(unit), 0, &mut buf),
                Ok(4000)
            );
            assert!(
                buf[..1000] == [0xaa; 1000] && buf[1000..] == [0; 3000],
                "{unit}"
            );
            assert_eq!(
                ntfs.read_stream(&disk, &stream(unit), 990, &mut buf[..20]),
                Ok(20)
            );
            assert_eq!(buf[..20], [[0xaa; 10], [0; 10]].concat());
        }
    }

    /// A compressed file whose clusters end before its size.
    #[test]
    fn a_compressed_file_cut_short() {
        let ntfs = volume(32);
        let stream = |size, runs: &[Run]| Stream {
            size,
            valid: size,
            unit: 16,
            flags: 1,
            odd: false,
            body: Body::Runs(runs.to_vec()),
        };
        let run = |end, at| Run { end, at };
        let mut disk = Ram(vec![0xaa; 32 * 512]);
        let mut buf = vec![1u8; 100];
        // The second unit (8 KiB) has no clusters: it is not a hole.
        let cut = stream(12000, &[run(16, Some(0))]);
        let ends = Error::Corrupt("a file ends before its size");
        assert_eq!(ntfs.read_stream(&disk, &cut, 9000, &mut buf), Err(ends));
        assert_eq!(ntfs.read_stream(&disk, &cut, 8100, &mut buf), Ok(92));
        // Nor is one that has some of them.
        let cut = stream(12000, &[run(16, Some(0)), run(18, Some(16))]);
        assert_eq!(ntfs.read_stream(&disk, &cut, 9000, &mut buf), Err(ends));
        // What compression saves is at the end of a unit, not before or between its clusters.
        for (first, then) in [(None, Some(2)), (Some(2), None)] {
            let odd = [
                run(4, first),
                run(6, then),
                run(10, Some(20)),
                run(16, None),
            ];
            let odd = stream(8192, &odd);
            assert_eq!(ntfs.read_stream(&disk, &odd, 0, &mut buf), Err(UNPACK));
        }
        // Two chunks of 4096 bytes in the first cluster, or only one, of a file that has grown
        // since then.
        let chunk = |b: u8| [&[0x03, 0xb0, 0x02, b][..], &0x0ffcu16.to_le_bytes()].concat();
        let packed = stream(8192, &[run(1, Some(0)), run(16, None)]);
        let mut buf = vec![1u8; 8192];
        for (data, second) in [
            ([chunk(b'x'), chunk(b'y'), vec![0, 0]].concat(), b'y'),
            ([chunk(b'x'), vec![0, 0]].concat(), 0),
        ] {
            disk.0[..data.len()].copy_from_slice(&data);
            assert_eq!(ntfs.read_stream(&disk, &packed, 0, &mut buf), Ok(8192));
            assert!(buf[..4096] == [b'x'; 4096] && buf[4096..] == [second; 4096]);
        }
    }

    // ---- records made by hand

    fn volume(clusters: u64) -> Ntfs {
        Ntfs {
            cluster: NonZeroU64::new(512).unwrap(),
            clusters,
            record: 1024,
            table: Stream::default(),
        }
    }

    fn put(b: &mut [u8], at: usize, n: usize, v: u64) {
        b[at..at + n].copy_from_slice(&v.to_le_bytes()[..n]);
    }

    /// An attribute whose value is in the record.
    fn here(ty: u64, id: u64, value: &[u8]) -> Vec<u8> {
        let mut a = vec![0u8; 24];
        a.extend(value);
        a.resize(a.len().next_multiple_of(8), 0);
        let len = a.len() as u64;
        for (at, n, v) in [
            (0, 4, ty),
            (4, 4, len),
            (14, 2, id),
            (16, 4, value.len() as u64),
            (20, 2, 24),
        ] {
            put(&mut a, at, n, v);
        }
        a
    }

    /// The data of a file of `size` bytes, or a part: its clusters from `first` to `last`, whose
    /// places `list` says.
    fn data(id: u64, first: u64, last: u64, size: u64, list: &[u8]) -> Vec<u8> {
        let mut a = vec![0u8; 64];
        a.extend(list);
        a.resize((a.len() + 1).next_multiple_of(8), 0);
        let len = a.len() as u64;
        for (at, n, v) in [
            (0, 4, 0x80),
            (4, 4, len),
            (8, 1, 1),
            (14, 2, id),
            (16, 8, first),
            (24, 8, last),
            (32, 2, 64),
            (48, 8, size),
            (56, 8, size),
        ] {
            put(&mut a, at, n, v);
        }
        a
    }

    /// An attribute list: of each part of the data, its first cluster, its record and its number.
    fn parts(parts: &[(u64, u64, u64)]) -> Vec<u8> {
        let mut list = Vec::new();
        for &(first, record, id) in parts {
            let mut e = [0u8; 32];
            for (at, n, v) in [
                (0, 4, 0x80),
                (4, 2, 32),
                (7, 1, 26),
                (8, 8, first),
                (16, 8, record),
                (24, 2, id),
            ] {
                put(&mut e, at, n, v);
            }
            list.extend(e);
        }
        here(0x20, 0, &list)
    }

    /// A record in use, with these attributes, that belongs to `base` (0: to itself).
    fn record(base: u64, attributes: &[Vec<u8>]) -> Vec<u8> {
        let mut r = vec![0u8; 1024];
        r[..4].copy_from_slice(b"FILE");
        for (at, n, v) in [
            (4, 2, 48),
            (6, 2, 3),
            (16, 2, 1),
            (20, 2, 56),
            (22, 2, 1),
            (32, 8, base),
        ] {
            put(&mut r, at, n, v);
        }
        let mut at = 56;
        for a in attributes {
            r[at..at + a.len()].copy_from_slice(a);
            at += a.len();
        }
        put(&mut r, at, 4, 0xffff_ffff);
        // The update sequence: 1 at the end of each part, what was there after it.
        r[48] = 1;
        for (i, end) in [510, 1022].into_iter().enumerate() {
            let was = [r[end], r[end + 1]];
            r[50 + 2 * i..][..2].copy_from_slice(&was);
            r[end..end + 2].copy_from_slice(&[1, 0]);
        }
        r
    }

    /// Two parts of the data of a file in one record: each is found by its number.
    #[test]
    fn two_parts_in_one_record() {
        let ntfs = volume(100);
        let mut base = record(
            0,
            &[
                parts(&[(0, 7, 3), (2, 7, 4)]),
                data(4, 2, 4, 0, &[0x11, 3, 50]),
                data(3, 0, 1, 2500, &[0x11, 2, 10]),
            ],
        );
        restore(&mut base, b"FILE").unwrap();
        let mut a = Attributes::default();
        ntfs.gather(&Ram(vec![]), 7, &base, &mut a).unwrap();
        let s = a.data.unwrap();
        let Body::Runs(runs) = &s.body else { panic!() };
        let (first, second) = (
            Run {
                end: 2,
                at: Some(10),
            },
            Run {
                end: 5,
                at: Some(50),
            },
        );
        assert_eq!((s.size, &runs[..]), (2500, &[first, second][..]));
    }

    /// Two that start at the same cluster are not parts of one: there is one of each kind, and
    /// nobody can tell which it is.
    #[test]
    fn one_of_each() {
        let ntfs = volume(100);
        let one = data(3, 0, 1, 1000, &[0x11, 2, 10]);
        for (other, odd) in [
            (data(4, 0, 1, 1000, &[0x11, 2, 50]), true),
            (data(4, 2, 3, 0, &[0x11, 2, 50]), false),
            (here(0x80, 4, b"text"), true),
        ] {
            let mut base = record(0, &[one.clone(), other]);
            restore(&mut base, b"FILE").unwrap();
            let mut a = Attributes::default();
            ntfs.gather(&Ram(vec![]), 7, &base, &mut a).unwrap();
            let s = a.data.unwrap();
            let Body::Runs(runs) = &s.body else { panic!() };
            assert_eq!((s.odd, s.size, runs[0].at), (odd, 1000, Some(10)));
        }
    }

    /// A master file table in three pieces, where the second is described in the first and the
    /// third in the second.
    #[test]
    fn a_table_in_pieces() {
        let mut ntfs = volume(400);
        let size = 48 * 1024;
        let first = record(
            0,
            &[
                parts(&[(0, 0, 1), (32, 15, 1), (64, 20, 1)]),
                data(1, 0, 31, size, &[0x11, 32, 10]),
            ],
        );
        // Records 15, 20 and 40; a piece has 16 of them, of two clusters each.
        let mut disk = Ram(vec![0; 400 * 512]);
        for (at, r) in [
            (10 + 15 * 2, data(1, 32, 63, size, &[0x21, 32, 100, 0])),
            (100 + 4 * 2, data(1, 64, 95, size, &[0x21, 32, 200, 0])),
            (200 + 8 * 2, here(0x80, 1, b"in the last piece")),
        ] {
            disk.0[at * 512..][..1024].copy_from_slice(&record(0, &[r]));
        }
        let mut base = first.clone();
        restore(&mut base, b"FILE").unwrap();
        ntfs.open_table(&disk, &base).unwrap();
        let last = ntfs.attributes(&disk, 40).unwrap().data.unwrap();
        assert_eq!(ntfs.whole(&disk, &last, 100).unwrap(), b"in the last piece");
        // Without the second piece the third cannot be found, and that is an error.
        disk.0[(10 + 15 * 2) * 512..][..4].fill(0);
        assert!(volume(400).open_table(&disk, &base).is_err());
    }
}
