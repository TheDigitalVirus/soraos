//! The macroblocks of a slice: reads what each is made of, and makes it.

use alloc::sync::Arc;
use alloc::vec::Vec;

use crate::cabac::Block;
use crate::cavlc::Levels;
use crate::code::{Code, NOWHERE, RAW};
use crate::inter::{Room, Scale, Source, Target};
use crate::intra::{self, Around};
use crate::params::{Pps, Scales, Sps, ZIGZAG4, ZIGZAG8};
use crate::picture::{NONE, Picture, Vector};
use crate::refs::Reference;
use crate::slice::{Header, Kind};
use crate::transform::{self, scaled};
use crate::{Error, Result};

const ODD: Error = Error::Damaged("a macroblock");

/// Of no slice: there is nothing there yet.
pub const NOBODY: u32 = u32::MAX;

/// What a macroblock is.
pub mod is {
    /// Made from its own picture;
    pub const INTRA: u8 = 1;
    /// that in blocks, each in its way;
    pub const BLOCKS: u8 = 2;
    /// or not coded at all.
    pub const RAW: u8 = 4;
    /// Left out: made as its neighbours.
    pub const SKIPPED: u8 = 8;
    /// All of it has its vectors from the pictures around.
    pub const DIRECT: u8 = 16;
    /// Its coefficients are in blocks of 8 × 8.
    pub const EIGHT: u8 = 32;
    /// All of it moves as one.
    pub const ONE: u8 = 64;
}

/// What others need to know of a macroblock.
#[derive(Clone, Copy)]
pub struct Info {
    pub slice: u32,
    pub kind: u8,
    /// Quantizer, for the edges.
    pub qp: u8,
    /// Quarters of Y with coefficients (bits 0 to 3), and which kinds the colours have.
    pattern: u8,
    /// Whether the DC blocks have any: Y, Cb, Cr.
    dc: u8,
    colour_mode: u8,
    /// Blocks of 4 × 4 with coefficients, one bit each, in rows.
    pub coded: u16,
    /// How many: of Y in rows, of Cb, of Cr.
    counts: [u8; 24],
    /// How the lowest blocks were predicted, and those at the right.
    modes: [i8; 8],
    /// For each list, the quarters that do not refer to its first picture, and say so.
    far: [u8; 2],
}

impl Info {
    pub const NEW: Info = Info {
        slice: NOBODY,
        kind: 0,
        qp: 0,
        pattern: 0,
        dc: 0,
        colour_mode: 0,
        coded: 0,
        counts: [0; 24],
        modes: [2; 8],
        far: [0; 2],
    };

    fn has(&self, what: u8) -> bool {
        self.kind & what != 0
    }
}

/// How the edges of the macroblocks of a slice are smoothed.
#[derive(Clone, Copy)]
pub struct Edges {
    pub mode: u32,
    pub offsets: [i32; 2],
    pub chroma_qp: [i32; 2],
}

/// Differences of vectors of the lowest blocks and of those at the right, for each list.
type Differences = [[[u8; 2]; 8]; 2];

/// A picture being decoded.
#[derive(Default)]
pub struct Frame {
    pub pic: Picture,
    pub info: Vec<Info>,
    differences: Vec<Differences>,
    pub slices: Vec<Edges>,
    /// Macroblocks still missing.
    pub missing: usize,
}

impl Frame {
    pub fn start(&mut self, pic: Picture) {
        let n = pic.width / 16 * (pic.height / 16);
        self.pic = pic;
        self.info.clear();
        self.info.resize(n, Info::NEW);
        self.differences.resize(n, [[[0; 2]; 8]; 2]);
        self.slices.clear();
        self.missing = n;
    }
}

/// Around a macroblock and in it, one entry for each block of 4 × 4: the row above starts at 4, those
/// of the macroblock at 12, 20, 28 and 36, and what is at the left of each is before it. At 8 there
/// is what is above at the right; at the end of the other rows nothing ever is.
type Near<T> = [T; 40];

/// Where the block `i` is in it, in the order they are coded.
const PLACE: [u8; 16] = [
    12, 13, 20, 21, 14, 15, 22, 23, 28, 29, 36, 37, 30, 31, 38, 39,
];
/// And in rows.
const ROWS: [u8; 16] = [0, 1, 4, 5, 2, 3, 6, 7, 8, 9, 12, 13, 10, 11, 14, 15];

/// No block there, or none yet; and one that uses no picture of a list.
const ABSENT: i8 = -2;
const UNUSED: i8 = -1;

/// The quantizer of the colours for one of Y with the offset added.
pub fn chroma_qp(qp: i32) -> i32 {
    const HIGH: [u8; 22] = [
        29, 30, 31, 32, 32, 33, 34, 34, 35, 35, 36, 36, 37, 37, 37, 38, 38, 38, 39, 39, 39, 39,
    ];
    match qp.clamp(0, 51) {
        q @ 0..30 => q,
        q => HIGH[q as usize - 30].into(),
    }
}

/// How far a picture is between two others, in 256ths: for vectors, and for weights.
fn distance(at: i32, zero: i32, one: i32) -> Option<i32> {
    let tb = at.wrapping_sub(zero).clamp(-128, 127);
    let td = one.wrapping_sub(zero).clamp(-128, 127);
    let tx = (16384 + (td / 2).abs()).checked_div(td)?;
    Some(((tb * tx + 32) >> 6).clamp(-1024, 1023))
}

/// Everything a slice of a picture needs.
pub struct Slice<'a, C> {
    code: C,
    h: &'a Header,
    sps: &'a Sps,
    pps: &'a Pps,
    scales: &'a Scales,
    f: &'a mut Frame,
    lists: &'a [Vec<Reference>; 2],
    /// Its number in the picture.
    id: u32,
    /// The macroblock: which, and where.
    mb: usize,
    x: usize,
    y: usize,
    /// Those of the same slice around it: left, above, above to the right and to the left.
    left: Option<usize>,
    above: Option<usize>,
    right: Option<usize>,
    corner: Option<usize>,
    qp: i32,
    changed: bool,
    /// For a B picture: how far it is between the pictures of each pair, if they are apart.
    between: Vec<Option<i32>>,
    // What follows is of the macroblock being read.
    this: Info,
    refs: [Near<i8>; 2],
    vectors: [Near<Vector>; 2],
    differences: [Near<[u8; 2]>; 2],
    luma: [[i16; 16]; 16],
    luma8: [[i16; 64]; 4],
    chroma: [[i16; 16]; 8],
    /// Blocks of the colours that have coefficients.
    coloured: u8,
    levels: Levels,
    room: Room,
}

