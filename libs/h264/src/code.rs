//! The two ways the elements of a macroblock are written: codes of variable length, and
//! arithmetic ones. What follows is the same for both.

use crate::bits::Bits;
use crate::cabac::{Block, Cabac};
use crate::cavlc::{self, Expect, Levels};
use crate::slice::Kind;
use crate::{Error, Result};

/// More coefficients than a block has: there is no block there.
pub const NOWHERE: u8 = 64;

/// How many bytes a macroblock that is not coded has.
pub const RAW: usize = 384;

/// The elements in the order they come. The numbers that some take say what the neighbours have:
/// only the arithmetic code uses them.
pub trait Code {
    const ARITHMETIC: bool;

    /// Whether this macroblock is left out. `near`: neighbours that are not.
    fn skipped(&mut self, b: bool, near: usize) -> bool;
    /// Whether that was the last macroblock.
    fn ends(&mut self) -> bool;
    /// The kind of a macroblock, as in the tables for this kind of slice: from 5 on (P) or 23 on (B)
    /// they are those of I. `near`: neighbours that are not whole (I), or not direct (B).
    fn kind(&mut self, slice: Kind, near: usize) -> u32;
    /// That of a quarter of it.
    fn quarter(&mut self, b: bool) -> u32;
    /// Whether its blocks are of 8 × 8. `near`: neighbours whose blocks are.
    fn eight(&mut self, near: usize) -> bool;
    /// How a block is predicted: as was foreseen, or one of the other eight ways.
    fn mode(&mut self) -> Option<u8>;
    /// And the colours. `near`: neighbours where it is not the first way.
    fn colour_mode(&mut self, near: usize) -> u32;
    /// Which picture of a list of `n`, more than one. `near`: whether it is not the first at the
    /// left (1) and above (2).
    fn reference(&mut self, n: usize, near: usize) -> u32;
    /// How far a vector is from the one foreseen; and that without its sign, as neighbours need it.
    fn vector(&mut self, near: [u8; 2]) -> ([i32; 2], [u8; 2]);
    /// Which quarters of Y have coefficients, and which kinds of them the colours have.
    fn pattern(&mut self, intra: bool, left: u8, above: u8) -> Option<u8>;
    /// Change of the quantizer. `changed`: the last macroblock had one.
    fn quantizer(&mut self, changed: bool) -> i32;
    /// The coefficients of a block; those of its neighbours are so many.
    fn block(&mut self, kind: Block, left: u8, above: u8, out: &mut Levels) -> Result<()>;
    /// The samples of a macroblock that is not coded.
    fn raw(&mut self) -> Result<&[u8]>;
    /// An error if more was read than there is.
    fn check(&self) -> Result<()>;
}

/// Codes of variable length.
pub struct Variable<'a> {
    pub bits: Bits<'a>,
    /// Macroblocks still to be left out before the next one, if that was read.
    pub run: Option<u32>,
}

/// The patterns for each code: `(intra, inter)`.
static PATTERNS: [(u8, u8); 48] = [
    (47, 0),
    (31, 16),
    (15, 1),
    (0, 2),
    (23, 4),
    (27, 8),
    (29, 32),
    (30, 3),
    (7, 5),
    (11, 10),
    (13, 12),
    (14, 15),
    (39, 47),
    (43, 7),
    (45, 11),
    (46, 13),
    (16, 14),
    (3, 6),
    (5, 9),
    (10, 31),
    (12, 35),
    (19, 37),
    (21, 42),
    (26, 44),
    (28, 33),
    (35, 34),
    (37, 36),
    (42, 40),
    (44, 39),
    (1, 43),
    (2, 45),
    (4, 46),
    (8, 17),
    (17, 18),
    (18, 20),
    (20, 24),
    (24, 19),
    (6, 21),
    (9, 26),
    (22, 28),
    (25, 23),
    (32, 27),
    (33, 29),
    (34, 30),
    (36, 22),
    (40, 25),
    (38, 38),
    (41, 41),
];

