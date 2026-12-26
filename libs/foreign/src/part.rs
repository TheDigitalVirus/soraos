//! Partition tables: GPT (from its backup too) and MBR with logical partitions.

use alloc::vec::Vec;

use crate::bytes::{add, byte, index, le32, le64, mul, push, sub, zeroed};
use crate::{Result, Source};

/// A partition. Positions are in bytes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Part {
    /// Its number, from 1; logical partitions are numbered from 5.
    pub number: u32,
    pub start: u64,
    pub len: u64,
    pub ty: Type,
    /// Whether it lies where a GPT says that partitions may; those of the first stage of a boot
    /// loader sometimes do not.
    pub usual: bool,
}

/// The partitions of a disk.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Table {
    pub parts: Vec<Part>,
    /// What is damaged of the table, if there may have been more of them.
    pub broken: Option<&'static str>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Type {
    /// A GUID, as it is on the disk.
    Gpt([u8; 16]),
    Mbr(u8),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Copy {
    Primary,
    Backup,
}

/// Largest GPT entry array read (128 entries of 128 bytes is the norm).
const MAX_ARRAY: u64 = 64 * 1024;
/// The MBR entry that covers a GPT disk.
const PROTECTIVE: u8 = 0xee;
/// Most links of the chains of logical partitions followed.
const MAX_LINKS: usize = 128;
const OUTSIDE: &str = "a partition outside the disk";

/// The partitions of a disk with logical blocks of `block` bytes: from its GPT, from the GPT's
/// backup if the first is damaged, or from its MBR. None without a table.
pub fn table(src: &dyn Source, block: u32) -> Result<Option<Table>> {
    if src.size() < 512 {
        return Ok(None);
    }
    // The first block says which of them is in use: a GPT, or its backup, may be left on a
    // disk that has since got another table, or none.
    let mut sector = [0u8; 512];
    let read = src.read_at(0, &mut sector);
    let (old, covered) = match first_entries(&sector)? {
        Some(e) => (
            mbr(src, block, e)?,
            e.iter().any(|&(ty, ..)| ty == PROTECTIVE),
        ),
        None => (None, read.is_err()),
    };
    if old.is_some() && !covered {
        return Ok(old);
    }
    let copies = if covered {
        &[Copy::Primary, Copy::Backup][..]
    } else {
        &[Copy::Primary]
    };
    for &copy in copies {
        // Unreadable is damaged too: the other copy, or the MBR, may be fine.
        if let Ok(Some(table)) = gpt(src, block, copy) {
            return Ok(Some(table));
        }
    }
    read?;
    Ok(match covered {
        true => Some(Table {
            broken: Some("the partition table (GPT) and its copy"),
            ..old.unwrap_or_default()
        }),
        false => None,
    })
}

/// CRC-32 (IEEE, reflected) as GPT uses it.
pub fn crc32(data: impl Iterator<Item = u8>) -> u32 {
    !data.fold(u32::MAX, |c, b| {
        (0..8).fold(c ^ u32::from(b), |c, _| {
            (c >> 1) ^ if c & 1 != 0 { 0xedb8_8320 } else { 0 }
        })
    })
}

