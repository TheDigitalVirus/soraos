//! The coefficients of a block in codes of variable length (clause 9.2).

use crate::bits::Bits;
use crate::tables::{COEFF_TOKEN, TOTAL_ZEROS, TOTAL_ZEROS_DC};
use crate::{Error, Result};

const ODD: Error = Error::Damaged("the coefficients of a block");

/// The coefficients of a block that are not zero: where each is in the order of the block, and how
/// much. The last first.
pub struct Levels {
    pub n: usize,
    pub at: [u8; 64],
    pub value: [i32; 64],
}

impl Levels {
    pub const fn new() -> Levels {
        Levels {
            n: 0,
            at: [0; 64],
            value: [0; 64],
        }
    }

    /// Adds one, as large as 16 bits hold: larger ones there are only in damaged data.
    #[inline]
    pub fn push(&mut self, at: usize, value: i32) {
        let i = self.n & 63;
        (self.at[i], self.value[i]) = (at as u8, value.clamp(-0x8000, 0x7fff));
        self.n += 1;
    }

    pub fn iter(&self) -> impl Iterator<Item = (usize, i32)> + '_ {
        let n = self.n.min(64);
        self.at[..n]
            .iter()
            .map(|&a| a as usize)
            .zip(self.value[..n].iter().copied())
    }
}

/// For the zeros a code starts with and the three bits after the first 1: its length, how many
/// coefficients there are, and how many of the last are 1 or -1.
type Tokens = [[(u8, u8, u8); 8]; 16];

const fn tokens(codes: &[[(u8, u8); 4]; 17]) -> Tokens {
    let mut out = [[(0, 0, 0); 8]; 16];
    let mut total = 0;
    while total < 17 {
        let mut ones = 0;
        while ones < 4 {
            let (code, len) = codes[total][ones];
            let entry = (len, total as u8, ones as u8);
            if len > 0 && code == 0 {
                // One has no 1 at all: any number of zeros from there on is that one.
                let mut zeros = len as usize;
                while zeros < 16 {
                    out[zeros] = [entry; 8];
                    zeros += 1;
                }
            } else if len > 0 {
                let used = (8 - code.leading_zeros()) as u8;
                // The bits after the first 1, and all that may follow them.
                let after = used - 1;
                let low = (code & ((1u16 << after) - 1) as u8) << (3 - after);
                let mut more = 0;
                while more < 1 << (3 - after) {
                    out[(len - used) as usize][(low + more) as usize] = entry;
                    more += 1;
                }
            }
            ones += 1;
        }
        total += 1;
    }
    out
}

static TOKENS: [Tokens; 4] = [
    tokens(&COEFF_TOKEN[0]),
    tokens(&COEFF_TOKEN[1]),
    tokens(&COEFF_TOKEN[2]),
    tokens(&COEFF_TOKEN[3]),
];

/// For the next 9 bits: the length of the code and the zeros it stands for.
type Zeros = [(u8, u8); 512];

const fn zeros(codes: &[(u8, u8)]) -> Zeros {
    let mut out = [(0, 0); 512];
    let mut v = 0;
    while v < codes.len() {
        let (code, len) = codes[v];
        let first = (code as usize) << (9 - len);
        let mut i = 0;
        while i < 1 << (9 - len) {
            out[first + i] = (len, v as u8);
            i += 1;
        }
        v += 1;
    }
    out
}

const fn all_zeros<const N: usize>(tables: &[&[(u8, u8)]; N]) -> [Zeros; N] {
    let mut out = [[(0, 0); 512]; N];
    let mut i = 0;
    while i < N {
        out[i] = zeros(tables[i]);
        i += 1;
    }
    out
}

static ZEROS: [Zeros; 15] = all_zeros(&TOTAL_ZEROS);
static ZEROS_DC: [Zeros; 3] = all_zeros(&TOTAL_ZEROS_DC);

/// Zeros before a coefficient, for the next three bits, with up to 6 left: length, zeros.
static RUNS: [[(u8, u8); 8]; 6] = [
    [
        (1, 1),
        (1, 1),
        (1, 1),
        (1, 1),
        (1, 0),
        (1, 0),
        (1, 0),
        (1, 0),
    ],
    [
        (2, 2),
        (2, 2),
        (2, 1),
        (2, 1),
        (1, 0),
        (1, 0),
        (1, 0),
        (1, 0),
    ],
    [
        (2, 3),
        (2, 3),
        (2, 2),
        (2, 2),
        (2, 1),
        (2, 1),
        (2, 0),
        (2, 0),
    ],
    [
        (3, 4),
        (3, 3),
        (2, 2),
        (2, 2),
        (2, 1),
        (2, 1),
        (2, 0),
        (2, 0),
    ],
    [
        (3, 5),
        (3, 4),
        (3, 3),
        (3, 2),
        (2, 1),
        (2, 1),
        (2, 0),
        (2, 0),
    ],
    [
        (3, 1),
        (3, 2),
        (3, 4),
        (3, 3),
        (3, 6),
        (3, 5),
        (2, 0),
        (2, 0),
    ],
];