impl Code for Variable<'_> {
    const ARITHMETIC: bool = false;

    fn skipped(&mut self, _: bool, _: usize) -> bool {
        let run = self.run.unwrap_or_else(|| self.bits.ue());
        self.run = run.checked_sub(1);
        run > 0
    }

    fn ends(&mut self) -> bool {
        !matches!(self.run, Some(1..)) && !self.bits.more()
    }

    fn kind(&mut self, _: Kind, _: usize) -> u32 {
        self.bits.ue()
    }

    fn quarter(&mut self, _: bool) -> u32 {
        self.bits.ue()
    }

    fn eight(&mut self, _: usize) -> bool {
        self.bits.flag()
    }

    fn mode(&mut self) -> Option<u8> {
        if self.bits.flag() {
            None
        } else {
            Some(self.bits.u(3) as u8)
        }
    }

    fn colour_mode(&mut self, _: usize) -> u32 {
        self.bits.ue()
    }

    fn reference(&mut self, n: usize, _: usize) -> u32 {
        self.bits.te(n as u32 - 1)
    }

    fn vector(&mut self, _: [u8; 2]) -> ([i32; 2], [u8; 2]) {
        ([self.bits.se(), self.bits.se()], [0; 2])
    }

    fn pattern(&mut self, intra: bool, _: u8, _: u8) -> Option<u8> {
        let p = PATTERNS.get(self.bits.ue() as usize)?;
        Some(if intra { p.0 } else { p.1 })
    }

    fn quantizer(&mut self, _: bool) -> i32 {
        self.bits.se()
    }

    fn block(&mut self, kind: Block, left: u8, above: u8, out: &mut Levels) -> Result<()> {
        let sum = left + above;
        let expect = match kind {
            Block::ChromaDc => Expect::Chroma,
            _ if sum < NOWHERE => Expect::About((sum + 1) >> 1),
            _ => Expect::About(sum & 31),
        };
        let most = match kind {
            Block::ChromaDc => 4,
            Block::LumaAc | Block::ChromaAc => 15,
            _ => 16,
        };
        cavlc::block(&mut self.bits, expect, most, out)
    }

    fn raw(&mut self) -> Result<&[u8]> {
        self.bits.align();
        let bytes = self.bits.bytes().get(..RAW);
        self.bits.skip(8 * RAW as u32);
        bytes.ok_or(Error::Damaged("the data end too soon"))
    }

    fn check(&self) -> Result<()> {
        self.bits.check()
    }
}

/// Arithmetic codes.
pub struct Arithmetic<'a>(pub Cabac<'a>);

impl Arithmetic<'_> {
    /// The kind of a macroblock of I after the first bit, whose contexts start at `at`; `more`: they
    /// are those of a slice of I, which has more of them.
    fn whole(&mut self, at: usize, more: usize) -> u32 {
        if self.0.ends() {
            return 25;
        }
        let c = &mut self.0;
        let mut v = 1 + 12 * u32::from(c.bit(at + 1));
        if c.bit(at + 2) {
            v += 4 + 4 * u32::from(c.bit(at + 2 + more));
        }
        v += 2 * u32::from(c.bit(at + 3 + more));
        v + u32::from(c.bit(at + 3 + 2 * more))
    }

    fn far(&mut self, at: usize, near: u8) -> i32 {
        let c = &mut self.0;
        let first = usize::from(near > 2) + usize::from(near > 32);
        if !c.bit(at + first) {
            return 0;
        }
        let (mut v, mut context) = (1, at + 3);
        while v < 9 && c.bit(context) {
            context += usize::from(v < 4);
            v += 1;
        }
        if v == 9 {
            v += c.golomb(3);
        }
        if c.even() { -v } else { v }
    }
}