/// The partitions in one copy of the GPT; none if that copy is missing or damaged (its two
/// checksums are checked).
pub fn gpt(src: &dyn Source, block: u32, copy: Copy) -> Result<Option<Table>> {
    let bs = u64::from(block);
    let Some(blocks) = src.size().checked_div(bs).filter(|&b| b >= 3) else {
        return Ok(None);
    };
    let at = match copy {
        Copy::Primary => 1,
        Copy::Backup => blocks.saturating_sub(1),
    };
    let mut hdr = zeroed(index(bs.min(4096))?)?;
    src.read_at(mul(at, bs)?, &mut hdr)?;
    if sub(&hdr, 0, 8)? != b"EFI PART" {
        return Ok(None);
    }
    let size = index(u64::from(le32(&hdr, 12)?))?;
    if size < 92 || size > hdr.len() {
        return Ok(None);
    }
    // The header's own checksum is taken as zero.
    let fields = sub(&hdr, 0, size)?.iter().enumerate();
    let sum = crc32(fields.map(|(i, &b)| if (16..20).contains(&i) { 0 } else { b }));
    if sum != le32(&hdr, 16)? || le64(&hdr, 24)? != at {
        return Ok(None);
    }
    let (first, last) = (le64(&hdr, 40)?, le64(&hdr, 48)?);
    let (count, each) = (le32(&hdr, 80)?, le32(&hdr, 84)?);
    let len = mul(u64::from(count), u64::from(each))?;
    if each < 128 || !each.is_power_of_two() || len == 0 || len > MAX_ARRAY || last >= blocks {
        return Ok(None);
    }
    let mut array = zeroed(index(len)?)?;
    src.read_at(mul(le64(&hdr, 72)?, bs)?, &mut array)?;
    if crc32(array.iter().copied()) != le32(&hdr, 88)? {
        return Ok(None);
    }
    let mut out = Table::default();
    for (number, e) in (1..).zip(array.chunks_exact(index(u64::from(each))?)) {
        let Ok(ty) = <[u8; 16]>::try_from(sub(e, 0, 16)?) else {
            continue;
        };
        let (a, b) = (le64(e, 32)?, le64(e, 40)?);
        if ty == [0; 16] {
            continue;
        }
        if a > b || b >= blocks {
            out.broken = Some(OUTSIDE);
            continue;
        }
        push(
            &mut out.parts,
            Part {
                number,
                start: mul(a, bs)?,
                len: mul(b.saturating_sub(a).saturating_add(1), bs)?,
                ty: Type::Gpt(ty),
                usual: a >= first && b <= last,
            },
        )?;
    }
    Ok(Some(out))
}

/// An entry of an MBR, or of a link of the chain of logical partitions: its type, first block
/// and number of blocks.
type Entry = (u8, u64, u64);

fn entries(sector: &[u8]) -> Result<[Entry; 4]> {
    let mut out = [(0, 0, 0); 4];
    for (slot, e) in out.iter_mut().zip(sub(sector, 446, 64)?.chunks_exact(16)) {
        *slot = (byte(e, 4)?, u64::from(le32(e, 8)?), u64::from(le32(e, 12)?));
    }
    Ok(out)
}

/// The entries of the MBR in the first sector of a disk, if it is one: boot code or a boot sector
/// may end in the same signature, but the status bytes tell.
fn first_entries(sector: &[u8]) -> Result<Option<[Entry; 4]>> {
    let mut status = sub(sector, 446, 64)?.iter().step_by(16);
    if sub(sector, 510, 2)? != [0x55, 0xaa] || !status.all(|&s| s == 0 || s == 0x80) {
        return Ok(None);
    }
    entries(sector).map(Some)
}

fn extended(ty: u8) -> bool {
    matches!(ty, 0x05 | 0x0f | 0x85)
}

