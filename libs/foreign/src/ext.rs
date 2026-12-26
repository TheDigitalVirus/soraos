//! ext2, ext3 and ext4, whose checksums of its own structures are checked.

use alloc::borrow::Cow;
use alloc::boxed::Box;
use alloc::vec::Vec;
use core::num::{NonZeroU32, NonZeroU64};

use crate::bytes::{
    Piece, Place, add, byte, index, le16, le32, less, mul, read_pieces, sub, zeroed,
};
use crate::name::Name;
use crate::volume::{
    Bad, DOUBT, Data, FOREIGN, Format, Found, Hint, Info, Kind, LARGER, OTHER, Object,
};
use crate::{Error, Result, Source};

const ROOT: u32 = 2;

/// Features a reader has to know; the others are refused.
const RECOVER: u32 = 0x4;
const WIDE: u32 = 0x80;
const LARGE_FOLDERS: u32 = 0x4000;
const KNOWN: u32 = RECOVER
    | 0x2 // folders say what kind of file each name is of
    | WIDE
    | LARGE_FOLDERS
    | 0x40 // extents
    | 0x100 // protection against two computers mounting it
    | 0x200 // flex_bg
    | LARGE_ATTRIBUTES
    | SEED
    | 0x8000 // data in the inode (those files are refused)
    | 0x1_0000 // encrypted files (refused too)
    | 0x2_0000; // folders where case does not matter (it does here)

/// Features that say what the number of blocks in an inode is: with more bits; of blocks given
/// out by the dozen; with those of its large attributes.
const HUGE_FILES: u32 = 0x8;
const BIGALLOC: u32 = 0x200;
const LARGE_ATTRIBUTES: u32 = 0x400;

/// Features that say which checksums there are, and what they start from.
const GROUP_SUMS: u32 = 0x10;
const SUMS: u32 = 0x400;
const SEED: u32 = 0x2000;

/// Flags of an inode.
const ENCRYPTED: u32 = 0x800;
const TREE_INSIDE: u32 = 0x1000;
const COUNTS_BLOCKS: u32 = 0x4_0000;
const EXTENTS: u32 = 0x8_0000;
/// It has blocks after its end: checksums of its data, or some kept for it to grow.
const MORE_AFTER: u32 = 0x10_0000 | 0x40_0000;
const INSIDE: u32 = 0x1000_0000;

/// Longest target of a symbolic link.
const MAX_TARGET: u64 = 4096;
/// Blocks that extents can number.
const MAX_BLOCKS: u64 = 1 << 32;

const START: Error = Error::Corrupt("the start of an ext volume");
const TREE: Error = Error::Corrupt("the block tree of a file");
const SIZE: Error = Error::Corrupt("the size of a file");
const FOLDER: Error = Error::Corrupt("the blocks of a folder");
const LINK: Error = Error::Corrupt("the target of a link");
const INODE: Error = Error::Corrupt("the inode of a file");

/// The checksums that a volume has of its own structures, and what they start from.
#[derive(Clone, Copy)]
enum Sums {
    None,
    /// CRC-16, and only of the group descriptors: the first versions of ext4.
    Groups(u32),
    /// CRC-32C, of all but blocks with block numbers and the targets of links.
    All(u32),
}

struct Ext {
    /// Bytes per block, and in all.
    block: NonZeroU64,
    size: u64,
    inodes: u32,
    inodes_per_group: NonZeroU32,
    inode_size: u64,
    /// Where the group descriptors start, and the size of each.
    groups: u64,
    group_size: u64,
    sums: Sums,
    /// Whether the size of a folder has its upper half too.
    large_folders: bool,
    /// Whether the number of blocks in an inode has its upper half, and is only of a file and
    /// its tree.
    huge_files: bool,
    exact: bool,
    free: u64,
}

/// Where the data of an inode is.
#[derive(Clone, Copy)]
pub struct Map {
    /// Its 60 bytes: the root of an extent tree, 15 block numbers, or a short link's target.
    root: [u8; 60],
    extents: bool,
    /// The bytes of a folder.
    bytes: u64,
    /// How many blocks the inode says there are, those of the tree included, if it can be told.
    blocks: Option<u64>,
    /// Whether there may be some after the end.
    more_after: bool,
    /// What the checksums of a folder's blocks and of an extent tree's nodes start from.
    seed: Option<u32>,
    /// A folder with a hash tree.
    tree: bool,
    /// Why it cannot be read.
    refuse: Option<&'static str>,
}

/// Neighbouring blocks of a file: where the first one is (none: a hole), and how many there are.
type Run = (Option<u64>, u64);

/// An entry of a node of an extent tree: the blocks of the file from `first` on, and where they
/// are, or the node for them.
#[derive(Clone, Copy)]
struct Extent {
    first: u64,
    len: u64,
    at: u64,
    /// Or only given out, and to be read as zeros.
    written: bool,
}

