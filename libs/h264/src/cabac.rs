//! The arithmetic decoder (clause 9.3): each bit costs less the better it was foreseen.

use crate::cavlc::Levels;
use crate::tables::{CONTEXTS, NEXT_LPS, RANGE_LPS};
use crate::{Error, Result};

/// Contexts: twice how sure one is, and the value it foresees.
pub type Contexts = [u8; 460];

/// For each such state: what follows it if it was right.
const fn next_right() -> [u8; 128] {
    let mut out = [0; 128];
    let mut s = 0;
    while s < 128 {
        out[s] = if s < 124 { s as u8 + 2 } else { s as u8 };
        s += 1;
    }
    out
}

/// And if it was wrong: at 0 it foresees the other value from then on.
const fn next_wrong() -> [u8; 128] {
    let mut out = [0; 128];
    let mut s = 0;
    while s < 128 {
        let value = s as u8 & 1;
        out[s] = NEXT_LPS[s >> 1] << 1 | if s < 2 { 1 - value } else { value };
        s += 1;
    }
    out
}

static RIGHT: [u8; 128] = next_right();
static WRONG: [u8; 128] = next_wrong();

pub fn contexts(init: usize, qp: i32) -> Contexts {
    let mut out = [0; 460];
    for (s, &(m, n)) in out.iter_mut().zip(&CONTEXTS[init & 3]) {
        let v = ((i32::from(m) * qp.clamp(0, 51)) >> 4) + i32::from(n);
        let v = v.clamp(1, 126);
        *s = if v <= 63 {
            (63 - v) << 1
        } else {
            (v - 64) << 1 | 1
        } as u8;
    }
    out
}

pub struct Cabac<'a> {
    data: &'a [u8],
    /// The next byte.
    at: usize,
    /// Between 256 and 510.
    range: u32,
    /// Where in the range, with `more` bits below that were read ahead.
    value: u64,
    more: i32,
    pub contexts: Contexts,
}

impl<'a> Cabac<'a> {
    /// `data`: from the start of a byte on.
    pub fn new(data: &'a [u8], contexts: Contexts) -> Cabac<'a> {
        let mut c = Cabac {
            data,
            at: 0,
            range: 510,
            value: 0,
            more: -9,
            contexts,
        };
        c.fill();
        c
    }

    /// Reads ahead. Past the end there are zeros.
    #[inline]
    fn fill(&mut self) {
        let n = ((56 - self.more) >> 3) as usize - 1;
        let mut word = [0; 8];
        match self.data.get(self.at..self.at + 8) {
            Some(b) => word.copy_from_slice(b),
            None => {
                let left = self.data.get(self.at..).unwrap_or(&[]);
                word[..left.len()].copy_from_slice(left);
            }
        }
        let bits = 8 * n as u32;
        self.value = self.value << bits | u64::from_be_bytes(word) >> (64 - bits);
        self.at += n;
        self.more += bits as i32;
    }

    #[inline]
    pub fn bit(&mut self, context: usize) -> bool {
        if self.more < 8 {
            self.fill();
        }
        let state = self.contexts[context] as usize & 127;
        let less = u32::from(RANGE_LPS[state >> 1][self.range as usize >> 6 & 3]);
        self.range -= less;
        let limit = u64::from(self.range) << self.more;
        if self.value < limit {
            self.contexts[context] = RIGHT[state];
            let short = u32::from(self.range < 256);
            self.range <<= short;
            self.more -= short as i32;
            state & 1 == 1
        } else {
            self.value -= limit;
            self.contexts[context] = WRONG[state];
            let shift = less.leading_zeros() - 23;
            self.range = less << shift;
            self.more -= shift as i32;
            state & 1 == 0
        }
    }

    /// One that is as often 0 as 1.
    #[inline]
    pub fn even(&mut self) -> bool {
        if self.more < 8 {
            self.fill();
        }
        self.more -= 1;
        let limit = u64::from(self.range) << self.more;
        let bit = self.value >= limit;
        if bit {
            self.value -= limit;
        }
        bit
    }

    /// Whether this is the end of something.
    pub fn ends(&mut self) -> bool {
        if self.more < 8 {
            self.fill();
        }
        self.range -= 2;
        if self.value >= u64::from(self.range) << self.more {
            return true;
        }
        if self.range < 256 {
            self.range <<= 1;
            self.more -= 1;
        }
        false
    }

    /// After [`Cabac::ends`]: the bytes that follow, as they are.
    pub fn bytes(&self) -> &'a [u8] {
        // The bits read so far are 9 for the value and those it was moved by.
        let bits = (8 * self.at).saturating_sub(self.more.max(0) as usize);
        self.data.get(bits.div_ceil(8)..).unwrap_or(&[])
    }

