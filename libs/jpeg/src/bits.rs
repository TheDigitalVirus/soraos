//! Entropy-coded data: bits, most significant first, with `0xff` bytes stuffed by a zero, and
//! Huffman codes.

use crate::Error;

/// Reads the bits of a scan. A marker ends the data: from there on zeros are given out and
/// [`Bits::check`] tells that they were used.
pub(crate) struct Bits<'a> {
    data: &'a [u8],
    /// The next byte to load: at a marker once one was met.
    at: usize,
    /// The bits loaded, the next one on top.
    acc: u64,
    /// How many of them are valid, the made-up ones included.
    n: u32,
    /// Bits made up after the end of the data (the last ones loaded).
    made: u32,
}

impl<'a> Bits<'a> {
    pub(crate) fn new(data: &'a [u8], at: usize) -> Bits<'a> {
        Bits {
            data,
            at,
            acc: 0,
            n: 0,
            made: 0,
        }
    }

    /// At least 32 bits loaded.
    #[inline(always)]
    pub(crate) fn fill(&mut self) {
        if self.n < 32 {
            self.load();
        }
    }

    fn load(&mut self) {
        // Four bytes at once when none is 0xff.
        if let Some(b) = self.data.get(self.at..self.at + 4) {
            let w = u32::from_be_bytes([b[0], b[1], b[2], b[3]]);
            let inv = !w;
            if inv.wrapping_sub(0x0101_0101) & !inv & 0x8080_8080 == 0 && self.made == 0 {
                self.acc |= (w as u64) << (32 - self.n);
                self.n += 32;
                self.at += 4;
                return;
            }
        }
        while self.n <= 56 {
            let mut byte = 0;
            if self.made == 0 {
                match self.data.get(self.at) {
                    Some(0xff) => {
                        if self.data.get(self.at + 1) == Some(&0) {
                            byte = 0xff;
                            self.at += 2;
                        } else {
                            // A marker, or the end of the file.
                            self.made = 8;
                        }
                    }
                    Some(&b) => {
                        byte = b;
                        self.at += 1;
                    }
                    None => self.made = 8,
                }
            } else {
                self.made += 8;
            }
            self.acc |= (byte as u64) << (56 - self.n);
            self.n += 8;
        }
    }

    /// The next `n` bits (1..=32, loaded by [`Bits::fill`]) without taking them.
    #[inline(always)]
    pub(crate) fn peek(&self, n: u32) -> u32 {
        (self.acc >> (64 - n)) as u32
    }

    #[inline(always)]
    pub(crate) fn skip(&mut self, n: u32) {
        self.acc <<= n;
        self.n -= n;
    }

    /// One bit.
    #[inline(always)]
    pub(crate) fn bit(&mut self) -> bool {
        self.fill();
        let b = self.acc >> 63 != 0;
        self.skip(1);
        b
    }

    /// `n` bits (0..=16) as a number.
    #[inline(always)]
    pub(crate) fn number(&mut self, n: u32) -> u32 {
        if n == 0 {
            return 0;
        }
        self.fill();
        let v = self.peek(n);
        self.skip(n);
        v
    }

    /// `n` bits (0..=16) as JPEG stores signed values: a first bit of 0 means negative.
    #[inline(always)]
    pub(crate) fn signed(&mut self, n: u32) -> i32 {
        if n == 0 {
            return 0;
        }
        let v = self.number(n) as i32;
        if v < 1 << (n - 1) {
            v - (1 << n) + 1
        } else {
            v
        }
    }

    /// An error if bits after the end of the data were used.
    #[inline(always)]
    pub(crate) fn check(&self) -> Result<(), Error> {
        if self.n < self.made {
            Err(self.ended())
        } else {
            Ok(())
        }
    }

    #[cold]
    fn ended(&self) -> Error {
        if self.at >= self.data.len() || self.at + 1 >= self.data.len() {
            Error::Truncated
        } else {
            Error::Invalid("the picture data ends early")
        }
    }

    /// Goes past the restart marker number `n` (0..=7), dropping the bits left before it.
    pub(crate) fn restart(&mut self, n: u8) -> Result<(), Error> {
        self.check()?;
        // What is left of the last byte, and nothing else, may come before the marker.
        if self.n - self.made >= 8 {
            return Err(Error::Invalid("restart marker"));
        }
        let mut at = self.at;
        while self.data.get(at) == Some(&0xff) && self.data.get(at + 1) == Some(&0xff) {
            at += 1;
        }
        match (self.data.get(at), self.data.get(at + 1)) {
            (Some(0xff), Some(&m)) if m == 0xd0 + n => {}
            (None, _) | (Some(0xff), None) => return Err(Error::Truncated),
            _ => return Err(Error::Invalid("restart marker")),
        }
        *self = Bits::new(self.data, at + 2);
        Ok(())
    }

    /// Where the next marker is to be looked for.
    pub(crate) fn position(&self) -> usize {
        self.at
    }
}

/// Codes up to this long are found in one step.
const FAST: u32 = 9;

/// A table of Huffman codes.
pub(crate) struct Huffman {
    /// By the next [`FAST`] bits: `length << 8 | value`, 0 for longer codes.
    fast: [u16; 1 << FAST],
    /// By the next [`FAST`] bits, for a code and the small number after it that both fit in
    /// them: `number << 8 | zeros before it << 4 | bits in all`, 0 if they do not.
    small: [i16; 1 << FAST],
    /// By length: the first code that is longer, aligned to 16 bits.
    limit: [u32; 18],
    /// By length: what to add to a code to get its place in `values`.
    base: [i32; 17],
    values: [u8; 256],
}

impl Huffman {
    /// From the number of codes of each length and their values; `None` if they do not fit.
    pub(crate) fn new(counts: &[u8; 16], values: &[u8]) -> Option<Huffman> {
        let mut t = Huffman {
            fast: [0; 1 << FAST],
            small: [0; 1 << FAST],
            limit: [0; 18],
            base: [0; 17],
            values: [0; 256],
        };
        t.values.get_mut(..values.len())?.copy_from_slice(values);
        let (mut code, mut k) = (0u32, 0usize);
        for len in 1..=16u32 {
            t.base[len as usize] = k as i32 - code as i32;
            for _ in 0..counts[len as usize - 1] {
                if code >= 1 << len {
                    return None;
                }
                if len <= FAST {
                    let first = (code << (FAST - len)) as usize;
                    t.fast[first..first + (1 << (FAST - len))]
                        .fill((len as u16) << 8 | *values.get(k)? as u16);
                }
                code += 1;
                k += 1;
            }
            t.limit[len as usize] = code << (16 - len);
            code <<= 1;
        }
        t.limit[17] = u32::MAX;
        for i in 0..1usize << FAST {
            let e = t.fast[i];
            let (len, value) = (e >> 8, e & 255);
            let (run, size) = (value >> 4, value & 15);
            if e != 0 && size != 0 && len + size <= FAST as u16 {
                let bits = i as i32 >> (FAST as u16 - len - size) & ((1 << size) - 1);
                let v = if bits < 1 << (size - 1) {
                    bits - (1 << size) + 1
                } else {
                    bits
                };
                if (-128..=127).contains(&v) {
                    t.small[i] = (v << 8) as i16 | (run << 4 | (len + size)) as i16;
                }
            }
        }
        Some(t)
    }

    /// The next code's value.
    #[inline(always)]
    pub(crate) fn decode(&self, b: &mut Bits<'_>) -> Result<u8, Error> {
        b.fill();
        let e = self.fast[b.peek(FAST) as usize];
        if e != 0 {
            b.skip((e >> 8) as u32);
            return Ok(e as u8);
        }
        self.long(b)
    }

    #[inline(never)]
    fn long(&self, b: &mut Bits<'_>) -> Result<u8, Error> {
        let next = b.peek(16);
        let mut len = 1;
        while next >= self.limit[len] {
            len += 1;
        }
        if len > 16 {
            b.check()?;
            return Err(Error::Invalid("Huffman code"));
        }
        b.skip(len as u32);
        let at = (next >> (16 - len)) as i32 + self.base[len];
        Ok(self.values[(at & 255) as usize])
    }

    /// The next AC code with its number, if both are short: `(zeros before, number)`.
    #[inline(always)]
    pub(crate) fn small(&self, b: &mut Bits<'_>) -> Option<(usize, i16)> {
        b.fill();
        let e = self.small[b.peek(FAST) as usize];
        if e == 0 {
            return None;
        }
        b.skip((e & 15) as u32);
        Some(((e >> 4 & 15) as usize, e >> 8))
    }
}
