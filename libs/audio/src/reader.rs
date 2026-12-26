//! A window on an [`Input`] that moves on.

use alloc::boxed::Box;
use alloc::vec::Vec;

use crate::{Error, Input, Result};

/// Read at a time.
const CHUNK: usize = 64 << 10;

pub(crate) struct Reader {
    input: Box<dyn Input>,
    /// What was read and not skipped yet starts at byte `from` of `kept`, which is byte `at` of
    /// the input.
    kept: Vec<u8>,
    from: usize,
    at: u64,
}

impl Reader {
    pub fn new(input: Box<dyn Input>) -> Reader {
        Reader {
            input,
            kept: Vec::new(),
            from: 0,
            at: 0,
        }
    }

    /// The next `n` bytes, fewer only at the end.
    pub fn peek(&mut self, n: usize) -> Result<&[u8]> {
        while self.kept.len() - self.from < n {
            if self.from > 0 {
                self.kept.drain(..self.from);
                self.from = 0;
            }
            let have = self.kept.len();
            // A part at a time: a damaged file may say that something has gigabytes.
            self.kept.resize(have + CHUNK, 0);
            let got = self
                .input
                .read_at(self.at + have as u64, &mut self.kept[have..]);
            self.kept.truncate(have + got.unwrap_or(0));
            if got? == 0 {
                break;
            }
        }
        let rest = &self.kept[self.from..];
        Ok(&rest[..rest.len().min(n)])
    }

    /// Goes on after the next `n` bytes, which were seen.
    pub fn skip(&mut self, n: usize) {
        let n = n.min(self.kept.len() - self.from);
        self.from += n;
        self.at += n as u64;
    }

    pub fn position(&self) -> u64 {
        self.at
    }

    pub fn go_to(&mut self, at: u64) {
        match at.checked_sub(self.at) {
            Some(n) if n <= (self.kept.len() - self.from) as u64 => self.skip(n as usize),
            _ => {
                self.kept.clear();
                (self.from, self.at) = (0, at);
            }
        }
    }

    /// Where the input ends.
    pub fn end(&mut self) -> Result<u64> {
        let mut there = |at: u64| Ok(self.input.read_at(at, &mut [0])? > 0);
        let (mut low, mut high) = (0u64, 1u64);
        // Byte `low - 1` is there, byte `high` is not.
        while there(high)? {
            (low, high) = (high + 1, high.checked_mul(2).ok_or(Error::Read)?);
        }
        while low < high {
            let middle = low + (high - low) / 2;
            if there(middle)? {
                low = middle + 1;
            } else {
                high = middle;
            }
        }
        Ok(low)
    }

    /// Reads at byte `at`, wherever the window is.
    pub fn read_some(&mut self, at: u64, buf: &mut [u8]) -> Result<usize> {
        self.input.read_at(at, buf)
    }

    /// Fills `buf` from byte `at`, wherever the window is.
    pub fn read_exact(&mut self, mut at: u64, mut buf: &mut [u8]) -> Result<()> {
        while !buf.is_empty() {
            match self.input.read_at(at, buf)? {
                0 => return Err(Error::Damaged("a file that ends too soon")),
                n => {
                    buf = &mut buf[n..];
                    at += n as u64;
                }
            }
        }
        Ok(())
    }
}