/// How a macroblock is cut into parts that move.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Cut {
    No,
    Rows,
    Columns,
    /// In quarters, each cut in its own way: 0 not at all, 1 in rows, 2 in columns, 3 in both.
    Quarters([u8; 4]),
}

impl<'a, C: Code> Slice<'a, C> {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        code: C,
        h: &'a Header,
        sps: &'a Sps,
        pps: &'a Pps,
        scales: &'a Scales,
        f: &'a mut Frame,
        lists: &'a [Vec<Reference>; 2],
    ) -> Slice<'a, C> {
        let id = f.slices.len() as u32;
        f.slices.push(Edges {
            mode: h.deblock,
            offsets: h.offsets,
            chroma_qp: pps.chroma_qp,
        });
        let mut between = Vec::new();
        if h.kind == Kind::B {
            for zero in &lists[0] {
                for one in &lists[1] {
                    between.push(distance(f.pic.order, zero.pic.order, one.pic.order));
                }
            }
        }
        Slice {
            code,
            h,
            sps,
            pps,
            scales,
            f,
            lists,
            id,
            mb: h.first as usize,
            x: 0,
            y: 0,
            left: None,
            above: None,
            right: None,
            corner: None,
            qp: h.qp,
            changed: false,
            between,
            this: Info::NEW,
            refs: [[ABSENT; 40]; 2],
            vectors: [[[0; 2]; 40]; 2],
            differences: [[[0; 2]; 40]; 2],
            luma: [[0; 16]; 16],
            luma8: [[0; 64]; 4],
            chroma: [[0; 16]; 8],
            coloured: 0,
            levels: Levels::new(),
            room: Room::new(),
        }
    }

    /// Reads and makes all its macroblocks.
    pub fn run(mut self) -> Result<()> {
        loop {
            if self.mb >= self.f.info.len() {
                return Err(Error::Damaged("a slice longer than its picture"));
            }
            self.look();
            let near = |n: Option<usize>| n.is_some_and(|n| !self.f.info[n].has(is::SKIPPED));
            let near = usize::from(near(self.left)) + usize::from(near(self.above));
            let b = self.h.kind == Kind::B;
            if self.h.kind != Kind::I && self.code.skipped(b, near) {
                self.skip()?;
            } else {
                self.read()?;
            }
            self.code.check()?;
            self.this.slice = self.id;
            let info = &mut self.f.info[self.mb];
            self.f.missing -= usize::from(info.slice == NOBODY);
            *info = self.this;
            if self.code.ends() {
                return Ok(());
            }
            self.mb += 1;
        }
    }

    /// Finds what is around the next macroblock.
    fn look(&mut self) {
        let width = self.sps.width as usize;
        (self.x, self.y) = (self.mb % width, self.mb / width);
        let of = |n: Option<usize>| n.filter(|&n| self.f.info[n].slice == self.id);
        let above = self.mb.checked_sub(width);
        (self.left, self.above, self.right, self.corner) = (
            of(self.mb.checked_sub(1).filter(|_| self.x > 0)),
            of(above),
            of(above.map(|n| n + 1).filter(|_| self.x + 1 < width)),
            of(above.and_then(|n| n.checked_sub(1)).filter(|_| self.x > 0)),
        );
        self.this = Info {
            qp: self.qp as u8,
            ..Info::NEW
        };
        self.coloured = 0;
    }

    fn info(&self, n: Option<usize>) -> Option<&Info> {
        n.map(|n| &self.f.info[n])
    }

    /// How many of the neighbours are so.
    fn near(&self, is: impl Fn(&Info) -> bool) -> usize {
        let one = |n| usize::from(self.info(n).is_some_and(&is));
        one(self.left) + one(self.above)
    }

    fn skip(&mut self) -> Result<()> {
        self.this.kind = is::SKIPPED;
        self.changed = false;
        self.gather();
        if self.h.kind == Kind::B {
            self.this.kind |= is::DIRECT;
            let cut = self.direct(15)?;
            self.keep_vectors(false);
            return self.move_parts(cut);
        }
        let (refs, vectors) = (&self.refs[0], &self.vectors[0]);
        let still = |at: usize| refs[at] == ABSENT || (refs[at] == 0 && vectors[at] == [0; 2]);
        let v = if still(11) || still(4) {
            [0; 2]
        } else {
            self.foresee(0, 12, 4, 0)
        };
        self.fill(0, 12, [4, 4], 0, v);
        self.keep_vectors(false);
        self.move_parts(Cut::No)
    }

    fn read(&mut self) -> Result<()> {
        let slice = self.h.kind;
        let near = match slice {
            Kind::I => self.near(|i| !i.has(is::BLOCKS)),
            Kind::P => 0,
            Kind::B => self.near(|i| !i.has(is::DIRECT)),
        };
        let kind = self.code.kind(slice, near);
        let whole = match slice {
            Kind::I => Some(kind),
            Kind::P => kind.checked_sub(5),
            Kind::B => kind.checked_sub(23),
        };
        match whole {
            Some(k) => self.intra(k),
            None => self.moved(kind),
        }
    }

    // -- Made from its own picture ------------------------------------------------------------

    fn intra(&mut self, kind: u32) -> Result<()> {
        self.this.kind = is::INTRA;
        self.no_vectors();
        if kind == 25 {
            return self.raw();
        }
        if kind > 25 {
            return Err(ODD);
        }
        let mut modes: Near<i8> = [2; 40];
        let mut whole = None;
        if kind == 0 {
            self.this.kind |= is::BLOCKS;
            if self.pps.transform_8x8 && self.code.eight(self.near(|i| i.has(is::EIGHT))) {
                self.this.kind |= is::EIGHT;
            }
            self.modes(&mut modes);
        } else {
            whole = Some(((kind - 1) % 4) as u8);
        }
        let mode = self.code.colour_mode(self.near(|i| i.colour_mode != 0));
        if mode > 3 {
            return Err(ODD);
        }
        self.this.colour_mode = mode as u8;
        self.this.pattern = match kind {
            0 => self.pattern(true)?,
            k => 15 * u8::from(k > 12) + 16 * ((k - 1) / 4 % 3) as u8,
        };
        if self.this.pattern != 0 || whole.is_some() {
            self.residual(whole.is_some())?;
        } else {
            self.changed = false;
        }
        // Now make it.
        let constrained = self.pps.constrained;
        let usable = |n: Option<usize>| {
            self.info(n)
                .is_some_and(|i| !constrained || i.has(is::INTRA))
        };
        let [left, above] = [usable(self.left), usable(self.above)];
        let [right, corner] = [usable(self.right), usable(self.corner)];
        let stride = self.f.pic.stride;
        let at = 16 * (self.y * stride + self.x);
        let plane = &mut self.f.pic.planes[0];
        if let Some(mode) = whole {
            intra::whole(plane, stride, at, mode, [above, left, corner])?;
            self.add_luma();
        } else if self.this.has(is::EIGHT) {
            for i in 0..4 {
                let (x, y) = (8 * (i & 1), 8 * (i >> 1));
                let has = match i {
                    0 => [above, above, left, corner],
                    1 => [above, right, true, above],
                    2 => [true, true, left, left],
                    _ => [true, false, true, true],
                };
                let at = at + y * stride + x;
                let mut around = Around::<8>::new(plane, stride, at, has);
                around.smooth();
                around.predict(modes[PLACE[4 * i] as usize] as u8, &mut plane[at..], stride)?;
                if self.this.coded >> ROWS[4 * i] & 1 != 0 {
                    transform::add8(&mut self.luma8[i], &mut plane[at..], stride);
                }
            }
        } else {
            for i in 0..16 {
                let row = ROWS[i] as usize;
                let (x, y) = (row % 4, row / 4);
                let has_right = match i {
                    0 | 1 | 4 => above,
                    5 => right,
                    2 | 6 | 8 | 9 | 10 | 12 | 14 => true,
                    _ => false,
                };
                let has_corner = match (x, y) {
                    (0, 0) => corner,
                    (0, _) => left,
                    (_, 0) => above,
                    _ => true,
                };
                let has = [y > 0 || above, has_right, x > 0 || left, has_corner];
                let at = at + 4 * (y * stride + x);
                let around = Around::<4>::new(plane, stride, at, has);
                around.predict(modes[PLACE[i] as usize] as u8, &mut plane[at..], stride)?;
                if self.this.coded >> row & 1 != 0 {
                    transform::add4(&mut self.luma[i], &mut plane[at..], stride);
                }
            }
        }
        let stride = stride / 2;
        let at = 8 * (self.y * stride + self.x);
        for plane in &mut self.f.pic.planes[1..] {
            intra::colour(
                plane,
                stride,
                at,
                self.this.colour_mode,
                [above, left, corner],
            )?;
        }
        self.add_chroma();
        Ok(())
    }

    fn raw(&mut self) -> Result<()> {
        let bytes = self.code.raw()?;
        let mut from = bytes;
        for (i, plane) in self.f.pic.planes.iter_mut().enumerate() {
            let half = usize::from(i > 0);
            let (n, stride) = (16 >> half, self.f.pic.stride >> half);
            let at = n * (self.y * stride + self.x);
            for row in plane[at..].chunks_mut(stride).take(n) {
                let (now, rest) = from.split_at(n);
                row[..n].copy_from_slice(now);
                from = rest;
            }
        }
        debug_assert!(from.is_empty() && bytes.len() == RAW);
        self.this.kind |= is::RAW;
        (self.this.qp, self.this.pattern, self.this.dc) = (0, 47, 7);
        (self.this.coded, self.this.counts) = (0xffff, [16; 24]);
        self.changed = false;
        Ok(())
    }

    /// Reads how each block is predicted.
    fn modes(&mut self, modes: &mut Near<i8>) {
        // One that is there but is not in blocks counts as the plain way, 2; if there is none, or it
        // may not be used, both do.
        let constrained = self.pps.constrained;
        let of = |n: Option<usize>, i: usize| match self.info(n) {
            None => ABSENT,
            Some(n) if constrained && !n.has(is::INTRA) => ABSENT,
            Some(n) => n.modes[i],
        };
        for i in 0..4 {
            modes[4 + i] = of(self.above, i);
            modes[11 + 8 * i] = of(self.left, 4 + i);
        }
        let step = if self.this.has(is::EIGHT) { 4 } else { 1 };
        for i in (0..16).step_by(step) {
            let at = PLACE[i] as usize;
            let (a, b) = (modes[at - 1], modes[at - 8]);
            let foreseen = if a < 0 || b < 0 { 2 } else { a.min(b) };
            let mode = match self.code.mode() {
                None => foreseen,
                Some(m) => m as i8 + i8::from(m as i8 >= foreseen),
            };
            modes[at] = mode;
            if step == 4 {
                [modes[at + 1], modes[at + 8], modes[at + 9]] = [mode; 3];
            }
        }
        for i in 0..4 {
            self.this.modes[i] = modes[36 + i];
            self.this.modes[4 + i] = modes[15 + 8 * i];
        }
    }

    // -- Coefficients ---------------------------------------------------------------------------

    fn pattern(&mut self, intra: bool) -> Result<u8> {
        // Where there is none it is as if Y had all, and the colours none.
        let of = |n: Option<usize>| self.info(n).map_or(15, |n| n.pattern);
        let (left, above) = (of(self.left), of(self.above));
        self.code.pattern(intra, left, above).ok_or(ODD)
    }

    /// Reads the quantizer and the coefficients. `whole`: the macroblock is predicted as one.
    fn residual(&mut self, whole: bool) -> Result<()> {
        let change = self.code.quantizer(self.changed);
        if !(-26..=25).contains(&change) {
            return Err(ODD);
        }
        self.changed = change != 0;
        self.qp = (self.qp + change + 52) % 52;
        self.this.qp = self.qp as u8;
        let intra = self.this.has(is::INTRA);
        // Where there is no block, the arithmetic code takes it for one like those of this macroblock.
        let nowhere = if C::ARITHMETIC && !intra { 0 } else { NOWHERE };
        let (left, above) = (self.info(self.left), self.info(self.above));
        let mut counts: Near<u8> = [0; 40];
        for i in 0..4 {
            counts[4 + i] = above.map_or(nowhere, |n| n.counts[12 + i]);
            counts[11 + 8 * i] = left.map_or(nowhere, |n| n.counts[3 + 4 * i]);
        }
        // The colours, one below the other: 2 × 2 blocks each.
        let mut colours = [[0u8; 9]; 2];
        for (c, near) in colours.iter_mut().enumerate() {
            for i in 0..2 {
                near[1 + i] = above.map_or(nowhere, |n| n.counts[18 + 4 * c + i]);
                near[3 + 3 * i] = left.map_or(nowhere, |n| n.counts[17 + 4 * c + 2 * i]);
            }
        }
        let dc = |n: Option<&Info>, i: usize| n.map_or(nowhere, |n| n.dc >> i & 1);
        let dc: [(u8, u8); 3] = core::array::from_fn(|i| (dc(left, i), dc(above, i)));
        let qp = self.qp;
        let list = if intra { 0 } else { 3 };
        let scale = &self.scales.four[list][(qp % 6) as usize];
        if whole {
            let (left, above) = if C::ARITHMETIC {
                dc[0]
            } else {
                (counts[11], counts[4])
            };
            self.code
                .block(Block::LumaDc, left, above, &mut self.levels)?;
            if self.levels.n > 0 {
                self.this.dc |= 1;
                let mut c = [0; 16];
                self.levels
                    .iter()
                    .for_each(|(at, v)| c[ZIGZAG4[at & 15] as usize] = v);
                let c = transform::luma_dc(c, scale[0], qp);
                for (block, row) in self.luma.iter_mut().zip(ROWS) {
                    block[0] = c[row as usize];
                }
            }
        }
        let eight = self.this.has(is::EIGHT);
        for (i, at) in PLACE.into_iter().enumerate() {
            if self.this.pattern >> (i / 4) & 1 == 0 {
                continue;
            }
            let at = at as usize;
            let (left, above) = (counts[at - 1], counts[at - 8]);
            if eight && C::ARITHMETIC {
                if i % 4 == 0 {
                    self.code
                        .block(Block::Eight, left, above, &mut self.levels)?;
                    self.put_eight(i / 4, 0, 1);
                    let n = self.levels.n.min(16) as u8;
                    [counts[at], counts[at + 1], counts[at + 8], counts[at + 9]] = [n; 4];
                }
            } else if eight {
                self.code
                    .block(Block::Luma, left, above, &mut self.levels)?;
                self.put_eight(i / 4, i % 4, 4);
                counts[at] = self.levels.n as u8;
            } else {
                let kind = if whole { Block::LumaAc } else { Block::Luma };
                self.code.block(kind, left, above, &mut self.levels)?;
                counts[at] = self.levels.n as u8;
                let from = usize::from(whole);
                for (j, v) in self.levels.iter() {
                    let j = ZIGZAG4[(j + from) & 15] as usize;
                    self.luma[i][j] = scaled(v, scale[j], qp, 4);
                }
            }
        }
        for i in 0..16 {
            let (at, row) = (PLACE[i] as usize, ROWS[i] as usize);
            self.this.counts[row] = counts[at];
            self.this.coded |= u16::from(counts[at] > 0) << row;
        }
        if eight {
            // Any of a block is of all of it.
            for quarter in [0x33, 0xcc, 0x3300, 0xcc00] {
                if self.this.coded & quarter != 0 {
                    self.this.coded |= quarter;
                }
            }
        }
        let colours_have = self.this.pattern >> 4;
        if colours_have == 0 {
            return Ok(());
        }
        let qps = self.pps.chroma_qp.map(|o| chroma_qp(qp + o));
        let first = |c: usize| self.scales.four[list + 1 + c][(qps[c] % 6) as usize][0];
        let firsts = [first(0), first(1)];
        for c in 0..2 {
            let (left, above) = dc[1 + c];
            self.code
                .block(Block::ChromaDc, left, above, &mut self.levels)?;
            if self.levels.n > 0 {
                self.this.dc |= 2 << c;
                let mut v = [0; 4];
                self.levels.iter().for_each(|(at, l)| v[at & 3] = l);
                let v = transform::chroma_dc(v, firsts[c], qps[c]);
                for (block, v) in self.chroma[4 * c..].iter_mut().zip(v) {
                    block[0] = v;
                }
                self.coloured |= 15 << (4 * c);
            }
        }
        if colours_have < 2 {
            return Ok(());
        }
        for c in 0..2 {
            let scale = &self.scales.four[list + 1 + c][(qps[c] % 6) as usize];
            for i in 0..4 {
                let near = &mut colours[c];
                let at = 4 + i % 2 + 3 * (i / 2);
                let (left, above) = (near[at - 1], near[at - 3]);
                self.code
                    .block(Block::ChromaAc, left, above, &mut self.levels)?;
                near[at] = self.levels.n as u8;
                self.this.counts[16 + 4 * c + i] = near[at];
                for (j, v) in self.levels.iter() {
                    let j = ZIGZAG4[(j + 1) & 15] as usize;
                    self.chroma[4 * c + i][j] = scaled(v, scale[j], qps[c], 4);
                }
                self.coloured |= u8::from(near[at] > 0) << (4 * c + i);
            }
        }
        Ok(())
    }

    /// Puts the coefficients read into the block `i` of 8 × 8: every `step`th from `first` on.
    fn put_eight(&mut self, i: usize, first: usize, step: usize) {
        let list = usize::from(!self.this.has(is::INTRA));
        let scale = &self.scales.eight[list][(self.qp % 6) as usize];
        for (j, v) in self.levels.iter() {
            let j = ZIGZAG8[(step * j + first) & 63] as usize;
            self.luma8[i][j] = scaled(v, scale[j], self.qp, 6);
        }
    }

    /// Adds what is left of Y to the prediction, if that is all there.
    fn add_luma(&mut self) {
        let stride = self.f.pic.stride;
        let at = 16 * (self.y * stride + self.x);
        let plane = &mut self.f.pic.planes[0];
        if self.this.has(is::EIGHT) {
            for i in 0..4 {
                if self.this.coded >> ROWS[4 * i] & 1 != 0 {
                    let at = at + 8 * ((i >> 1) * stride + (i & 1));
                    transform::add8(&mut self.luma8[i], &mut plane[at..], stride);
                }
            }
            return;
        }
        for (block, row) in self.luma.iter_mut().zip(ROWS) {
            if self.this.coded >> row & 1 != 0 || block[0] != 0 {
                let row = row as usize;
                let at = at + 4 * ((row / 4) * stride + row % 4);
                transform::add4(block, &mut plane[at..], stride);
            }
        }
    }

    fn add_chroma(&mut self) {
        let stride = self.f.pic.stride / 2;
        let at = 8 * (self.y * stride + self.x);
        for i in (0..8).filter(|i| self.coloured >> i & 1 != 0) {
            let plane = &mut self.f.pic.planes[1 + i / 4];
            let at = at + 4 * ((i / 2 % 2) * stride + i % 2);
            transform::add4(&mut self.chroma[i], &mut plane[at..], stride);
        }
    }
}

