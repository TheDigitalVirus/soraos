//! Just enough ELF64 for the x86_64 kernel image: a static executable whose `PT_LOAD` segments
//! have physical addresses (identity mapped). Everything is bounds-checked: the file comes from
//! disk and the loader must not panic on a damaged one.

use crate::PAGE;

pub const MAX_SEGMENTS: usize = 8;
/// The kernel must sit above the first MiB (real-mode leftovers, firmware tables).
pub const MIN_ADDR: u64 = 1 << 20;
/// Largest span the loader will place.
pub const MAX_SPAN: u64 = 256 << 20;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Segment {
    pub offset: u64,
    pub filesz: u64,
    pub paddr: u64,
    pub memsz: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Elf {
    pub entry: u64,
    pub segments: [Segment; MAX_SEGMENTS],
    pub count: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ElfError {
    TooShort,
    NotElf64,
    NotX86_64,
    NotExecutable,
    BadProgramHeaders,
    TooManySegments,
    NoSegments,
    SegmentOutOfFile,
    SegmentAddress,
    SegmentsOverlap,
    SpanTooBig,
    EntryOutsideImage,
}

fn u16_at(b: &[u8], o: usize) -> u16 {
    u16::from_le_bytes([b[o], b[o + 1]])
}
fn u32_at(b: &[u8], o: usize) -> u32 {
    u32::from_le_bytes([b[o], b[o + 1], b[o + 2], b[o + 3]])
}
fn u64_at(b: &[u8], o: usize) -> u64 {
    let mut x = [0u8; 8];
    x.copy_from_slice(&b[o..o + 8]);
    u64::from_le_bytes(x)
}

impl Elf {
    /// `[lo, hi)`: the page-aligned physical range the segments cover.
    pub fn span(&self) -> (u64, u64) {
        let s = &self.segments[..self.count];
        let lo = s.iter().map(|x| x.paddr).min().unwrap_or(0) & !(PAGE - 1);
        let hi = s.iter().map(|x| x.paddr + x.memsz).max().unwrap_or(0);
        (lo, hi.div_ceil(PAGE) * PAGE)
    }
}

pub fn parse(b: &[u8]) -> Result<Elf, ElfError> {
    if b.len() < 64 {
        return Err(ElfError::TooShort);
    }
    // 0x7f 'E' 'L' 'F', ELFCLASS64, little endian, version 1.
    if b[..4] != [0x7f, b'E', b'L', b'F'] || b[4] != 2 || b[5] != 1 || b[6] != 1 {
        return Err(ElfError::NotElf64);
    }
    if u16_at(b, 18) != 62 {
        return Err(ElfError::NotX86_64);
    }
    if u16_at(b, 16) != 2 {
        return Err(ElfError::NotExecutable);
    }
    let entry = u64_at(b, 24);
    let phoff = u64_at(b, 32);
    let phentsize = u16_at(b, 54) as usize;
    let phnum = u16_at(b, 56) as usize;
    if phentsize != 56 || phnum == 0 {
        return Err(ElfError::BadProgramHeaders);
    }
    let table_end = (phnum as u64)
        .checked_mul(56)
        .and_then(|n| n.checked_add(phoff))
        .ok_or(ElfError::BadProgramHeaders)?;
    if table_end > b.len() as u64 {
        return Err(ElfError::BadProgramHeaders);
    }
    let mut out = Elf {
        entry,
        segments: [Segment::default(); MAX_SEGMENTS],
        count: 0,
    };
    for i in 0..phnum {
        let o = phoff as usize + i * 56;
        if u32_at(b, o) != 1 {
            continue; // not PT_LOAD
        }
        let seg = Segment {
            offset: u64_at(b, o + 8),
            paddr: u64_at(b, o + 24),
            filesz: u64_at(b, o + 32),
            memsz: u64_at(b, o + 40),
        };
        if seg.memsz == 0 {
            continue;
        }
        if out.count == MAX_SEGMENTS {
            return Err(ElfError::TooManySegments);
        }
        let file_end = seg.offset.checked_add(seg.filesz);
        if seg.filesz > seg.memsz || file_end.is_none_or(|e| e > b.len() as u64) {
            return Err(ElfError::SegmentOutOfFile);
        }
        let end = seg
            .paddr
            .checked_add(seg.memsz)
            .ok_or(ElfError::SegmentAddress)?;
        if seg.paddr < MIN_ADDR || end > (1 << 40) {
            return Err(ElfError::SegmentAddress);
        }
        out.segments[out.count] = seg;
        out.count += 1;
    }
    if out.count == 0 {
        return Err(ElfError::NoSegments);
    }
    let s = &out.segments[..out.count];
    for (i, a) in s.iter().enumerate() {
        for c in &s[i + 1..] {
            if a.paddr < c.paddr + c.memsz && c.paddr < a.paddr + a.memsz {
                return Err(ElfError::SegmentsOverlap);
            }
        }
    }
    let (lo, hi) = out.span();
    if hi - lo > MAX_SPAN {
        return Err(ElfError::SpanTooBig);
    }
    if !s
        .iter()
        .any(|x| entry >= x.paddr && entry < x.paddr + x.memsz)
    {
        return Err(ElfError::EntryOutsideImage);
    }
    Ok(out)
}
