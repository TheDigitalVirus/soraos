//! The bits of a NAL unit.

use alloc::vec::Vec;

use crate::{Error, Result};

/// The payload of a NAL unit without the bytes that keep start codes out of it: a 3 after two zeros.
pub fn payload(nal: &[u8], out: &mut Vec<u8>) {
    out.clear();
    out.reserve(nal.len());
    let (mut from, mut zeros) = (0, 0);
    for (i, &b) in nal.iter().enumerate() {
        match b {
            0 => zeros += 1,
            3 if zeros >= 2 => {
                out.extend_from_slice(&nal[from..i]);
                (from, zeros) = (i + 1, 0);
            }
            _ => zeros = 0,
        }
    }
    out.extend_from_slice(&nal[from..]);
}

/// Reads bits, the highest of a byte first. Past the end they are zeros, and [`Bits::check`] says
/// so: the loops over a block need not look each time.
#[derive(Clone)]
pub struct Bits<'a> {
    data: &'a [u8],
    /// In bits.
    at: usize,
    /// Where the data end: at the bit that marks it.
    end: usize,
}

impl<'a> Bits<'a> {
    pub fn new(data: &'a [u8]) -> Bits<'a> {
        // The last bit that is set is no longer of the data; there may be zeros after it.
        let last = data.iter().rposition(|&b| b != 0);
        let end = last.map_or(0, |i| 8 * i + 7 - data[i].trailing_zeros() as usize);
        Bits { data, at: 0, end }
    }

    /// The next 32 bits, without going on.
    #[inline]
    pub fn peek(&self) -> u32 {
        let (i, shift) = (self.at >> 3, self.at & 7);
        let word = match self.data.get(i..i + 8) {
            Some(b) => u64::from_be_bytes(b.try_into().unwrap_or([0; 8])),
            None => {
                let mut b = [0; 8];
                let left = self.data.get(i..).unwrap_or(&[]);
                b[..left.len()].copy_from_slice(left);
                u64::from_be_bytes(b)
            }
        };
        (word << shift >> 32) as u32
    }

    #[inline]
    pub fn skip(&mut self, n: u32) {
        self.at += n as usize;
    }

    /// `n` bits, up to 32.
    #[inline]
    pub fn u(&mut self, n: u32) -> u32 {
        if n == 0 {
            return 0;
        }
        let v = self.peek() >> (32 - n);
        self.skip(n);
        v
    }

    #[inline]
    pub fn flag(&mut self) -> bool {
        self.u(1) == 1
    }

    /// An Exp-Golomb code: as many zeros as there are bits after the one that follows them.
    #[inline]
    pub fn ue(&mut self) -> u32 {
        let zeros = self.peek().leading_zeros();
        if zeros >= 32 {
            self.skip(32); // none has so many: the data are over, or damaged
            return u32::MAX;
        }
        self.skip(zeros);
        match zeros {
            31 => {
                let high = self.u(1);
                (high << 31 | self.u(31)) - 1
            }
            z => self.u(z + 1) - 1,
        }
    }

    /// And one with a sign: 1, -1, 2, -2...
    #[inline]
    pub fn se(&mut self) -> i32 {
        let v = self.ue();
        let half = (v >> 1) as i32;
        if v & 1 == 1 {
            half.wrapping_add(1)
        } else {
            -half
        }
    }

    /// One of a value that is 0 or 1 at most: a bit, the other way round.
    #[inline]
    pub fn te(&mut self, most: u32) -> u32 {
        if most == 1 {
            u32::from(!self.flag())
        } else {
            self.ue()
        }
    }

    /// Whether there are data left.
    pub fn more(&self) -> bool {
        self.at < self.end
    }

    /// An error if more was read than there is.
    pub fn check(&self) -> Result<()> {
        match self.at <= self.end {
            true => Ok(()),
            false => Err(Error::Damaged("the data end too soon")),
        }
    }

    pub fn align(&mut self) {
        self.at = self.at.next_multiple_of(8);
    }

    /// The bytes from here on, from a byte's start.
    pub fn bytes(&self) -> &'a [u8] {
        self.data.get(self.at.div_ceil(8)..).unwrap_or(&[])
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::vec;

    #[test]
    fn the_bytes_that_keep_start_codes_out() {
        let mut out = Vec::new();
        for (nal, want) in [
            (&[1, 2, 3][..], &[1, 2, 3][..]),
            (&[0, 0, 3, 1, 0, 0, 3], &[0, 0, 1, 0, 0]),
            (&[0, 0, 3, 0, 0, 3, 0, 0, 3, 3], &[0, 0, 0, 0, 0, 0, 3]),
            (&[0, 3, 0, 0, 0, 3, 7], &[0, 3, 0, 0, 0, 7]),
            (&[], &[]),
        ] {
            payload(nal, &mut out);
            assert_eq!(out, want, "{nal:?}");
        }
    }

    #[test]
    fn codes() {
        // 1 010 011 00100 00101 00110 00111 0001000, and the bit that ends them.
        let mut b = Bits::new(&[
            0b1010_0110,
            0b0100_0010,
            0b1001_1000,
            0b1110_0010,
            0b0010_0000,
        ]);
        for v in 0..8 {
            assert!(b.more());
            assert_eq!(b.ue(), v);
        }
        assert!(!b.more() && b.check().is_ok());
        b.u(1);
        assert!(b.check().is_err());
        let mut b = Bits::new(&[
            0b1010_0110,
            0b0100_0010,
            0b1001_1000,
            0b1110_0010,
            0b0010_0000,
        ]);
        for v in [0, 1, -1, 2, -2, 3, -3, 4] {
            assert_eq!(b.se(), v);
        }
        // The longest there are: 31 zeros, and more than any code has.
        let mut b = Bits::new(&[0, 0, 0, 1, 0xff, 0xff, 0xff, 0xff]);
        assert_eq!((b.ue(), b.more()), (u32::MAX - 1, false));
        let zeros = vec![0; 20];
        let mut b = Bits::new(&zeros);
        assert_eq!((b.ue(), b.more()), (u32::MAX, false));
        assert!(b.check().is_err());
        assert_eq!((Bits::new(&[]).u(32), Bits::new(&[0xff]).u(4)), (0, 15));
    }
}
