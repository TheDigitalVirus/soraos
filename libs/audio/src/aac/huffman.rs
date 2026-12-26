//! Huffman codes as trees, a bit at a time: the longest has 19 bits, and a frame a few hundred
//! codes.

use alloc::vec;
use alloc::vec::Vec;

use super::bits::Bits;
use crate::{Error, Result};

pub struct Book {
    /// For a bit of 0 and of 1: another node, a symbol (`-(it + 1)`) or nothing (0; the first
    /// node follows no other).
    nodes: Vec<[i16; 2]>,
}

impl Book {
    /// Symbol `i` is `codes[i]`, of `lens[i]` bits.
    pub fn new(codes: impl Iterator<Item = u32>, lens: &[u8]) -> Book {
        let mut nodes = vec![[0i16; 2]];
        for (symbol, (code, &len)) in codes.zip(lens).enumerate() {
            let mut at = 0;
            for k in (0..len).rev() {
                let bit = (code >> k & 1) as usize;
                if k == 0 {
                    nodes[at][bit] = -(symbol as i16 + 1);
                } else {
                    if nodes[at][bit] <= 0 {
                        nodes[at][bit] = nodes.len() as i16;
                        nodes.push([0; 2]);
                    }
                    at = nodes[at][bit] as usize;
                }
            }
        }
        Book { nodes }
    }

    /// The next symbol.
    #[inline]
    pub fn read(&self, b: &mut Bits) -> Result<i32> {
        let mut at = 0;
        loop {
            match self.nodes[at][b.bit()? as usize] {
                0 => return Err(Error::Damaged("no such code")),
                n if n < 0 => return Ok(-(n as i32) - 1),
                n => at = n as usize,
            }
        }
    }
}