pub(crate) fn open(src: &dyn Source) -> Result<(Box<dyn Format>, Info)> {
    let mut sb = [0u8; 1024];
    if src.size() < 2048 {
        return Err(Error::Unknown);
    }
    src.read_at(1024, &mut sb)?;
    let log = le32(&sb, 24)?;
    let revision = le32(&sb, 76)?;
    // The signature is short: the geometry has to make sense too.
    if le16(&sb, 56)? != 0xef53 || log > 6 || le32(&sb, 20)? > 1 {
        return Err(Error::Unknown);
    }
    let block = 1024u64 << log;
    // The first revision had none of them, but they count if they are there, as for Linux.
    let (compat, incompat, read_only) = (le32(&sb, 92)?, le32(&sb, 96)?, le32(&sb, 100)?);
    let sums = match read_only {
        r if r & SUMS != 0 => Sums::All(match incompat & SEED {
            0 => crc32c(u32::MAX, sub(&sb, 104, 16)?),
            _ => le32(&sb, 624)?,
        }),
        r if r & GROUP_SUMS != 0 => Sums::Groups(crc16(0xffff, sub(&sb, 104, 16)?)),
        _ => Sums::None,
    };
    if matches!(sums, Sums::All(_)) && crc32c(u32::MAX, sub(&sb, 0, 1020)?) != le32(&sb, 1020)? {
        return Err(START);
    }
    let high = |at: usize| match incompat & WIDE {
        0 => Ok(0),
        _ => le32(&sb, at).map(|v| u64::from(v) << 32),
    };
    let inode_size = match (revision, le16(&sb, 88)?) {
        (0, 0) => 128,
        (_, size) => u64::from(size),
    };
    let blocks = u64::from(le32(&sb, 4)?) | high(336)?;
    let (Some(block), Some(blocks_per_group), Some(inodes_per_group)) = (
        NonZeroU64::new(block),
        NonZeroU32::new(le32(&sb, 32)?),
        NonZeroU32::new(le32(&sb, 40)?),
    ) else {
        return Err(Error::Unknown);
    };
    if inode_size < 128 || !inode_size.is_power_of_two() || inode_size > block.get() || blocks == 0
    {
        return Err(Error::Unknown);
    }
    if incompat & !KNOWN != 0 {
        return Err(Error::Unsupported(match incompat & !KNOWN {
            0x1 => "ext2 with compression",
            0x8 => "the journal of another ext volume",
            0x10 => "ext4 with descriptors in groups (meta_bg)",
            _ => "ext4 with features unknown here",
        }));
    }
    let size = mul(blocks, block.get())?;
    if size > src.size() {
        return Err(LARGER);
    }
    // With another of these numbers a file would be the one of another group. All groups have as
    // many inodes; and a descriptor has 32 bytes, or 64 in all volumes that say how many: it could
    // be more, but nothing would tell a wrong number from that.
    let inodes = le32(&sb, 0)?;
    let groups = less(blocks, u64::from(le32(&sb, 20)?))?.div_ceil(blocks_per_group.get().into());
    if mul(groups, inodes_per_group.get().into())? != u64::from(inodes) {
        return Err(START);
    }
    let group_size = match u64::from(le16(&sb, 254)?) {
        0..=32 if incompat & WIDE == 0 => 32,
        _ if revision == 0 && incompat & WIDE == 0 => 32, // there was no such number
        64 if incompat & WIDE != 0 => 64,
        128 | 256 | 512 | 1024 if incompat & WIDE != 0 => {
            return Err(Error::Unsupported("ext4 with large group descriptors"));
        }
        _ => return Err(START),
    };
    let ext = Ext {
        block,
        size,
        inodes,
        inodes_per_group,
        inode_size,
        // In the block after this one.
        groups: mul(add(1024 / block, 1)?, block.get())?,
        group_size,
        sums,
        large_folders: incompat & LARGE_FOLDERS != 0,
        huge_files: read_only & HUGE_FILES != 0,
        exact: read_only & BIGALLOC == 0 && incompat & LARGE_ATTRIBUTES == 0,
        free: (u64::from(le32(&sb, 12)?) | high(344)?).min(blocks),
    };
    let label = sub(&sb, 120, 16)?.split(|&b| b == 0).next().unwrap_or(&[]);
    let state = le16(&sb, 58)?;
    let info = Info {
        fs: match (incompat & !0x16, read_only & !0x7, compat & 0x4) {
            (0, 0, 0) => "ext2",
            (0, 0, _) => "ext3",
            _ => "ext4",
        },
        label: Name::from_bytes(label).text,
        block: u32::try_from(block.get()).unwrap_or(0),
        blocks,
        // A journal to replay; never unmounted (without a journal); errors found by Linux.
        dirty: incompat & RECOVER != 0 || state & 1 == 0 || state & 2 != 0,
    };
    Ok((Box::new(ext), info))
}

/// Seconds since 1970, with ext4's extra bits: nanoseconds, and two more bits of seconds.
fn time(seconds: u32, extra: u32) -> u64 {
    let epoch = i64::from(extra & 3) << 32;
    let seconds = i64::from(seconds.cast_signed()).saturating_add(epoch);
    u64::try_from(seconds).map_or(0, |s| {
        s.saturating_mul(1_000_000_000)
            .saturating_add(u64::from(extra >> 2))
    })
}

