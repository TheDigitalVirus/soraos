//! Bits of one frame, the most significant first; past the end there is an error.

use crate::{Error, Result};

pub struct Bits<'a> {
    data: &'a [u8],
    /// In bits.
    at: usize,
}

const END: Error = Error::Damaged("a frame that ends too soon");

impl<'a> Bits<'a> {
    pub fn new(data: &'a [u8]) -> Bits<'a> {
        Bits { data, at: 0 }
    }

    pub fn left(&self) -> usize {
        (self.data.len() * 8).saturating_sub(self.at)
    }

    #[inline]
    pub fn bit(&mut self) -> Result<bool> {
        let byte = *self.data.get(self.at / 8).ok_or(END)?;
        let bit = byte >> (7 - self.at % 8) & 1 == 1;
        self.at += 1;
        Ok(bit)
    }

    /// Up to 24 bits.
    pub fn read(&mut self, n: usize) -> Result<u32> {
        if n > self.left() {
            return Err(END);
        }
        let byte = |k| self.data.get(self.at / 8 + k).copied().unwrap_or(0) as u32;
        let word = (byte(0) << 24 | byte(1) << 16 | byte(2) << 8 | byte(3)) << (self.at % 8);
        self.at += n;
        Ok(if n == 0 { 0 } else { word >> (32 - n) })
    }

    pub fn skip(&mut self, n: usize) -> Result<()> {
        if n > self.left() {
            return Err(END);
        }
        self.at += n;
        Ok(())
    }

    pub fn align(&mut self) {
        self.at = self.at.next_multiple_of(8);
    }
}
