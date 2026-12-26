//! Bits of a byte string, the most significant first.

/// Reads fields of up to 57 bits; `None` past the end.
pub(crate) struct Bits<'a> {
    data: &'a [u8],
    /// The byte that comes into the cache next.
    next: usize,
    /// The next bits, from the top; those below the `have` first are zeros.
    cache: u64,
    have: u32,
}

impl<'a> Bits<'a> {
    /// From byte `at` of `data` on.
    pub fn new(data: &'a [u8], at: usize) -> Bits<'a> {
        Bits {
            data,
            next: at,
            cache: 0,
            have: 0,
        }
    }

    fn fill(&mut self) {
        while self.have <= 56
            && let Some(&b) = self.data.get(self.next)
        {
            self.cache |= (b as u64) << (56 - self.have);
            self.have += 8;
            self.next += 1;
        }
    }

    #[inline]
    pub fn get(&mut self, n: u32) -> Option<u64> {
        if n == 0 {
            return Some(0);
        }
        if self.have < n {
            self.fill();
            if self.have < n {
                return None;
            }
        }
        let v = self.cache >> (64 - n);
        self.cache <<= n;
        self.have -= n;
        Some(v)
    }

    /// The same as a number in two's complement.
    #[inline]
    pub fn signed(&mut self, n: u32) -> Option<i64> {
        let v = self.get(n)?;
        Some((v << (64 - n)) as i64 >> (64 - n))
    }

    /// How many zeros come before the next one, which is taken too.
    #[inline]
    pub fn unary(&mut self) -> Option<u32> {
        let mut zeros = 0;
        loop {
            if self.have == 0 {
                self.fill();
                if self.have == 0 {
                    return None;
                }
            }
            let z = self.cache.leading_zeros().min(self.have);
            zeros += z;
            // Two steps: 64 at once would be too far.
            self.cache = self.cache << (z / 2) << (z - z / 2);
            self.have -= z;
            if self.have > 0 {
                self.cache <<= 1;
                self.have -= 1;
                return Some(zeros);
            }
        }
    }

    /// The first whole byte that nothing was read of.
    pub fn end(&self) -> usize {
        self.next - self.have as usize / 8
    }
}