/// CRC-16, reflected, without the inversions.
fn crc16(seed: u32, bytes: &[u8]) -> u32 {
    let bit = |c: u32, _| c >> 1 ^ if c & 1 == 1 { 0xa001 } else { 0 };
    bytes
        .iter()
        .fold(seed, |c, b| (0..8).fold(c ^ u32::from(*b), bit))
}

/// CRC-32C, reflected, without the last inversion.
fn crc32c(seed: u32, bytes: &[u8]) -> u32 {
    /// What a byte does to the sum with 0 to 7 bytes after it.
    static TABLES: [[u32; 256]; 8] = tables();
    let step = |table: &[u32; 256], b: u8| table.get(usize::from(b)).copied().unwrap_or(0);
    let (words, rest) = bytes.as_chunks::<8>();
    let sum = words.iter().fold(seed, |c, w| {
        let w = (u64::from_le_bytes(*w) ^ u64::from(c)).to_be_bytes();
        TABLES.iter().zip(w).fold(0, |n, (t, b)| n ^ step(t, b))
    });
    rest.iter().fold(sum, |c, b| {
        let [low, ..] = c.to_le_bytes();
        c >> 8 ^ step(&TABLES[0], low ^ b)
    })
}

/// Runs in the compiler, which would tell of an index or a sum that is wrong.
#[allow(clippy::indexing_slicing, clippy::arithmetic_side_effects)]
const fn tables() -> [[u32; 256]; 8] {
    let mut all = [[0; 256]; 8];
    let mut i = 0;
    while i < 8 * 256 {
        let (k, b) = (i / 256, i % 256);
        // A byte more, of zeros; or the byte itself.
        let mut c = if k == 0 { b as u32 } else { all[k - 1][b] };
        let mut bit = 0;
        while bit < 8 {
            c = c >> 1 ^ if c & 1 == 1 { 0x82f6_3b78 } else { 0 };
            bit += 1;
        }
        all[k][b] = c;
        i += 1;
    }
    all
}

/// Whether the checksum of the block at byte `base` of a folder is right. It is at the end, in the
/// place of an entry. In the nodes of a hash tree it is after the room for their numbers, and what
/// is at the end may be left from before there was a tree.
fn folder_fits(seed: u32, tree: bool, base: u64, block: &[u8]) -> Result<bool> {
    let whole = entry_len(le16(block, 4)?, block) == block.len();
    let at = match tree {
        true if base == 0 => 32usize, // after the names that a folder starts with
        true if whole => 8,
        _ => {
            let end = block.len().saturating_sub(12);
            let (entries, last) = (sub(block, 0, end)?, sub(block, end, 12)?);
            let there = sub(last, 0, 8)? == [0, 0, 0, 0, 12, 0, 0, 0xde];
            return Ok(there && crc32c(seed, entries) == le32(last, 8)?);
        }
    };
    let after = |n: u16| at.saturating_add(usize::from(n).saturating_mul(8));
    let (room, used) = (le16(block, at)?, le16(block, at.saturating_add(2))?);
    let last = sub(block, after(room), 8)?;
    let parts = [sub(block, 0, after(used))?, sub(last, 0, 4)?, &[0; 4]];
    let sum = parts.iter().fold(seed, |s, p| crc32c(s, p));
    Ok(sum == le32(last, 4)?)
}

/// The length of an entry of a folder, of which 65536 does not fit where it is kept.
fn entry_len(stored: u16, block: &[u8]) -> usize {
    match stored {
        0 | u16::MAX if block.len() > usize::from(u16::MAX) => block.len(),
        n => usize::from(n),
    }
}

impl Ext {
    /// The descriptor of a group.
    fn group(&self, src: &dyn Source, group: u32) -> Result<Vec<u8>> {
        let at = add(self.groups, mul(u64::from(group), self.group_size)?)?;
        let mut b = zeroed(index(self.group_size)?)?;
        src.read_at(at, &mut b)?;
        let (sum, number) = (le16(&b, 30)?, group.to_le_bytes());
        let (before, after) = (sub(&b, 0, 30)?, b.get(32..).unwrap_or(&[]));
        let right = match self.sums {
            Sums::None => return Ok(b),
            Sums::Groups(s) => [&number, before, after].iter().fold(s, |s, p| crc16(s, p)),
            Sums::All(s) => [&number, before, &[0, 0], after]
                .iter()
                .fold(s, |s, p| crc32c(s, p)),
        };
        match right & 0xffff == u32::from(sum) {
            true => Ok(b),
            false => Err(Error::Corrupt("the descriptor of a group")),
        }
    }