/// What is known of the number of coefficients of a block before reading it.
#[derive(Clone, Copy)]
pub enum Expect {
    /// Its neighbours have so many.
    About(u8),
    /// It is of the DC coefficients of a colour.
    Chroma,
}

/// Reads a block of up to `most` coefficients (4, 15 or 16).
pub fn block(b: &mut Bits, expect: Expect, most: usize, out: &mut Levels) -> Result<()> {
    out.n = 0;
    let bits = b.peek();
    let (len, total, ones) = match expect {
        Expect::About(8..) => {
            let v = bits >> 26;
            match v {
                3 => (6, 0, 0),
                v => (6, (v >> 2) as u8 + 1, (v & 3) as u8),
            }
        }
        expect => {
            let zeros = (bits | 1 << 16).leading_zeros();
            let after = (bits << zeros << 1) >> 29;
            let table = match expect {
                Expect::Chroma => 3,
                Expect::About(0 | 1) => 0,
                Expect::About(2 | 3) => 1,
                Expect::About(_) => 2,
            };
            TOKENS[table][zeros as usize & 15][after as usize]
        }
    };
    if len == 0 || total as usize > most || ones > total {
        return Err(ODD);
    }
    b.skip(len.into());
    let (total, ones) = (total as usize, ones as usize);
    if total == 0 {
        return Ok(());
    }
    let mut level = [0i32; 16];
    let signs = b.u(ones as u32);
    for (i, l) in level[..ones].iter_mut().enumerate() {
        *l = 1 - 2 * (signs >> (ones - 1 - i) & 1) as i32;
    }
    let mut suffix = u32::from(total > 10 && ones < 3);
    for (i, l) in level[..total].iter_mut().enumerate().skip(ones) {
        let prefix = b.peek().leading_zeros();
        b.skip(prefix + 1);
        // From 15 on there are ever more bits after it.
        let size = match prefix {
            14 if suffix == 0 => 4,
            0..=14 => suffix,
            15..=19 => prefix - 3,
            _ => return Err(ODD),
        };
        let mut code = ((prefix.min(15) << suffix) + b.u(size)) as i32;
        if prefix >= 15 {
            code += (1 << (prefix - 3)) - 4096;
            code += if suffix == 0 { 15 } else { 0 };
        }
        // The first after fewer than three ones is larger than one.
        if i == ones && ones < 3 {
            code += 2;
        }
        let half = (code >> 1) + 1;
        *l = if code & 1 == 0 { half } else { -half };
        suffix = suffix.max(1);
        if half > 3 << (suffix - 1) && suffix < 6 {
            suffix += 1;
        }
    }
    let mut left = 0;
    if total < most {
        let bits = (b.peek() >> 23) as usize;
        let (len, zeros) = match expect {
            Expect::Chroma => ZEROS_DC[total - 1][bits],
            _ => ZEROS[total - 1][bits],
        };
        if len == 0 {
            return Err(ODD);
        }
        b.skip(len.into());
        left = zeros as usize;
    }
    let mut at = left + total;
    if at > most {
        return Err(ODD);
    }
    for (i, &l) in level[..total].iter().enumerate() {
        at -= 1;
        out.push(at, l);
        if left > 0 && i + 1 < total {
            let bits = b.peek() >> 29;
            let (len, run) = match left {
                1..=6 => RUNS[left - 1][bits as usize],
                _ if bits > 0 => (3, 7 - bits as u8),
                _ => {
                    let zeros = b.peek().leading_zeros();
                    (zeros as u8 + 1, zeros as u8 + 4)
                }
            };
            b.skip(len.into());
            let run = run as usize;
            left = left.checked_sub(run).ok_or(ODD)?;
            at -= run;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Each code is found again, whatever comes after it; so no two of a table begin alike.
    #[test]
    fn every_code_is_found() {
        for (t, table) in COEFF_TOKEN.iter().enumerate() {
            for (total, codes) in table.iter().enumerate() {
                for (ones, &(code, len)) in codes.iter().enumerate().filter(|(_, c)| c.1 > 0) {
                    for after in [0, 1, 0x5555, 0xffff] {
                        let bits = (u32::from(code) << 16 | after) << (16 - len);
                        let zeros = (bits | 1 << 16).leading_zeros();
                        let next = bits << zeros << 1 >> 29;
                        let found = TOKENS[t][zeros as usize][next as usize];
                        assert_eq!(found, (len, total as u8, ones as u8), "{t}: {after:x}");
                    }
                }
            }
        }
        let zeros = TOTAL_ZEROS
            .iter()
            .zip(&ZEROS)
            .chain(TOTAL_ZEROS_DC.iter().zip(&ZEROS_DC));
        for (codes, table) in zeros {
            for (v, &(code, len)) in codes.iter().enumerate() {
                for after in [0, (1 << (9 - len)) - 1] {
                    assert_eq!(
                        table[usize::from(code) << (9 - len) | after],
                        (len, v as u8)
                    );
                }
            }
        }
    }
}