/// The partitions in the entries of an MBR, with the numbers that Linux gives them. What has
/// blocks is one, whatever its type.
fn mbr(src: &dyn Source, block: u32, first: [Entry; 4]) -> Result<Option<Table>> {
    let bs = u64::from(block);
    // How much of a partition the disk has: it may be a copy of a larger one.
    let blocks = src.size().checked_div(bs).unwrap_or(0);
    let mut out = Table::default();
    let mut part = |number: u32, ty: u8, start: u64, len: u64| {
        let left = blocks.saturating_sub(start);
        if left == 0 {
            out.broken = Some(OUTSIDE);
            return Ok(());
        }
        push(
            &mut out.parts,
            Part {
                number,
                start: mul(start, bs)?,
                len: mul(len.min(left), bs)?,
                ty: Type::Mbr(ty),
                usual: true,
            },
        )
    };
    // The links of the chains of logical partitions still to follow, the next one last: where it
    // is and how many blocks it is for, and the same of the extended partition with the chain.
    let mut links = Vec::new();
    for (number, (ty, start, len)) in (1..).zip(first) {
        match ty {
            _ if len == 0 || ty == PROTECTIVE => {}
            _ if extended(ty) => push(&mut links, (start, len, (start, len)))?,
            _ => part(number, ty, start, len)?,
        }
    }
    links.reverse();
    let mut seen = Vec::new();
    let mut sector = [0u8; 512];
    let mut broken = false;
    let mut number = 5u32;
    while let Some((link, size, whole)) = links.pop() {
        if seen.len() == MAX_LINKS
            || seen.contains(&link)
            || src.read_at(mul(link, bs)?, &mut sector).is_err()
            || sub(&sector, 510, 2)? != [0x55, 0xaa]
        {
            broken = true;
            continue;
        }
        push(&mut seen, link)?;
        // Mostly the first describes a partition (relative to the link) and the second the next
        // link (relative to the extended partition); but any can do either.
        let entries = entries(&sector)?;
        let end = add(whole.0, whole.1)?;
        for (i, (ty, start, len)) in entries.into_iter().enumerate() {
            let at = add(link, start)?;
            // The last two are not used by most, and may hold anything.
            let fits = add(start, len)? <= size && at >= whole.0 && add(at, len)? <= end;
            if len > 0 && !extended(ty) && (i < 2 || fits) {
                part(number, ty, at, len)?;
                number = number.saturating_add(1);
            }
        }
        for (ty, start, len) in entries.into_iter().rev() {
            if len > 0 && extended(ty) {
                push(&mut links, (add(whole.0, start)?, len, whole))?;
            }
        }
    }
    if broken {
        out.broken = Some("the list of logical partitions");
    }
    // The only one, and it starts with this table: a volume that fills the disk.
    let volume = matches!(out.parts[..], [Part { start: 0, .. }]);
    Ok((!out.parts.is_empty() || out.broken.is_some())
        .then_some(out)
        .filter(|_| !volume))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Error;

    const GPT: Option<&str> = Some("the partition table (GPT) and its copy");
    const LOGICAL: Option<&str> = Some("the list of logical partitions");
    const LOST: Option<&str> = Some(OUTSIDE);

    /// A disk with a bad sector.
    struct Ram(Vec<u8>, Option<u64>);

    impl Source for Ram {
        fn size(&self) -> u64 {
            self.0.len() as u64
        }
        fn read_at(&self, at: u64, buf: &mut [u8]) -> Result<()> {
            let end = at + buf.len() as u64;
            if self.1.is_some_and(|s| s * 512 < end && at < (s + 1) * 512) {
                return Err(Error::Io);
            }
            let b = self.0.get(at as usize..end as usize);
            buf.copy_from_slice(b.ok_or(Error::Io)?);
            Ok(())
        }
    }

    fn put(d: &mut [u8], at: usize, b: &[u8]) {
        d[at..at + b.len()].copy_from_slice(b);
    }

    /// 2048 blocks of `bs` bytes with partitions 1 (blocks 100..=199) and 3 (300..=399), and an
    /// entry 4 that does not fit.
    fn gpt_disk(bs: usize) -> Vec<u8> {
        let mut d = vec![0u8; 2048 * bs];
        entry(&mut d, 0, 0, 0xee, 1, 2047);
        let mut array = vec![0u8; 128 * 128];
        for (i, ty, a, b) in [(0, 1, 100u64, 199u64), (2, 2, 300, 399), (3, 3, 400, 5000)] {
            put(&mut array, i * 128, &[ty; 16]);
            put(&mut array, i * 128 + 32, &a.to_le_bytes());
            put(&mut array, i * 128 + 40, &b.to_le_bytes());
        }
        for (at, entries) in [(1usize, 2usize), (2047, 2010)] {
            let mut h = [0u8; 92];
            put(&mut h, 0, b"EFI PART");
            put(&mut h, 12, &92u32.to_le_bytes());
            put(&mut h, 24, &(at as u64).to_le_bytes());
            put(&mut h, 40, &34u64.to_le_bytes());
            put(&mut h, 48, &2000u64.to_le_bytes());
            put(&mut h, 72, &(entries as u64).to_le_bytes());
            put(&mut h, 80, &128u32.to_le_bytes());
            put(&mut h, 84, &128u32.to_le_bytes());
            put(&mut h, 88, &crc32(array.iter().copied()).to_le_bytes());
            let c = crc32(h.iter().copied());
            put(&mut h, 16, &c.to_le_bytes());
            put(&mut d, at * bs, &h);
            put(&mut d, entries * bs, &array);
        }
        d
    }

    /// Number, first block and blocks of each partition, and what is damaged.
    type Found = Option<(Vec<(u32, u64, u64)>, Option<&'static str>)>;

    fn found(disk: &Ram, bs: u32) -> Found {
        let t = table(disk, bs).unwrap()?;
        let bs = u64::from(bs);
        let parts = t.parts.iter();
        let parts = parts.map(|p| (p.number, p.start / bs, p.len / bs));
        Some((parts.collect(), t.broken))
    }

    fn numbers(d: Vec<u8>, bs: u32) -> Found {
        found(&Ram(d, None), bs)
    }

    #[test]
    fn gpt_and_its_backup() {
        assert_eq!(crc32(b"123456789".iter().copied()), 0xcbf4_3926);
        let want = Some((vec![(1, 100, 100), (3, 300, 100)], LOST));
        for bs in [512, 4096] {
            assert_eq!(numbers(gpt_disk(bs), bs as u32), want);
            // Any damage to the first copy, header or entries: the backup.
            for at in [bs, bs + 40, bs + 72, 2 * bs + 33] {
                let mut d = gpt_disk(bs);
                d[at] ^= 1;
                let first = gpt(&Ram(d.clone(), None), bs as u32, Copy::Primary);
                assert_eq!(first, Ok(None));
                assert_eq!(numbers(d.clone(), bs as u32), want);
                // Both copies: nothing, rather than partitions nobody vouches for.
                d[2047 * bs + 48] ^= 1;
                assert_eq!(numbers(d, bs as u32), Some((vec![], GPT)));
            }
        }
    }

    /// `d` with the checksums of its first GPT made right.
    fn sealed(mut d: Vec<u8>) -> Vec<u8> {
        let n = |at: usize| u32::from_le_bytes(d[at..at + 4].try_into().unwrap()) as usize;
        let (header, array) = (n(512 + 12), n(512 + 80) * n(512 + 84));
        let sum = crc32(d[1024..].iter().take(array).copied());
        put(&mut d, 512 + 88, &sum.to_le_bytes());
        put(&mut d, 512 + 16, &[0; 4]);
        let sum = crc32(d[512..].iter().take(header).copied());
        put(&mut d, 512 + 16, &sum.to_le_bytes());
        d
    }

    /// One outside the blocks for partitions is one all the same, but not for everybody; and one
    /// may be of a single block, up to the last of the disk.
    #[test]
    fn gpt_partitions_in_odd_places() {
        for (first, last, want) in [
            (100u64, 399u64, [true, true]),
            (101, 399, [false, true]),
            (100, 398, [true, false]),
        ] {
            let mut d = gpt_disk(512);
            put(&mut d, 512 + 40, &first.to_le_bytes());
            put(&mut d, 512 + 48, &last.to_le_bytes());
            let t = table(&Ram(sealed(d), None), 512).unwrap().unwrap();
            let usual: Vec<_> = t.parts.iter().map(|p| p.usual).collect();
            assert_eq!(usual, want);
        }
        for (a, b, want) in [
            (300u64, 300u64, Some((300, 1))),
            (300, 2047, Some((300, 1748))),
            (300, 2048, None),
            (300, 299, None),
        ] {
            let mut d = gpt_disk(512);
            put(&mut d, 1024 + 2 * 128 + 32, &a.to_le_bytes());
            put(&mut d, 1024 + 2 * 128 + 40, &b.to_le_bytes());
            let t = gpt(&Ram(sealed(d), None), 512, Copy::Primary);
            let t = t.unwrap().unwrap();
            let third = t.parts.iter().find(|p| p.number == 3);
            assert_eq!(third.map(|p| (p.start / 512, p.len / 512)), want);
        }
    }

    /// The checksums may be right, and the numbers wrong all the same.
    #[test]
    fn gpt_headers_that_make_no_sense() {
        let found = |at: usize, v: &[u8]| {
            let mut d = gpt_disk(512);
            put(&mut d, 512 + at, v);
            gpt(&Ram(sealed(d), None), 512, Copy::Primary)
                .ok()
                .flatten()
        };
        assert!(found(12, &92u32.to_le_bytes()).is_some());
        for (what, at, v) in [
            ("the size of the header", 12, 88u32),
            ("the size of the header", 12, 513),
            ("where it is", 24, 2),
            ("the last block for partitions", 48, 2048),
            ("no entries", 80, 0),
            ("too many entries", 80, 513),
            ("the size of an entry", 84, 64),
            ("the size of an entry", 84, 200),
        ] {
            assert_eq!(found(at, &v.to_le_bytes()), None, "{what}: {v}");
        }
    }

    /// A table left from an earlier use of the disk does not hide what is there now.
    #[test]
    fn old_tables() {
        let gpt = Some((vec![(1, 100, 100), (3, 300, 100)], LOST));
        // Partitioned again with an MBR.
        let mut d = gpt_disk(512);
        d[..512].fill(0);
        entry(&mut d, 0, 0, 0x07, 63, 1000);
        assert_eq!(numbers(d, 512), Some((vec![(1, 63, 1000)], None)));
        // Formatted as a whole, which overwrites the start: only the backup is left.
        let mut d = gpt_disk(512);
        d[..1024].fill(0);
        assert_eq!(numbers(d.clone(), 512), None);
        // But not if the start only says nothing: the first copy is there.
        let mut d = gpt_disk(512);
        d[..512].fill(0);
        assert_eq!(numbers(d, 512), gpt);
        // An MBR that has some of the GPT's partitions too (Boot Camp): the GPT, or that.
        let mut d = gpt_disk(512);
        entry(&mut d, 0, 1, 0x07, 300, 100);
        assert_eq!(numbers(d.clone(), 512), gpt);
        d[512..1024].fill(0);
        d[2047 * 512..].fill(0);
        assert_eq!(numbers(d, 512), Some((vec![(2, 300, 100)], GPT)));
    }

    /// A disk whose first sectors are bad.
    struct Bad(Vec<u8>, u64);

    impl Source for Bad {
        fn size(&self) -> u64 {
            self.0.len() as u64
        }
        fn read_at(&self, at: u64, buf: &mut [u8]) -> Result<()> {
            if at < self.1 * 512 {
                return Err(Error::Io);
            }
            buf.copy_from_slice(&self.0[at as usize..at as usize + buf.len()]);
            Ok(())
        }
    }

    #[test]
    fn bad_sectors_at_the_start() {
        for bad in [1, 2, 3, 34] {
            let t = table(&Bad(gpt_disk(512), bad), 512).unwrap().unwrap();
            assert_eq!(t.parts.len(), 2, "{bad}");
        }
        assert_eq!(table(&Bad(vec![0; 1 << 20], 1), 512), Err(Error::Io));
    }

    fn entry(d: &mut [u8], sector: usize, slot: usize, ty: u8, start: u32, len: u32) {
        let at = sector * 512 + 446 + slot * 16;
        d[at + 4] = ty;
        put(d, at + 8, &start.to_le_bytes());
        put(d, at + 12, &len.to_le_bytes());
        put(d, sector * 512 + 510, &[0x55, 0xaa]);
    }

    /// A disk of 1000 blocks with logical partitions, described in blocks 100, 200 and 300.
    fn mbr_disk() -> Vec<u8> {
        let mut d = vec![0u8; 1000 * 512];
        entry(&mut d, 0, 0, 0x0c, 10, 50);
        entry(&mut d, 0, 1, 0x05, 100, 800);
        entry(&mut d, 0, 2, 0x83, 60, 40);
        entry(&mut d, 0, 3, 0x83, 900, 200); // more than the disk has
        entry(&mut d, 100, 0, 0x83, 1, 99);
        entry(&mut d, 100, 1, 0x05, 100, 100);
        entry(&mut d, 200, 0, 0x07, 1, 99);
        entry(&mut d, 200, 1, 0x05, 200, 600);
        entry(&mut d, 300, 0, 0x07, 1, 599);
        d
    }

    #[test]
    fn mbr_with_logical_partitions() {
        let all = [
            (1, 10, 50),
            (3, 60, 40),
            (4, 900, 100),
            (5, 101, 99),
            (6, 201, 99),
            (7, 301, 599),
        ];
        let some = |n: usize, broken| Some((all[..n].to_vec(), broken));
        assert_eq!(numbers(mbr_disk(), 512), some(6, None));
        // Some may be missing: a link that comes back to an earlier one, leads out of the disk,
        // cannot be read or is none.
        for start in [0, 100, 900] {
            let mut d = mbr_disk();
            entry(&mut d, 300, 1, 0x05, start, 100);
            assert_eq!(numbers(d, 512), some(6, LOGICAL), "{start}");
        }
        for (sector, left) in [(100, 3), (200, 4), (300, 5)] {
            let bad = Ram(mbr_disk(), Some(sector));
            assert_eq!(found(&bad, 512), some(left, LOGICAL));
            let mut d = mbr_disk();
            d[sector as usize * 512 + 510] = 0;
            assert_eq!(numbers(d, 512), some(left, LOGICAL));
        }
        // An entry without blocks is none.
        let mut d = mbr_disk();
        entry(&mut d, 200, 1, 0x05, 0, 0);
        assert_eq!(numbers(d, 512), some(5, None));
        let mut d = mbr_disk();
        entry(&mut d, 200, 2, 0x07, 1, 0);
        assert_eq!(numbers(d, 512), some(6, None));
        // Not a table: a boot sector with the same signature.
        let mut d = mbr_disk();
        d[446] = 0x33;
        assert_eq!(numbers(d, 512), None);
    }

    /// Tables that others than Windows and Linux made: what they say is all there, with the
    /// numbers of Linux.
    #[test]
    fn mbr_with_more_than_usual() {
        let numbers = |d: Vec<u8>| numbers(d, 512).unwrap();
        // Two extended partitions; and a first chain that breaks does not hide the second.
        let mut d = mbr_disk();
        entry(&mut d, 0, 1, 0x05, 100, 300);
        entry(&mut d, 0, 2, 0x0f, 500, 400);
        entry(&mut d, 200, 1, 0, 0, 0);
        entry(&mut d, 500, 0, 0x83, 1, 9);
        entry(&mut d, 500, 1, 0x05, 100, 100);
        entry(&mut d, 600, 0, 0x83, 2, 8);
        let (first, second) = ([(1, 10, 50), (4, 900, 100)], [(501, 9), (602, 8)]);
        let logical = |from: u32, parts: &[(u64, u64)]| {
            let parts = (from..).zip(parts).map(|(n, p)| (n, p.0, p.1));
            first.into_iter().chain(parts).collect::<Vec<_>>()
        };
        let all = [&[(101, 99), (201, 99)][..], &second].concat();
        assert_eq!(numbers(d.clone()), (logical(5, &all), None));
        d[200 * 512 + 511] = 0;
        let all = [&[(101, 99)][..], &second].concat();
        assert_eq!(numbers(d.clone()), (logical(5, &all), LOGICAL));
        d[100 * 512 + 511] = 0;
        assert_eq!(numbers(d), (logical(5, &second), LOGICAL));
        // A link with several partitions, and with two that lead on. The last two entries only
        // count if they are in it, and in the extended partition.
        let mut d = vec![0u8; 1000 * 512];
        entry(&mut d, 0, 0, 0x05, 100, 400);
        entry(&mut d, 100, 0, 0x05, 200, 50);
        entry(&mut d, 100, 1, 0x83, 1, 9);
        entry(&mut d, 100, 2, 0x05, 50, 20);
        entry(&mut d, 100, 3, 0x83, 10, 390);
        entry(&mut d, 300, 0, 0x83, 1, 2);
        entry(&mut d, 300, 1, 0x83, 3, 600);
        entry(&mut d, 300, 2, 0x83, 10, 41);
        entry(&mut d, 300, 3, 0x83, 10, 40);
        entry(&mut d, 150, 0, 0x83, 1, 19);
        entry(&mut d, 150, 2, 0x83, u32::MAX, 5);
        let want = [
            (5, 101, 9),
            (6, 110, 390),
            (7, 301, 2),
            (8, 303, 600),
            (9, 310, 40),
            (10, 151, 19),
        ];
        assert_eq!(numbers(d.clone()), (want.to_vec(), None));
        entry(&mut d, 0, 0, 0x05, 100, 240); // which ends before the last of these
        entry(&mut d, 100, 3, 0x83, 10, 230);
        let mut want = want.to_vec();
        want[1].2 = 230;
        want.remove(4);
        want[4].0 = 9;
        assert_eq!(numbers(d), (want, None));
        // Up to all of the extended partition, from its first block to its last.
        let mut d = vec![0u8; 1000 * 512];
        entry(&mut d, 0, 0, 0x05, 100, 400);
        for (start, len, listed) in [(0, 400, true), (1, 399, true), (1, 400, false)] {
            entry(&mut d, 100, 2, 0x83, start, len);
            let want = listed.then_some((5, 100 + u64::from(start), len.into()));
            let found = super::tests::numbers(d.clone(), 512);
            assert_eq!(found.map(|f| f.0), want.map(|w| vec![w]));
        }
        // One whose type was lost, and one that starts with the table, beside another.
        let mut d = vec![0u8; 1000 * 512];
        entry(&mut d, 0, 1, 0, 10, 50);
        assert_eq!(numbers(d.clone()), (vec![(2, 10, 50)], None));
        entry(&mut d, 0, 0, 0x17, 0, 60);
        assert_eq!(numbers(d), (vec![(1, 0, 60), (2, 10, 50)], None));
    }

    /// Chains without an end, and longer than any.
    #[test]
    fn mbr_with_endless_chains() {
        let mut d = vec![0u8; 1000 * 512];
        entry(&mut d, 0, 0, 0x05, 100, 800);
        for link in 100..100 + MAX_LINKS {
            entry(&mut d, link, 0, 0x83, 500, 1);
            entry(&mut d, link, 1, 0x05, link as u32 - 99, 1);
        }
        let (parts, broken) = numbers(d.clone(), 512).unwrap();
        assert_eq!((parts.len(), broken), (MAX_LINKS, LOGICAL));
        entry(&mut d, 99 + MAX_LINKS, 1, 0, 0, 0);
        assert_eq!(numbers(d, 512).unwrap().1, None);
    }

    #[test]
    fn disks_without_a_table() {
        for len in [0, 100, 512, 1536, 1 << 20] {
            assert_eq!(numbers(vec![0; len], 512), None);
            assert_eq!(numbers(vec![0xff; len], 512), None);
        }
        // Only the protective entry is left of a GPT.
        let mut d = vec![0u8; 1 << 20];
        entry(&mut d, 0, 0, 0xee, 1, 2047);
        assert_eq!(numbers(d.clone(), 512), Some((vec![], GPT)));
        // Boot code that happens to have that number there.
        d[446 + 16] = 0x12;
        assert_eq!(numbers(d, 512), None);
        // A partition past the end of the disk, and one that is all of it.
        for (start, want) in [(1000, Some((vec![], LOST))), (0, None)] {
            let mut d = vec![0u8; 1000 * 512];
            entry(&mut d, 0, 0, 0x83, start, 1000);
            assert_eq!(numbers(d, 512), want);
        }
    }
}