    /// What the checksums of the blocks of an inode start from, if there are any. Its own has to
    /// be right.
    fn seed(&self, number: u32, raw: &[u8]) -> Result<Option<u32>> {
        let Sums::All(seed) = self.sums else {
            return Ok(None);
        };
        let seed = crc32c(crc32c(seed, &number.to_le_bytes()), sub(raw, 100, 4)?);
        // It is in two halves, the second only in larger inodes, and taken as zeros.
        let after = |at: usize| raw.get(at..).unwrap_or(&[]);
        let start = [sub(raw, 0, 124)?, &[0; 2]];
        let (rest, high, bits) = match raw.len() > 128 && le16(raw, 128)? >= 4 {
            true => (
                [sub(raw, 126, 4)?, &[0; 2], after(132)],
                le16(raw, 130)?,
                u32::MAX,
            ),
            false => ([after(126), &[], &[]], 0, 0xffff),
        };
        let stored = u32::from(high) << 16 | u32::from(le16(raw, 124)?);
        let parts = start.iter().chain(&rest);
        match stored == parts.fold(seed, |s, p| crc32c(s, p)) & bits {
            true => Ok(Some(seed)),
            false => Err(INODE),
        }
    }

    fn object(&self, src: &dyn Source, number: u32) -> Result<Object> {
        let i = number.checked_sub(1).filter(|_| number <= self.inodes);
        let i = i.ok_or(Error::Corrupt("an inode that does not exist"))?;
        let (group, slot) = (i / self.inodes_per_group, i % self.inodes_per_group);
        let desc = self.group(src, group)?;
        let high = if desc.len() >= 64 {
            le32(&desc, 40)?
        } else {
            0
        };
        let table = u64::from(high) << 32 | u64::from(le32(&desc, 8)?);
        let at = add(
            mul(table, self.block.get())?,
            mul(u64::from(slot), self.inode_size)?,
        )?;
        let mut raw = zeroed(index(self.inode_size)?)?;
        src.read_at(at, &mut raw)?;
        let raw = &raw[..];
        let seed = self.seed(number, raw)?;

        let (mode, flags) = (le16(raw, 0)?, le32(raw, 32)?);
        let links = u32::from(le16(raw, 26)?);
        // Its blocks may be another file's by now. The root is all there is to start from.
        if links == 0 && number != ROOT {
            return Err(Error::Corrupt("a name of a deleted file"));
        }
        let kind = match mode >> 12 {
            0o10 => Kind::File,
            0o4 => Kind::Dir,
            0o12 => Kind::Link,
            _ => Kind::Other,
        };
        // Fields that only larger inodes have.
        let extra = if raw.len() > 128 {
            usize::from(le16(raw, 128)?)
        } else {
            0
        };
        let more = |at: usize| match at.checked_sub(124) {
            Some(end) if end <= extra => le32(raw, at),
            _ => Ok(0),
        };
        let mut root = [0u8; 60];
        root.copy_from_slice(sub(raw, 40, 60)?);
        let half = u64::from(le32(raw, 4)?);
        let size = u64::from(le32(raw, 108)?) << 32 | half;
        let extents = flags & EXTENTS != 0;
        if kind == Kind::File && size.div_ceil(self.block.get()) > self.most(extents) {
            return Err(SIZE);
        }
        // In sectors, or in blocks; one is for its attributes, if it has any.
        let mut blocks = u64::from(le32(raw, 28)?);
        if self.huge_files {
            blocks |= u64::from(le16(raw, 116)?) << 32;
        }
        if flags & COUNTS_BLOCKS == 0 {
            blocks = mul(blocks, 512)? / self.block;
        }
        let attributes = u64::from(le32(raw, 104)? != 0);
        Ok(Object {
            id: u64::from(number),
            kind,
            size: if kind == Kind::Dir { 0 } else { size },
            modified: time(le32(raw, 16)?, more(136)?),
            created: time(more(144)?, more(148)?),
            links,
            doubt: None,
            data: Data::Ext(Map {
                root,
                extents,
                bytes: if self.large_folders { size } else { half },
                blocks: self.exact.then(|| blocks.saturating_sub(attributes)),
                more_after: flags & MORE_AFTER != 0,
                seed,
                tree: flags & TREE_INSIDE != 0,
                refuse: match flags {
                    f if f & ENCRYPTED != 0 => Some("an encrypted file"),
                    f if f & INSIDE != 0 => Some("a file kept in its inode"),
                    _ => None,
                },
            }),
        })
    }

    // ---- where the blocks of a file are

    fn piece(&self, src: &dyn Source, map: &Map, at: u64) -> Result<Piece> {
        let (block, within) = (at / self.block, at % self.block);
        let (first, count) = match map.extents {
            true => self.extent(src, map, block)?,
            false => self.indirect(src, &map.root, block)?,
        };
        Ok(Piece {
            place: match first {
                Some(b) => Place::At(add(mul(b, self.block.get())?, within)?),
                None => Place::Hole,
            },
            len: less(mul(count, self.block.get())?, within)?,
        })
    }