    /// Goes on after `n` of those bytes.
    pub fn restart(&mut self, n: usize) {
        let data = self.bytes().get(n..).unwrap_or(&[]);
        *self = Cabac::new(data, self.contexts);
    }

    /// An error if more was read than there is.
    pub fn check(&self) -> Result<()> {
        // A few more bits than there are may be looked at.
        let bits = (8 * self.at).saturating_sub(self.more.max(0) as usize);
        match bits <= 8 * self.data.len() + 16 {
            true => Ok(()),
            false => Err(Error::Damaged("the data end too soon")),
        }
    }

    /// Reads the coefficients of a block; there is at least one.
    pub fn block(&mut self, kind: Block, out: &mut Levels) {
        let k = &KINDS[kind as usize];
        out.n = 0;
        // Where they are, from the first on.
        let mut places = [0u8; 64];
        let mut n = 0;
        let last = k.size - 1;
        let mut at = 0;
        while at < last {
            let (is, end) = match kind {
                Block::Eight => (IS_8X8[at] as usize, LAST_8X8[at] as usize),
                Block::ChromaDc => (at.min(2), at.min(2)),
                _ => (at, at),
            };
            if self.bit(k.is + is) {
                places[n] = at as u8;
                n += 1;
                if self.bit(k.last + end) {
                    break;
                }
            }
            at += 1;
        }
        if at == last {
            places[n] = last as u8;
            n += 1;
        }
        // How much, from the last on.
        let (mut ones, mut larger) = (1, 0);
        let most = if kind == Block::ChromaDc { 3 } else { 4 };
        for &at in places[..n].iter().rev() {
            let first = if larger > 0 { 0 } else { ones };
            let mut v = 1;
            if self.bit(k.size_from + first) {
                let context = k.size_from + 5 + larger.min(most);
                v = 2;
                while v < 15 && self.bit(context) {
                    v += 1;
                }
                if v == 15 {
                    v += self.golomb(0);
                }
                larger += 1;
            } else {
                ones = (ones + 1).min(4);
            }
            out.push(at.into(), if self.even() { -v } else { v });
        }
    }

    /// A number in even bits: as an Exp-Golomb code of order `k`, with ones first.
    pub fn golomb(&mut self, mut k: u32) -> i32 {
        let mut v = 0;
        while k < 24 && self.even() {
            v += 1 << k;
            k += 1;
        }
        while k > 0 {
            k -= 1;
            v += i32::from(self.even()) << k;
        }
        v
    }
}

/// The kinds of blocks of coefficients.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Block {
    /// The DC coefficients of a macroblock predicted as one, and the others.
    LumaDc,
    LumaAc,
    Luma,
    ChromaDc,
    ChromaAc,
    /// Of 8 × 8.
    Eight,
}

/// Where the contexts of a kind of block start, and how many coefficients it has.
struct Kind {
    is: usize,
    last: usize,
    size_from: usize,
    size: usize,
}

const fn kind(from: usize, sizes_from: usize, size: usize) -> Kind {
    Kind {
        is: 105 + from,
        last: 166 + from,
        size_from: 227 + sizes_from,
        size,
    }
}

static KINDS: [Kind; 6] = [
    kind(0, 0, 16),
    kind(15, 10, 15),
    kind(29, 20, 16),
    kind(44, 30, 4),
    kind(47, 39, 15),
    Kind {
        is: 402,
        last: 417,
        size_from: 426,
        size: 64,
    },
];

/// The contexts for each place of a block of 8 × 8 (table 9-43, frames).
static IS_8X8: [u8; 63] = [
    0, 1, 2, 3, 4, 5, 5, 4, 4, 3, 3, 4, 4, 4, 5, 5, 4, 4, 4, 4, 3, 3, 6, 7, 7, 7, 8, 9, 10, 9, 8,
    7, 7, 6, 11, 12, 13, 11, 6, 7, 8, 9, 14, 10, 9, 8, 6, 11, 12, 13, 11, 6, 9, 14, 10, 9, 11, 12,
    13, 11, 14, 10, 12,
];
static LAST_8X8: [u8; 63] = [
    0, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2,
    3, 3, 3, 3, 3, 3, 3, 3, 4, 4, 4, 4, 4, 4, 4, 4, 5, 5, 5, 5, 6, 6, 6, 6, 7, 7, 7, 7, 8, 8, 8,
];