impl Code for Arithmetic<'_> {
    const ARITHMETIC: bool = true;

    fn skipped(&mut self, b: bool, near: usize) -> bool {
        self.0.bit(if b { 24 } else { 11 } + near)
    }

    fn ends(&mut self) -> bool {
        self.0.ends()
    }

    fn kind(&mut self, slice: Kind, near: usize) -> u32 {
        let c = &mut self.0;
        match slice {
            Kind::I => match c.bit(3 + near) {
                true => self.whole(5, 1),
                false => 0,
            },
            Kind::P => match c.bit(14) {
                true => match c.bit(17) {
                    true => 5 + self.whole(17, 0),
                    false => 5,
                },
                false => match c.bit(15) {
                    true => 2 - u32::from(c.bit(17)),
                    false => 3 * u32::from(c.bit(16)),
                },
            },
            Kind::B => {
                if !c.bit(27 + near) {
                    return 0;
                }
                if !c.bit(30) {
                    return 1 + u32::from(c.bit(32));
                }
                let mut v = u32::from(c.bit(31));
                for _ in 0..3 {
                    v = 2 * v + u32::from(c.bit(32));
                }
                match v {
                    0..8 => v + 3,
                    13 => match c.bit(32) {
                        true => 23 + self.whole(32, 0),
                        false => 23,
                    },
                    14 => 11,
                    15 => 22,
                    _ => 2 * v + u32::from(c.bit(32)) - 4,
                }
            }
        }
    }

    fn quarter(&mut self, b: bool) -> u32 {
        let c = &mut self.0;
        if !b {
            return match () {
                _ if c.bit(21) => 0,
                _ if !c.bit(22) => 1,
                _ => 3 - u32::from(c.bit(23)),
            };
        }
        if !c.bit(36) {
            return 0;
        }
        if !c.bit(37) {
            return 1 + u32::from(c.bit(39));
        }
        let mut v = 3;
        if c.bit(38) {
            if c.bit(39) {
                return 11 + u32::from(c.bit(39));
            }
            v = 7;
        }
        v += 2 * u32::from(c.bit(39));
        v + u32::from(c.bit(39))
    }

    fn eight(&mut self, near: usize) -> bool {
        self.0.bit(399 + near)
    }

    fn mode(&mut self) -> Option<u8> {
        if self.0.bit(68) {
            return None;
        }
        Some((0..3).map(|i| u8::from(self.0.bit(69)) << i).sum())
    }

    fn colour_mode(&mut self, near: usize) -> u32 {
        if !self.0.bit(64 + near) {
            return 0;
        }
        match self.0.bit(67) {
            true => 2 + u32::from(self.0.bit(67)),
            false => 1,
        }
    }

    fn reference(&mut self, _: usize, near: usize) -> u32 {
        let (mut v, mut context) = (0, near);
        while v < 32 && self.0.bit(54 + context) {
            v += 1;
            context = (context >> 2) + 4;
        }
        v
    }

    fn vector(&mut self, near: [u8; 2]) -> ([i32; 2], [u8; 2]) {
        let v = [self.far(40, near[0]), self.far(47, near[1])];
        // Two of them are added up, and what counts is whether that is more than 32.
        (v, v.map(|v| v.unsigned_abs().min(64) as u8))
    }

    fn pattern(&mut self, _: bool, left: u8, above: u8) -> Option<u8> {
        let mut v = 0;
        for i in 0..4 {
            let a = if i & 1 == 0 {
                left >> (i + 1)
            } else {
                v >> (i - 1)
            };
            let b = if i & 2 == 0 {
                above >> (i + 2)
            } else {
                v >> (i - 2)
            };
            let near = usize::from(a & 1 == 0) + 2 * usize::from(b & 1 == 0);
            v |= u8::from(self.0.bit(73 + near)) << i;
        }
        let near = |n: u8| usize::from(left >> 4 >= n) + 2 * usize::from(above >> 4 >= n);
        if self.0.bit(77 + near(1)) {
            v |= 16 << u8::from(self.0.bit(81 + near(2)));
        }
        Some(v)
    }

    fn quantizer(&mut self, changed: bool) -> i32 {
        if !self.0.bit(60 + usize::from(changed)) {
            return 0;
        }
        let (mut v, mut context) = (1, 62);
        while v < 104 && self.0.bit(context) {
            v += 1;
            context = 63;
        }
        if v & 1 == 1 { (v + 1) >> 1 } else { -(v >> 1) }
    }

    fn block(&mut self, kind: Block, left: u8, above: u8, out: &mut Levels) -> Result<()> {
        let near = usize::from(left > 0) + 2 * usize::from(above > 0);
        out.n = 0;
        // One of 8 × 8 has coefficients if it is here at all.
        if kind == Block::Eight || self.0.bit(85 + 4 * kind as usize + near) {
            self.0.block(kind, out);
        }
        Ok(())
    }

    fn raw(&mut self) -> Result<&[u8]> {
        let bytes = self.0.bytes().get(..RAW);
        let bytes = bytes.ok_or(Error::Damaged("the data end too soon"))?;
        self.0.restart(RAW);
        Ok(bytes)
    }

    fn check(&self) -> Result<()> {
        self.0.check()
    }
}