    fn read_block(&self, src: &dyn Source, number: u64) -> Result<Vec<u8>> {
        let mut b = zeroed(index(self.block.get())?)?;
        src.read_at(mul(number, self.block.get())?, &mut b)?;
        Ok(b)
    }

    /// The most blocks a file can have.
    fn most(&self, extents: bool) -> u64 {
        let per = self.block.get() / 4;
        let trees = [per, per.saturating_pow(2), per.saturating_pow(3)];
        match extents {
            true => MAX_BLOCKS,
            false => trees.iter().fold(12, |n: u64, t| n.saturating_add(*t)),
        }
    }

    /// Entry `i` of a node, and whether it makes sense by itself.
    fn entry(&self, node: &[u8], leaf: bool, i: usize) -> Result<(Extent, bool)> {
        /// Longer than this: given out, but not written yet.
        const WRITTEN: u64 = 32768;
        let e = sub(node, i.saturating_mul(12).saturating_add(12), 12)?;
        let first = u64::from(le32(e, 0)?);
        if !leaf {
            let at = u64::from(le16(e, 8)?) << 32 | u64::from(le32(e, 4)?);
            let child = Extent {
                first,
                len: 1,
                at,
                written: true,
            };
            return Ok((child, at != 0));
        }
        let (len, written) = match u64::from(le16(e, 4)?) {
            n if n > WRITTEN => (n.saturating_sub(WRITTEN), false),
            n => (n, true),
        };
        let at = u64::from(le16(e, 6)?) << 32 | u64::from(le32(e, 8)?);
        let end = mul(add(at, len)?, self.block.get())?;
        let extent = Extent {
            first,
            len,
            at,
            written,
        };
        Ok((extent, len > 0 && at > 0 && end <= self.size))
    }

    /// The block of a node of an extent tree, whose checksum comes after the room for entries.
    fn read_node(&self, src: &dyn Source, map: &Map, number: u64) -> Result<Vec<u8>> {
        let b = self.read_block(src, number)?;
        let Some(seed) = map.seed else {
            return Ok(b);
        };
        let end = usize::from(le16(&b, 4)?)
            .saturating_mul(12)
            .saturating_add(12);
        match crc32c(seed, sub(&b, 0, end)?) == le32(&b, end)? {
            true => Ok(b),
            false => Err(TREE),
        }
    }

    /// The header of a node: its entries, and the levels below it.
    fn node(&self, node: &[u8], above: Option<u16>) -> Result<(usize, u16)> {
        let (count, depth) = (usize::from(le16(node, 2)?), le16(node, 6)?);
        let right = match above {
            Some(a) => depth.checked_add(1) == Some(a) && count > 0,
            // Only this one can be empty, and then so is the file.
            None => depth <= 5 && (count > 0 || depth == 0),
        };
        match le16(node, 0)? == 0xf30a && right {
            true => Ok((count, depth)),
            false => Err(TREE),
        }
    }

    /// The blocks from `block` on, in an extent tree. An entry is taken at its word if it makes
    /// sense and does not run into its neighbours; a hole, only if all the entries that say
    /// there is nothing do.
    fn extent(&self, src: &dyn Source, map: &Map, block: u64) -> Result<Run> {
        let mut node = Cow::Borrowed(&map.root[..]);
        let mut above = None;
        // The blocks that the node covers.
        let (mut start, mut end) = (0, MAX_BLOCKS);
        let mut sound = true;
        loop {
            let (count, depth) = self.node(&node, above)?;
            let entry = |i: usize| self.entry(&node, depth == 0, i);
            // The first entry of a node starts where the one that leads to it says.
            if above.is_some() && entry(0)?.0.first != start {
                return Err(TREE);
            }
            // How many entries start at or before `block`.
            let (mut i, mut free) = (0usize, start);
            for k in 0..count {
                let (e, fine) = entry(k)?;
                let past = e.first.saturating_add(e.len);
                sound &= fine && e.first >= free && past <= end;
                free = past;
                if e.first <= block {
                    i = k.saturating_add(1);
                }
            }
            let next = if i < count { entry(i)?.0.first } else { end };
            let found = i.checked_sub(1).map(entry).transpose()?;
            let hole = || {
                // If it ends where another node starts, that one has to say so too.
                if next < MAX_BLOCKS && (depth > 0 || i == count) {
                    self.extent(src, map, next)?;
                }
                match sound {
                    true => Ok((None, less(next, block)?)),
                    false => Err(TREE),
                }
            };
            let Some((e, fine)) = found else {
                return hole();
            };
            if !fine {
                return Err(TREE);
            }
            if depth > 0 {
                node = Cow::Owned(self.read_node(src, map, e.at)?);
                above = Some(depth);
                (start, end) = (e.first, next);
                continue;
            }
            let past = e.first.saturating_add(e.len);
            if block >= past {
                return hole();
            }
            let before = i.checked_sub(2).map(entry).transpose()?;
            let before = before.map_or(0, |(b, _)| b.first.saturating_add(b.len));
            if past > next || before > e.first {
                return Err(TREE);
            }
            let skip = less(block, e.first)?;
            return Ok((e.written.then_some(add(e.at, skip)?), less(e.len, skip)?));
        }
    }