// -- Made from other pictures -----------------------------------------------------------------------

impl<C: Code> Slice<'_, C> {
    /// Nothing of this macroblock is from another picture.
    fn no_vectors(&mut self) {
        let stride = self.f.pic.width / 8;
        let at = 2 * (self.y * stride + self.x);
        for list in 0..2 {
            for at in [at, at + stride] {
                self.f.pic.index[list][at..at + 2].fill(UNUSED);
                self.f.pic.from[list][at..at + 2].fill(NONE);
            }
        }
        if C::ARITHMETIC && self.h.kind != Kind::I {
            self.f.differences[self.mb] = [[[0; 2]; 8]; 2];
        }
    }

    /// Gets the vectors around this macroblock.
    fn gather(&mut self) {
        let lists = if self.h.kind == Kind::B { 2 } else { 1 };
        let pic = &self.f.pic;
        let (wide, narrow) = (pic.width / 4, pic.width / 8);
        let (x, y) = (4 * self.x, 4 * self.y);
        for list in 0..lists {
            let (refs, vectors) = (&mut self.refs[list], &mut self.vectors[list]);
            for row in 0..4 {
                refs[12 + 8 * row..16 + 8 * row].fill(ABSENT);
            }
            // Where a block is only counts if there is one.
            let mut take = |to: usize, there: Option<usize>, x: usize, y: usize| {
                let index = there.map(|_| pic.index[list][y / 2 * narrow + x / 2]);
                (refs[to], vectors[to]) = match index {
                    None => (ABSENT, [0; 2]),
                    Some(r @ 0..) => (r, pic.vectors[list][y * wide + x]),
                    Some(_) => (UNUSED, [0; 2]),
                };
            };
            for i in 0..4 {
                take(4 + i, self.above, x + i, y.wrapping_sub(1));
                take(11 + 8 * i, self.left, x.wrapping_sub(1), y + i);
            }
            take(8, self.right, x + 4, y.wrapping_sub(1));
            take(3, self.corner, x.wrapping_sub(1), y.wrapping_sub(1));
            if C::ARITHMETIC {
                let of = |n: Option<usize>| n.map_or([[0; 2]; 8], |n| self.f.differences[n][list]);
                let (left, above) = (of(self.left), of(self.above));
                let d = &mut self.differences[list];
                for i in 0..4 {
                    d[4 + i] = above[i];
                    d[11 + 8 * i] = left[4 + i];
                    d[12 + 8 * i..16 + 8 * i].fill([0; 2]);
                }
            }
        }
    }

    /// The vector to be expected for a part `width` blocks wide at `at`, from those around it.
    fn foresee(&self, list: usize, at: usize, width: usize, index: i8) -> Vector {
        let (refs, vectors) = (&self.refs[list], &self.vectors[list]);
        let (a, b) = (at - 1, at - 8);
        let mut c = b + width;
        if refs[c] == ABSENT {
            c = b - 1;
        }
        if refs[b] == ABSENT && refs[c] == ABSENT && refs[a] != ABSENT {
            return vectors[a];
        }
        let same = [a, b, c].map(|n| refs[n] == index);
        match same {
            [true, false, false] => vectors[a],
            [false, true, false] => vectors[b],
            [false, false, true] => vectors[c],
            _ => {
                let [a, b, c] = [vectors[a], vectors[b], vectors[c]];
                let middle = |i: usize| a[i].max(b[i]).min(a[i].min(b[i]).max(c[i]));
                [middle(0), middle(1)]
            }
        }
    }

    /// Sets a part of so many blocks, across and down.
    fn fill(&mut self, list: usize, at: usize, size: [usize; 2], index: i8, v: Vector) {
        for row in 0..size[1] {
            let at = at + 8 * row;
            self.refs[list][at..at + size[0]].fill(index);
            self.vectors[list][at..at + size[0]].fill(v);
        }
    }

    /// Leaves the vectors for later macroblocks and pictures.
    fn keep_vectors(&mut self, differ: bool) {
        let pic = &mut self.f.pic;
        let (wide, narrow) = (pic.width / 4, pic.width / 8);
        let at = 4 * (self.y * wide + self.x);
        let small = 2 * (self.y * narrow + self.x);
        for list in 0..2 {
            let used = list == 0 || self.h.kind == Kind::B;
            for row in 0..2 {
                for i in 0..2 {
                    let index = self.refs[list][12 + 16 * row + 2 * i];
                    let index = if used { index.max(UNUSED) } else { UNUSED };
                    let r = self.lists[list].get(index as usize);
                    pic.index[list][small + row * narrow + i] = index;
                    pic.from[list][small + row * narrow + i] = r.map_or(NONE, |r| r.pic.id);
                }
            }
            if used {
                for row in 0..4 {
                    let from = &self.vectors[list][12 + 8 * row..][..4];
                    pic.vectors[list][at + row * wide..][..4].copy_from_slice(from);
                }
            }
            if C::ARITHMETIC {
                let (to, from) = (
                    &mut self.f.differences[self.mb][list],
                    &self.differences[list],
                );
                for i in 0..4 {
                    to[i] = if differ { from[36 + i] } else { [0; 2] };
                    to[4 + i] = if differ { from[15 + 8 * i] } else { [0; 2] };
                }
            }
        }
    }

    /// A macroblock made from other pictures, of the kind `kind` of its slice.
    fn moved(&mut self, kind: u32) -> Result<()> {
        // Which lists each half uses: 1 the first, 2 the second, 3 both.
        const PAIRS: [[u8; 2]; 9] = [
            [1, 1],
            [2, 2],
            [1, 2],
            [2, 1],
            [1, 3],
            [2, 3],
            [3, 1],
            [3, 2],
            [3, 3],
        ];
        self.gather();
        let b = self.h.kind == Kind::B;
        // Whether its coefficients could be in blocks of 8 × 8.
        let mut large = true;
        let cut = match (b, kind) {
            (true, 0) => {
                self.this.kind |= is::DIRECT;
                large = self.sps.direct_8x8;
                self.direct(15)?
            }
            (false, 0) | (true, 1..=3) => {
                let uses = if b { kind as u8 } else { 1 };
                self.parts(Cut::No, [uses, 0])?
            }
            (false, 1) => self.parts(Cut::Rows, [1, 1])?,
            (false, 2) => self.parts(Cut::Columns, [1, 1])?,
            (true, 4..=21) => {
                let cut = if kind & 1 == 0 {
                    Cut::Rows
                } else {
                    Cut::Columns
                };
                self.parts(cut, PAIRS[(kind as usize - 4) / 2])?
            }
            (false, 3 | 4) | (true, 22) => self.quarters(kind == 4, &mut large)?,
            _ => return Err(ODD),
        };
        self.keep_vectors(true);
        self.this.pattern = self.pattern(false)?;
        if self.this.pattern & 15 != 0 && large && self.pps.transform_8x8 {
            let near = self.near(|i| i.has(is::EIGHT));
            if self.code.eight(near) {
                self.this.kind |= is::EIGHT;
            }
        }
        if self.this.pattern != 0 {
            self.residual(false)?;
        } else {
            self.changed = false;
        }
        self.move_parts(cut)?;
        if self.this.coded != 0 {
            self.add_luma();
        }
        self.add_chroma();
        Ok(())
    }

    /// Reads which picture the part at the quarter `q` is from, and says so to those after it.
    fn reference(&mut self, list: usize, q: usize, quarters: u8) -> Result<i8> {
        let n = self.h.refs[list];
        if n < 2 {
            return Ok(0);
        }
        let far =
            |n: Option<usize>, q: usize| self.info(n).is_some_and(|n| n.far[list] >> q & 1 != 0);
        let own = |q: usize| self.this.far[list] >> q & 1 != 0;
        let left = if q & 1 == 0 {
            far(self.left, q + 1)
        } else {
            own(q - 1)
        };
        let above = if q & 2 == 0 {
            far(self.above, q + 2)
        } else {
            own(q - 2)
        };
        let r = self
            .code
            .reference(n, usize::from(left) + 2 * usize::from(above));
        if r as usize >= n {
            return Err(ODD);
        }
        if r > 0 {
            self.this.far[list] |= quarters;
        }
        Ok(r as i8)
    }

    /// Reads the vector of a part, given what was to be expected.
    fn vector(&mut self, list: usize, at: usize, size: [usize; 2], index: i8, foreseen: Vector) {
        let d = &mut self.differences[list];
        let near = [d[at - 1], d[at - 8]];
        let near = [near[0][0] + near[1][0], near[0][1] + near[1][1]];
        let (v, plain) = self.code.vector(near);
        if C::ARITHMETIC {
            for row in 0..size[1] {
                d[at + 8 * row..][..size[0]].fill(plain);
            }
        }
        let v = [
            foreseen[0].wrapping_add(v[0] as i16),
            foreseen[1].wrapping_add(v[1] as i16),
        ];
        self.fill(list, at, size, index, v);
    }

    /// Reads a macroblock in one part or two, that use these lists.
    fn parts(&mut self, cut: Cut, uses: [u8; 2]) -> Result<Cut> {
        // The quarter each starts at, those it has, its size, and where it is.
        let parts: &[(usize, u8, [usize; 2])] = match cut {
            Cut::Rows => &[(0, 3, [4, 2]), (2, 12, [4, 2])],
            Cut::Columns => &[(0, 5, [2, 4]), (1, 10, [2, 4])],
            _ => &[(0, 15, [4, 4])],
        };
        let mut index = [[UNUSED; 2]; 2];
        for (list, index) in index.iter_mut().enumerate() {
            for ((index, uses), &(q, quarters, _)) in index.iter_mut().zip(uses).zip(parts) {
                if uses >> list & 1 != 0 {
                    *index = self.reference(list, q, quarters)?;
                }
            }
        }
        for (list, index) in index.into_iter().enumerate() {
            for (i, &(q, _, size)) in parts.iter().enumerate() {
                let (at, index) = (12 + 2 * (q & 1) + 8 * (q & 2), index[i]);
                if index < 0 {
                    self.fill(list, at, size, UNUSED, [0; 2]);
                    continue;
                }
                // Halves look first to the side where they are alone.
                let first = match (cut, i) {
                    (Cut::Rows, 0) => Some(at - 8),
                    (Cut::Rows, _) | (Cut::Columns, 0) => Some(at - 1),
                    (Cut::Columns, _) => {
                        let c = at - 8 + 2;
                        Some(if self.refs[list][c] == ABSENT {
                            at - 9
                        } else {
                            c
                        })
                    }
                    _ => None,
                };
                let foreseen = match first.filter(|&n| self.refs[list][n] == index) {
                    Some(n) => self.vectors[list][n],
                    None => self.foresee(list, at, size[0], index),
                };
                self.vector(list, at, size, index, foreseen);
            }
        }
        Ok(cut)
    }

    /// Reads one in quarters. `first`: all are from the first picture. `large`: no part of it is
    /// smaller than 8 × 8.
    fn quarters(&mut self, first: bool, large: &mut bool) -> Result<Cut> {
        // For B: the lists each uses (0: none is told), and how it is cut.
        const KINDS: [(u8, u8); 13] = [
            (0, 0),
            (1, 0),
            (2, 0),
            (3, 0),
            (1, 1),
            (1, 2),
            (2, 1),
            (2, 2),
            (3, 1),
            (3, 2),
            (1, 3),
            (2, 3),
            (3, 3),
        ];
        let b = self.h.kind == Kind::B;
        let mut kinds = [(1, 0); 4];
        let mut direct = 0;
        for (i, k) in kinds.iter_mut().enumerate() {
            let v = self.code.quarter(b);
            *k = match b {
                true => *KINDS.get(v as usize).ok_or(ODD)?,
                false if v < 4 => (1, v as u8),
                false => return Err(ODD),
            };
            if k.0 == 0 {
                direct |= 1 << i;
                *large &= self.sps.direct_8x8;
            }
            *large &= k.1 == 0;
        }
        let mut index = [[UNUSED; 4]; 2];
        for (list, index) in index.iter_mut().enumerate() {
            for (q, index) in index.iter_mut().enumerate() {
                if kinds[q].0 >> list & 1 != 0 {
                    *index = if first {
                        0
                    } else {
                        self.reference(list, q, 1 << q)?
                    };
                }
            }
        }
        // Those that are not told are made before the others, but these may not see them yet.
        let mut told = None;
        if direct != 0 {
            let own = self.direct(direct)?;
            if let Cut::Quarters(cuts) = own {
                for q in (0..4).filter(|q| direct >> q & 1 != 0) {
                    kinds[q].1 = cuts[q];
                }
            }
            told = Some((self.refs, self.vectors));
            for list in 0..2 {
                for row in 0..4 {
                    self.refs[list][12 + 8 * row..][..4].fill(ABSENT);
                }
            }
        }
        for (list, index) in index.into_iter().enumerate().take(if b { 2 } else { 1 }) {
            for q in 0..4 {
                let at = 12 + 2 * (q & 1) + 8 * (q & 2);
                match (&told, kinds[q].0) {
                    (Some((refs, vectors)), 0) => {
                        for at in [at, at + 1, at + 8, at + 9] {
                            self.refs[list][at] = refs[list][at];
                            self.vectors[list][at] = vectors[list][at];
                        }
                        continue;
                    }
                    (_, uses) if uses >> list & 1 == 0 => {
                        self.fill(list, at, [2, 2], UNUSED, [0; 2]);
                        continue;
                    }
                    _ => {}
                }
                let (size, parts): (_, &[usize]) = match kinds[q].1 {
                    0 => ([2, 2], &[0]),
                    1 => ([2, 1], &[0, 8]),
                    2 => ([1, 2], &[0, 1]),
                    _ => ([1, 1], &[0, 1, 8, 9]),
                };
                for part in parts {
                    let foreseen = self.foresee(list, at + part, size[0], index[q]);
                    self.vector(list, at + part, size, index[q], foreseen);
                }
            }
        }
        Ok(Cut::Quarters(kinds.map(|k| k.1)))
    }

    /// Finds the vectors of the quarters of a macroblock of B that does not tell them, from those
    /// around it or from the same place in the next picture. Returns how it is cut.
    fn direct(&mut self, quarters: u8) -> Result<Cut> {
        let next = self.lists[1].first().ok_or(ODD)?;
        let col: Arc<Picture> = next.pic.clone();
        if (col.width, col.height) != (self.f.pic.width, self.f.pic.height) {
            return Err(ODD);
        }
        let (wide, narrow) = (col.width / 4, col.width / 8);
        // Where the block at `(x, y)` in this macroblock came from there: index, picture, vector.
        let (left, top) = (self.x, self.y);
        let then = |x: usize, y: usize| {
            let at = (2 * top + y / 2) * narrow + 2 * left + x / 2;
            let list = usize::from(col.index[0][at] < 0);
            let index = col.index[list][at];
            let v = col.vectors[list][(4 * top + y) * wide + 4 * left + x];
            if index < 0 {
                (UNUSED, NONE, [0; 2])
            } else {
                (index, col.from[list][at], v)
            }
        };
        let corners = self.sps.direct_8x8;
        // The block of a quarter that stands for all of it, or each for itself.
        let place = |q: usize, i: usize| match corners {
            true => (3 * (q & 1), 3 * (q >> 1)),
            false => (2 * (q & 1) + (i & 1), 2 * (q >> 1) + (i >> 1)),
        };
        let count = if corners { 1 } else { 4 };
        let mut cuts = [0; 4];
        let chosen = (0..4).filter(|q| quarters >> q & 1 != 0);
        if self.h.spatial {
            // The nearest picture that those around refer to, and what is to be expected then.
            let mut index = [UNUSED; 2];
            let mut v = [[0; 2]; 2];
            for list in 0..2 {
                let r = &self.refs[list];
                let c = if r[8] == ABSENT { r[3] } else { r[8] };
                // As bytes without a sign, those that are not there are the largest.
                let least = (r[11] as u8).min(r[4] as u8).min(c as u8);
                index[list] = (least as i8).max(UNUSED);
                if index[list] >= 0 {
                    v[list] = self.foresee(list, 12, 4, index[list]);
                }
            }
            if index == [UNUSED; 2] {
                index = [0; 2];
                v = [[0; 2]; 2];
            }
            let still = !next.long;
            let mut uniform = quarters == 15;
            for q in chosen {
                let at = 12 + 2 * (q & 1) + 8 * (q & 2);
                let mut zero = [false; 4];
                for (i, zero) in zero.iter_mut().enumerate().take(count) {
                    let (x, y) = place(q, i);
                    let (r, _, v) = then(x, y);
                    *zero = still && r == 0 && v.iter().all(|v| (-1..=1).contains(v));
                }
                if corners {
                    zero = [zero[0]; 4];
                }
                for list in 0..2 {
                    for (i, zero) in zero.iter().enumerate() {
                        let v = if index[list] == 0 && *zero {
                            [0; 2]
                        } else {
                            v[list]
                        };
                        let at = at + (i & 1) + 8 * (i >> 1);
                        (self.refs[list][at], self.vectors[list][at]) = (index[list], v);
                    }
                }
                let moves = (0..2).any(|l| index[l] == 0 && v[l] != [0; 2]);
                uniform &= !moves || zero == [false; 4];
                if moves && zero != [zero[0]; 4] {
                    cuts[q] = 3;
                }
            }
            return Ok(if uniform {
                Cut::No
            } else {
                Cut::Quarters(cuts)
            });
        }
        let ones = self.lists[1].len();
        for q in chosen {
            let at = 12 + 2 * (q & 1) + 8 * (q & 2);
            for i in 0..count {
                let (x, y) = place(q, i);
                let (r, id, v) = then(x, y);
                // The same picture as then, wherever it is now; if there was none, the first.
                let zero = match r {
                    0.. => self.lists[0]
                        .iter()
                        .position(|r| r.pic.id == id)
                        .unwrap_or(0),
                    _ => 0,
                };
                let long = self.lists[0].get(zero).is_none_or(|r| r.long);
                let between = self.between.get(zero * ones).copied().flatten();
                let (zero_v, one_v) = match between.filter(|_| !long) {
                    Some(d) => {
                        let z = v.map(|v| ((d * i32::from(v) + 128) >> 8) as i16);
                        (z, [z[0].wrapping_sub(v[0]), z[1].wrapping_sub(v[1])])
                    }
                    None => (v, [0; 2]),
                };
                let (at, n) = if corners {
                    (at, 2)
                } else {
                    (at + (i & 1) + 8 * (i >> 1), 1)
                };
                self.fill(0, at, [n; 2], zero as i8, zero_v);
                self.fill(1, at, [n; 2], 0, one_v);
            }
            cuts[q] = if corners { 0 } else { 3 };
        }
        Ok(Cut::Quarters(cuts))
    }

    /// Makes each part of the macroblock from the pictures it refers to.
    fn move_parts(&mut self, cut: Cut) -> Result<()> {
        match cut {
            Cut::No => {
                self.this.kind |= is::ONE;
                self.move_part(12, [16, 16]);
            }
            Cut::Rows => {
                self.move_part(12, [16, 8]);
                self.move_part(28, [16, 8]);
            }
            Cut::Columns => {
                self.move_part(12, [8, 16]);
                self.move_part(14, [8, 16]);
            }
            Cut::Quarters(cuts) => {
                for (q, cut) in cuts.into_iter().enumerate() {
                    let at = 12 + 2 * (q & 1) + 8 * (q & 2);
                    let (size, parts): (_, &[usize]) = match cut {
                        0 => ([8, 8], &[0]),
                        1 => ([8, 4], &[0, 8]),
                        2 => ([4, 8], &[0, 1]),
                        _ => ([4, 4], &[0, 1, 8, 9]),
                    };
                    parts
                        .iter()
                        .for_each(|part| self.move_part(at + part, size));
                }
            }
        }
        Ok(())
    }

    fn move_part(&mut self, at: usize, size: [usize; 2]) {
        let index = [
            self.refs[0][at],
            if self.h.kind == Kind::B {
                self.refs[1][at]
            } else {
                UNUSED
            },
        ];
        let source = |list: usize| {
            let r = self.lists[list].get(usize::try_from(index[list]).ok()?)?;
            Some(Source {
                pic: &r.pic,
                vector: self.vectors[list][at],
            })
        };
        let from = [source(0), source(1)];
        let [zero, one] = index.map(|i| i.max(0) as usize);
        let both = from[0].is_some() && from[1].is_some();
        let (x, y) = (
            16 * self.x + 4 * (at % 8 - 4),
            16 * self.y + 4 * (at / 8 - 1),
        );
        let implied = self.h.kind == Kind::B && self.pps.weighted_two == 2 && both;
        let even = implied.then(|| {
            let long = self.lists[0][zero].long || self.lists[1][one].long;
            let d = self
                .between
                .get(zero * self.lists[1].len() + one)
                .copied()
                .flatten();
            let d = d.filter(|_| !long);
            let w = d
                .map(|d| d >> 2)
                .filter(|w| (-64..=128).contains(w))
                .unwrap_or(32);
            Scale {
                shift: 5,
                weight: [64 - w, w],
                offset: [0; 2],
            }
        });
        for (i, plane) in self.f.pic.planes.iter_mut().enumerate() {
            let half = usize::from(i > 0);
            let stride = self.f.pic.stride >> half;
            let told = self.h.weights.as_ref().map(|(shifts, lists)| {
                let shift = shifts[half];
                let of =
                    |list: usize, n: usize| lists[list].get(n).map_or((1 << shift, 0), |w| w[i]);
                let (a, b) = (of(0, zero), of(1, one));
                Scale {
                    shift,
                    weight: [a.0, b.0],
                    offset: [a.1, b.1],
                }
            });
            // The same for both is no weight at all.
            let plain = |s: &Scale| s.weight == [1 << s.shift; 2] && s.offset == [0; 2];
            let scale = told.or(even).filter(|s| !plain(s));
            let out = &mut plane[(y >> half) * stride + (x >> half)..];
            let target = Target {
                plane: i,
                at: [x, y],
                size,
            };
            self.room.block(out, stride, target, &from, scale);
        }
    }
}
