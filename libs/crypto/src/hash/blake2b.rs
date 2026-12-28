//! BLAKE2b (RFC 7693) without a key, digests of 1 to 64 bytes: the hash inside Argon2
//! ([`crate::kdf::argon2`]). Constant time: only additions, rotations and XOR, and the lengths
//! are public. The digest length is part of the state, so this is not one of the fixed-size
//! [`Hash`](super::Hash)es.

use crate::zeroize::Zeroize;

const BLOCK_LEN: usize = 128;

const IV: [u64; 8] = [
    0x6a09e667f3bcc908,
    0xbb67ae8584caa73b,
    0x3c6ef372fe94f82b,
    0xa54ff53a5f1d36f1,
    0x510e527fade682d1,
    0x9b05688c2b3e6c1f,
    0x1f83d9abfb41bd6b,
    0x5be0cd19137e2179,
];

/// The message schedule; rounds 10 and 11 use the first two lines again.
const SIGMA: [[u8; 16]; 10] = [
    [0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15],
    [14, 10, 4, 8, 9, 15, 13, 6, 1, 12, 0, 2, 11, 7, 5, 3],
    [11, 8, 12, 0, 5, 2, 15, 13, 10, 14, 3, 6, 7, 1, 9, 4],
    [7, 9, 3, 1, 13, 12, 11, 14, 2, 6, 5, 10, 4, 0, 15, 8],
    [9, 0, 5, 7, 2, 4, 10, 15, 14, 1, 11, 12, 6, 8, 3, 13],
    [2, 12, 6, 10, 0, 11, 8, 3, 4, 13, 7, 5, 15, 14, 1, 9],
    [12, 5, 1, 15, 14, 13, 4, 10, 0, 7, 6, 3, 9, 2, 8, 11],
    [13, 11, 7, 14, 12, 1, 3, 9, 5, 0, 15, 4, 8, 6, 2, 10],
    [6, 15, 14, 9, 11, 3, 0, 8, 12, 2, 13, 7, 1, 4, 10, 5],
    [10, 2, 8, 4, 7, 6, 1, 5, 15, 11, 9, 14, 3, 12, 13, 0],
];

/// A streaming BLAKE2b, erased when dropped.
pub struct Blake2b {
    h: [u64; 8],
    buf: [u8; BLOCK_LEN],
    /// Bytes in `buf`. A full buffer waits: the last block is compressed differently.
    len: usize,
    /// Bytes compressed so far.
    done: u128,
    out_len: usize,
}

impl Blake2b {
    pub const MAX_LEN: usize = 64;

    /// For a digest of `out_len` bytes.
    ///
    /// # Panics
    /// If `out_len` is 0 or above 64.
    pub fn new(out_len: usize) -> Blake2b {
        assert!((1..=Self::MAX_LEN).contains(&out_len), "digest length");
        let mut h = IV;
        h[0] ^= 0x0101_0000 ^ out_len as u64;
        Blake2b {
            h,
            buf: [0; BLOCK_LEN],
            len: 0,
            done: 0,
            out_len,
        }
    }

    pub fn update(&mut self, mut data: &[u8]) {
        while !data.is_empty() {
            if self.len == BLOCK_LEN {
                self.done += BLOCK_LEN as u128;
                self.compress(false);
                self.len = 0;
            }
            let n = (BLOCK_LEN - self.len).min(data.len());
            self.buf[self.len..self.len + n].copy_from_slice(&data[..n]);
            self.len += n;
            data = &data[n..];
        }
    }

    /// # Panics
    /// If `out` is not as long as was said to [`new`](Self::new).
    pub fn finalize_into(mut self, out: &mut [u8]) {
        assert_eq!(out.len(), self.out_len, "digest length");
        self.done += self.len as u128;
        self.buf[self.len..].fill(0);
        self.compress(true);
        for (o, h) in out.chunks_mut(8).zip(&self.h) {
            o.copy_from_slice(&h.to_le_bytes()[..o.len()]);
        }
    }

    /// The digest of `parts` one after the other, as long as `out`.
    pub fn digest(parts: &[&[u8]], out: &mut [u8]) {
        let mut h = Blake2b::new(out.len());
        for p in parts {
            h.update(p);
        }
        h.finalize_into(out);
    }

    fn compress(&mut self, last: bool) {
        let mut m = [0u64; 16];
        for (w, b) in m.iter_mut().zip(self.buf.as_chunks::<8>().0) {
            *w = u64::from_le_bytes(*b);
        }
        let mut v = [0u64; 16];
        v[..8].copy_from_slice(&self.h);
        v[8..].copy_from_slice(&IV);
        v[12] ^= self.done as u64;
        v[13] ^= (self.done >> 64) as u64;
        if last {
            v[14] = !v[14];
        }
        for round in 0..12 {
            let s = &SIGMA[round % 10];
            let mut g = |i: usize, a: usize, b: usize, c: usize, d: usize| {
                let (x, y) = (m[s[2 * i] as usize], m[s[2 * i + 1] as usize]);
                v[a] = v[a].wrapping_add(v[b]).wrapping_add(x);
                v[d] = (v[d] ^ v[a]).rotate_right(32);
                v[c] = v[c].wrapping_add(v[d]);
                v[b] = (v[b] ^ v[c]).rotate_right(24);
                v[a] = v[a].wrapping_add(v[b]).wrapping_add(y);
                v[d] = (v[d] ^ v[a]).rotate_right(16);
                v[c] = v[c].wrapping_add(v[d]);
                v[b] = (v[b] ^ v[c]).rotate_right(63);
            };
            g(0, 0, 4, 8, 12);
            g(1, 1, 5, 9, 13);
            g(2, 2, 6, 10, 14);
            g(3, 3, 7, 11, 15);
            g(4, 0, 5, 10, 15);
            g(5, 1, 6, 11, 12);
            g(6, 2, 7, 8, 13);
            g(7, 3, 4, 9, 14);
        }
        for i in 0..8 {
            self.h[i] ^= v[i] ^ v[i + 8];
        }
        m.zeroize();
        v.zeroize();
    }
}

impl Drop for Blake2b {
    fn drop(&mut self) {
        self.h.zeroize();
        self.buf.zeroize();
    }
}