    /// Counts the blocks of a file, those of its tree too, in `total`. `table` has the numbers of
    /// blocks from block `first` of the file on, each for `under` of them. After block `end` of
    /// the file there may be none.
    fn count(
        &self,
        src: &dyn Source,
        table: &[u8],
        mut first: u64,
        under: u64,
        end: u64,
        total: &mut u64,
    ) -> Result<()> {
        for number in table.as_chunks::<4>().0 {
            let number = u64::from(u32::from_le_bytes(*number));
            if number != 0 {
                if first >= end {
                    return Err(SIZE);
                }
                *total = add(*total, 1)?;
                if under > 1 {
                    let table = self.read_block(src, number)?;
                    let under = under.checked_div(self.block.get() / 4).unwrap_or(1);
                    self.count(src, &table, first, under, end, total)?;
                }
            }
            first = add(first, under)?;
        }
        Ok(())
    }

    /// [`Ext::count`] for a node of an extent tree. Blocks that were only given out do not matter
    /// after the end.
    fn count_extents(
        &self,
        src: &dyn Source,
        map: &Map,
        node: &[u8],
        above: Option<u16>,
        end: u64,
        total: &mut u64,
    ) -> Result<()> {
        let (count, depth) = self.node(node, above)?;
        for i in 0..count {
            let (e, fine) = self.entry(node, depth == 0, i)?;
            *total = add(*total, e.len)?;
            if !fine || *total > self.size / self.block {
                return Err(TREE);
            }
            if depth > 0 {
                let node = self.read_node(src, map, e.at)?;
                self.count_extents(src, map, &node, Some(depth), end, total)?;
            } else if e.written && add(e.first, e.len)? > end {
                return Err(SIZE);
            }
        }
        Ok(())
    }

    /// Calls `each` with the entries of a block of a folder that starts at byte `base` of it,
    /// from byte `from` on; `doubt`: which may be wrong. Returns false once `each` did.
    fn entries(
        &self,
        block: &[u8],
        (base, from): (u64, u64),
        doubt: Option<Error>,
        bad: &Bad,
        each: &mut dyn FnMut(Found, u64) -> bool,
    ) -> Result<bool> {
        const BAD: Error = Error::Corrupt("an entry of a folder");
        // A folder starts with its names for itself and for the one above.
        let mut own = if base == 0 {
            &[&b"."[..], b".."][..]
        } else {
            &[]
        };
        let mut i = 0usize;
        while i < block.len() {
            let head = sub(block, i, 8)?;
            // The first volumes do not say what kind it is of: there is a 0.
            let (number, name_len, what) =
                (le32(head, 0)?, usize::from(byte(head, 6)?), byte(head, 7)?);
            let len = entry_len(le16(head, 4)?, block);
            let next = i.saturating_add(len);
            if len < 12
                || !len.is_multiple_of(4)
                || next > block.len()
                || name_len > len.saturating_sub(8)
            {
                return Err(BAD);
            }
            if number != 0 && name_len == 0 {
                return Err(BAD);
            }
            let raw = sub(block, i.saturating_add(8), name_len)?;
            if let Some((name, rest)) = own.split_first() {
                own = rest;
                // Nothing was ever deleted between them, so the first is not longer than it is.
                if raw == *name && (rest.is_empty() || len == 12) {
                    i = next;
                    continue;
                }
                bad.mark(FOLDER);
            }
            // The nodes of a hash tree look like unused entries.
            if number != 0 && add(base, i as u64)? >= from {
                // The other names like those are of files whose own was damaged.
                if matches!(raw, b"." | b"..") {
                    bad.mark(FOLDER);
                }
                let object = Object {
                    id: u64::from(number),
                    kind: match what {
                        1 => Kind::File,
                        2 => Kind::Dir,
                        7 => Kind::Link,
                        _ => Kind::Other,
                    },
                    size: 0,
                    modified: 0,
                    created: 0,
                    links: 1,
                    doubt,
                    data: Data::Unread,
                };
                let found = Found {
                    name: Name::from_bytes(raw),
                    object,
                    sure: false,
                    second: false,
                };
                if !each(found, add(base, next as u64)?) {
                    return Ok(false);
                }
            }
            i = next;
        }
        Ok(true)
    }

    /// The blocks from `block` on, by the block numbers of ext2 and ext3: 12 of data, then one
    /// of a block of numbers, one of a block of those, and one of a block of those.
    fn indirect(&self, src: &dyn Source, root: &[u8], block: u64) -> Result<Run> {
        let per = self.block.get() / 4;
        let number = |table: &[u8], i: u64| le32(table, index(mul(i, 4)?)?).map(u64::from);
        let mut table = Cow::Borrowed(sub(root, 0, 48)?);
        let mut i = block;
        if let Some(mut rest) = block.checked_sub(12) {
            // `under`: the blocks below one number of `table`, where number `i` leads to ours.
            table = Cow::Borrowed(root);
            i = 12;
            let mut under = per;
            while rest >= under {
                rest = less(rest, under)?;
                under = mul(under, per)?;
                i = add(i, 1)?;
            }
            while under > 1 {
                let next = number(&table, i)?;
                if next == 0 {
                    return Ok((None, less(under, rest)?));
                }
                table = Cow::Owned(self.read_block(src, next)?);
                under = under.checked_div(per).unwrap_or(1);
                i = rest.checked_div(under).unwrap_or(0);
                rest = rest.checked_rem(under).unwrap_or(0);
            }
        }
        let first = number(&table, i)?;
        let mut n = 1u64;
        while mul(add(i, n)?, 4)? < table.len() as u64
            && number(&table, add(i, n)?)? == if first == 0 { 0 } else { add(first, n)? }
        {
            n = n.saturating_add(1);
        }
        Ok(((first != 0).then_some(first), n))
    }
}

fn map(o: &Object) -> Result<&Map> {
    match &o.data {
        Data::Ext(Map {
            refuse: Some(why), ..
        }) => Err(Error::Unsupported(why)),
        Data::Ext(m) => Ok(m),
        _ => Err(FOREIGN),
    }
}

impl Format for Ext {
    fn root(&self, src: &dyn Source) -> Result<Object> {
        self.object(src, ROOT)
    }

    fn free(&self, _: &dyn Source) -> Result<u64> {
        Ok(self.free)
    }

    /// A position is a byte of the folder.
    fn scan(
        &self,
        src: &dyn Source,
        dir: &Object,
        from: u64,
        bad: &Bad,
        each: &mut dyn FnMut(Found, u64) -> bool,
    ) -> Result<()> {
        let map = map(dir)?;
        if map.bytes == 0 {
            bad.mark(FOLDER);
        }
        if map.bytes > self.size {
            bad.mark(Error::Corrupt("a folder larger than its volume"));
        }
        let size = map.bytes.min(self.size);
        let mut block = zeroed(index(self.block.get())?)?;
        // Always from the start of a block: entries can only be told apart from there.
        let mut base = less(from, from % self.block)?;
        while base < size {
            let next = add(base, self.block.get())?;
            let read = self.piece(src, map, base).and_then(|p| match p.place {
                Place::At(at) => src.read_at(at, &mut block).map(|()| None),
                Place::Hole => Ok(Some(p.len)),
            });
            match read {
                Ok(None) => {
                    let right = |s| folder_fits(s, map.tree, base, &block).unwrap_or(false);
                    let doubt = (!map.seed.is_none_or(right)).then_some(DOUBT);
                    if doubt.is_some() {
                        bad.mark(FOLDER);
                    }
                    // A folder starts with its own name for itself.
                    let itself = sub(&block, 0, 12)?;
                    let itself = (le32(itself, 0)?, byte(itself, 6)?, byte(itself, 8)?);
                    if base == 0 && itself != (u32::try_from(dir.id).unwrap_or(0), 1, b'.') {
                        bad.mark(FOLDER);
                    }
                    match self.entries(&block, (base, from), doubt, bad, each) {
                        Ok(true) => {}
                        Ok(false) => return Ok(()),
                        Err(e) => bad.note(e)?,
                    }
                }
                Ok(Some(hole)) => {
                    // It has none: something was lost here.
                    bad.note(FOLDER)?;
                    base = add(base, hole)?.max(next);
                    continue;
                }
                Err(e) => bad.note(e)?,
            }
            base = next;
        }
        // Nor does it have more blocks than its size says.
        if let Ok(Piece {
            place: Place::At(_),
            ..
        }) = self.piece(src, map, size)
        {
            bad.mark(FOLDER);
        }
        Ok(())
    }

    /// The folder may say what kind it is too, and then the same.
    fn complete(&self, src: &dyn Source, _: &Object, found: &Found) -> Result<Object> {
        let object = self.object(src, u32::try_from(found.object.id).unwrap_or(0))?;
        let said = found.object.kind;
        let doubt = (said != Kind::Other && said != object.kind).then_some(OTHER);
        Ok(Object { doubt, ..object })
    }

    fn read(
        &self,
        src: &dyn Source,
        file: &Object,
        _: &mut Hint,
        at: u64,
        buf: &mut [u8],
    ) -> Result<usize> {
        let map = map(file)?;
        read_pieces(src, at, buf, |at| self.piece(src, map, at))
    }

    /// The inode says how many blocks there are, but not where: those a file lost look like
    /// holes.
    fn end(&self, src: &dyn Source, file: &Object, hint: &Hint) -> Result<()> {
        // This takes the whole tree: little for somebody who read the file.
        if hint.through < file.size {
            return Ok(());
        }
        let map = map(file)?;
        let end = match map.more_after {
            true => u64::MAX,
            false => file.size.div_ceil(self.block.get()),
        };
        let mut total = 0;
        if map.extents {
            self.count_extents(src, map, &map.root, None, end, &mut total)?;
        } else {
            let per = self.block.get() / 4;
            let (mut first, mut under) = (12, per);
            self.count(src, sub(&map.root, 0, 48)?, 0, 1, end, &mut total)?;
            for at in [48, 52, 56] {
                self.count(src, sub(&map.root, at, 4)?, first, under, end, &mut total)?;
                (first, under) = (add(first, under)?, mul(under, per)?);
            }
        }
        match map.blocks.is_none_or(|n| n == total) {
            true => Ok(()),
            false => Err(Error::Corrupt(
                "a file with more or fewer blocks than it says",
            )),
        }
    }

    fn target(&self, src: &dyn Source, link: &Object) -> Result<Vec<u8>> {
        let map = map(link)?;
        if (1..60).contains(&link.size) && !map.extents {
            return Ok(sub(&map.root, 0, index(link.size)?)?.to_vec());
        }
        if link.size > MAX_TARGET || link.size == 0 {
            return Err(LINK);
        }
        let mut target = zeroed(index(link.size)?)?;
        let n = read_pieces(src, 0, &mut target, |at| self.piece(src, map, at))?;
        match n == target.len() {
            true if target.contains(&0) => Err(LINK),
            true => Ok(target),
            false => Err(Error::Io),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The check values of the catalogue of CRC algorithms (there with the last inversion), and
    /// whatever way the bytes are given out.
    #[test]
    fn checksums() {
        let digits = b"123456789";
        assert_eq!(!crc32c(u32::MAX, digits), 0xe306_9283);
        assert_eq!(crc16(0xffff, digits), 0x4b37);
        let data: Vec<u8> = (0..1000u32).map(|i| ((i * i) >> 3) as u8).collect();
        let sum = crc32c(7, &data);
        for cut in [0, 1, 7, 8, 9, 500, 999, 1000] {
            let (a, b) = data.split_at(cut);
            assert_eq!(crc32c(crc32c(7, a), b), sum, "{cut}");
        }
    }

    fn volume(sums: Sums) -> Ext {
        Ext {
            block: NonZeroU64::new(65536).unwrap(),
            size: 1 << 30,
            inodes: 1000,
            inodes_per_group: NonZeroU32::new(1000).unwrap(),
            inode_size: 256,
            groups: 65536,
            group_size: 64,
            sums,
            large_folders: false,
            huge_files: false,
            exact: true,
            free: 0,
        }
    }

    /// The checksum of an inode has 16 bits, and 16 more in one large enough that says that it
    /// has a field for them.
    #[test]
    fn checksums_of_inodes() {
        let ext = volume(Sums::All(7));
        // Its size, and the bytes it has for the fields of larger ones.
        for (size, extra, large) in [
            (128, 0, false),
            (256, 0, false),
            (256, 3, false),
            (256, 4, true),
            (256, 32, true),
            (1024, 32, true),
        ] {
            let mut raw: Vec<u8> = (0..size).map(|i| (i % 249) as u8).collect();
            let seed = crc32c(crc32c(7, &9u32.to_le_bytes()), &raw[100..104]);
            raw[124..126].fill(0);
            if size > 128 {
                raw[128..130].copy_from_slice(&[extra, 0]);
                raw[130..132].fill(if large { 0 } else { 0x55 });
            }
            let [a, b, c, d] = crc32c(seed, &raw).to_le_bytes();
            raw[124..126].copy_from_slice(&[a, b]);
            if large {
                raw[130..132].copy_from_slice(&[c, d]);
            }
            assert_eq!(ext.seed(9, &raw), Ok(Some(seed)), "{size}, {extra}");
            for at in [0, 101, 123, 124, 125, 126, 127, size - 1] {
                let mut raw = raw.clone();
                raw[at] ^= 0x40;
                assert_eq!(ext.seed(9, &raw), Err(INODE), "{size}, {extra}: {at}");
            }
            assert_eq!(ext.seed(8, &raw), Err(INODE));
        }
    }

    /// In blocks of 64 KiB (machines with such pages make them) the length of an entry that
    /// fills one does not fit its field.
    #[test]
    fn entries_of_64_kib() {
        let ext = volume(Sums::None);
        let list = |block: &[u8]| {
            let mut names = Vec::new();
            let r = ext.entries(block, (65536, 0), None, &Bad::new(None), &mut |f, next| {
                names.push((f.name.text, next));
                true
            });
            (r, names)
        };
        let mut b = vec![0u8; 65536];
        for whole in [0u16, 0xffff] {
            b[4..6].copy_from_slice(&whole.to_le_bytes());
            assert_eq!(list(&b), (Ok(true), vec![]));
            b[0] = 12;
            b[6..9].copy_from_slice(b"\x01\x01x");
            assert_eq!(list(&b), (Ok(true), vec![("x".into(), 2 * 65536)]));
            b[..9].fill(0);
        }
        // Not so in smaller ones.
        b[4..6].copy_from_slice(&[0xff, 0xff]);
        assert!(list(&b[..4096]).0.is_err());
    }
}
