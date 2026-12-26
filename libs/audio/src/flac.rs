//! FLAC (RFC 9639): lossless, 4 to 32 bits per sample, up to 8 channels. Every frame's checksums
//! are checked, and a damaged frame is passed over.

use alloc::vec::Vec;

use crate::bits::Bits;
use crate::place::Cut;
use crate::{Error, Reader, Result, Sound};

pub(crate) struct Flac {
    rate: u32,
    channels: usize,
    bits: u32,
    /// Samples of each channel; 0: not said.
    total: u64,
    /// Samples of each channel in a frame, if all have as many.
    block: u64,
    /// The most bytes that a frame can have.
    longest: usize,
    /// Where the first one is.
    start: u64,
    cut: Cut,
    /// The block being decoded, by channel.
    samples: [Vec<i64>; 8],
}

/// What a frame's header says.
struct Head {
    /// Bytes of the header, its checksum included.
    len: usize,
    /// Samples of each channel, and which the first of them is.
    block: usize,
    first: u64,
    /// 0: each channel by itself; 1: left and difference; 2: difference and right; 3: middle and
    /// difference.
    stereo: u8,
    bits: u32,
}

/// Reads the metadata from byte `at`, where the signature is; the reader is left at the first
/// frame.
pub(crate) fn open(r: &mut Reader, mut at: u64) -> Result<Flac> {
    const DESCRIPTION: Error = Error::Damaged("the description of a FLAC file");
    at += 4;
    let mut flac = None;
    loop {
        let mut head = [0u8; 4];
        r.read_exact(at, &mut head)?;
        at += 4;
        let len = u32::from_be_bytes([0, head[1], head[2], head[3]]) as u64;
        if head[0] & 0x7f == 0 && flac.is_none() {
            let mut b = [0u8; 18];
            r.read_exact(at, &mut b)?;
            let n = b[10..].iter().fold(0u64, |n, &b| n << 8 | b as u64);
            let block = u16::from_be_bytes([b[2], b[3]]) as usize;
            let (channels, bits) = ((n >> 41 & 7) as usize + 1, (n >> 36 & 31) as u32 + 1);
            let total = n & ((1 << 36) - 1);
            flac = Some(Flac {
                rate: (n >> 44) as u32,
                channels,
                bits,
                total,
                block: block as u64,
                start: 0,
                cut: Cut::new(0, (total > 0).then_some(total)),
                // Stored as they are, one of two with a bit more; the header, the kinds.
                longest: block * channels * (bits as usize + 1) / 8 + 64,
                samples: Default::default(),
            });
            if block < 16 {
                return Err(DESCRIPTION);
            }
        }
        at += len;
        if head[0] & 0x80 != 0 {
            break;
        }
    }
    let flac = flac.filter(|f| f.rate > 0 && f.bits >= 4);
    let mut flac = flac.ok_or(DESCRIPTION)?;
    flac.start = at;
    r.go_to(at);
    Ok(flac)
}

impl Flac {
    pub(crate) fn sound(&self) -> Sound {
        Sound {
            format: "FLAC",
            rate: self.rate,
            channels: self.channels as u8,
            frames: (self.total > 0).then_some(self.total),
        }
    }

    /// Goes to the frame that has `to`, or to one shortly before it.
    pub(crate) fn seek(&mut self, r: &mut Reader, to: u64) -> Result<()> {
        let to = self.cut.go(to);
        // The next header says where it is, but not that this is the end.
        self.cut.at = to;
        // Halves the part of the file that it is in until that is a second or so of sound.
        let (mut low, mut high) = (self.start, r.end()?);
        while high.saturating_sub(low) > 128 << 10 {
            let middle = low + (high - low) / 2;
            r.go_to(middle);
            match self.find(r, high)? {
                Some(h) if h.first <= to => low = r.position(),
                _ => high = middle,
            }
        }
        r.go_to(low);
        Ok(())
    }

    /// Goes on to the next header before byte `end`.
    fn find(&self, r: &mut Reader, end: u64) -> Result<Option<Head>> {
        while r.position() < end {
            let b = r.peek(16 << 10)?;
            let last = b.len().saturating_sub(16);
            if last == 0 {
                break;
            }
            let hit = (0..last).find_map(|i| self.head(&b[i..]).map(|h| (i, h)));
            r.skip(hit.as_ref().map_or(last, |hit| hit.0));
            if let Some((_, h)) = hit {
                return Ok(Some(h));
            }
        }
        Ok(None)
    }

    /// Appends the next block to `out`; false at the end.
    pub(crate) fn next(&mut self, r: &mut Reader, out: &mut Vec<[f32; 2]>) -> Result<bool> {
        if self.cut.left() == 0 {
            return Ok(false);
        }
        // A compressed frame is shorter; the rest is read only if one is not.
        let mut want = self.longest.min(16 << 10);
        loop {
            let b = r.peek(want)?;
            if b.len() < 11 {
                return Ok(false);
            }
            let Some(h) = self.head(b) else {
                // Damage, or something after the music: on to what may be the next one.
                let next = b[1..].iter().position(|&b| b == 0xff);
                let next = next.map_or(b.len(), |i| i + 1);
                r.skip(next);
                continue;
            };
            let all = b.len() < want || want == self.longest;
            if let Some(len) = self.frame(b, &h) {
                r.skip(len);
                let scale = 1.0 / (1u64 << (h.bits - 1)) as f32;
                let s = &self.samples;
                let frame = |i: usize| crate::two(self.channels, |c| s[c][i] as f32 * scale);
                let old = out.len();
                out.extend((0..h.block).map(frame));
                self.cut.at = h.first;
                self.cut.trim(out, old);
                return Ok(true);
            }
            if all {
                r.skip(1);
                want = self.longest.min(16 << 10);
            } else {
                want = (want * 4).min(self.longest);
            }
        }
    }

    /// The header at the start of `b`, if there is one of this file.
    fn head(&self, b: &[u8]) -> Option<Head> {
        // 14 bits that mark it, a zero, and whether the blocks differ in size.
        if b[0] != 0xff || b[1] & 0xfe != 0xf8 || b[3] & 1 != 0 {
            return None;
        }
        // Then, after four bytes, the number of the frame or of its first sample, written as
        // UTF-8 writes one.
        let number = match b[4].leading_ones() as usize {
            0 => 1,
            n @ 2..=7 => n,
            _ => return None,
        };
        let mut at = 4 + number;
        let first = b.get(4..at)?.iter().skip(1).fold(
            // A single byte has 7 bits, the first of several as many as are left after a zero.
            b[4] as u64 & if number == 1 { 0x7f } else { 0x7f >> number },
            |n, &b| n << 6 | b as u64 & 0x3f,
        );
        let first = if b[1] & 1 == 1 {
            first
        } else {
            first * self.block
        };
        let mut next = |n: usize| {
            let v = b.get(at..at + n)?;
            at += n;
            Some(v.iter().fold(0, |v, &b| v << 8 | b as u32))
        };
        let block = match b[2] >> 4 {
            0 => return None,
            1 => 192,
            n @ 2..=5 => 576 << (n - 2),
            6 => next(1)? as usize + 1,
            7 => next(2)? as usize + 1,
            n => 256 << (n - 8),
        };
        let rate = match b[2] & 15 {
            0 => self.rate,
            1 => 88_200,
            2 => 176_400,
            3 => 192_000,
            4 => 8_000,
            5 => 16_000,
            6 => 22_050,
            7 => 24_000,
            8 => 32_000,
            9 => 44_100,
            10 => 48_000,
            11 => 96_000,
            12 => next(1)? * 1000,
            13 => next(2)?,
            14 => next(2)? * 10,
            _ => return None,
        };
        let (channels, stereo) = match b[3] >> 4 {
            n @ 0..=7 => (n as usize + 1, 0),
            n @ 8..=10 => (2, n - 7),
            _ => return None,
        };
        let bits = match b[3] >> 1 & 7 {
            0 => self.bits,
            1 => 8,
            2 => 12,
            4 => 16,
            5 => 20,
            6 => 24,
            7 => 32,
            _ => return None,
        };
        let sum = b.get(..at)?.iter().fold(0, |c, &b| crc8(c ^ b));
        let right = *b.get(at)? == sum && (rate, channels) == (self.rate, self.channels);
        right.then_some(Head {
            len: at + 1,
            block,
            first,
            stereo,
            bits,
        })
    }

    /// Decodes the frame at the start of `b` into `samples`; its bytes, if it is whole and right.
    fn frame(&mut self, b: &[u8], h: &Head) -> Option<usize> {
        let mut r = Bits::new(b, h.len);
        for (c, s) in self.samples[..self.channels].iter_mut().enumerate() {
            // A difference takes a bit more.
            let more = matches!((h.stereo, c), (1 | 3, 1) | (2, 0));
            s.clear();
            s.try_reserve(h.block).ok()?;
            subframe(&mut r, s, h.block, h.bits + more as u32)?;
        }
        let end = r.end();
        let sum = b.get(..end)?.iter().fold(0, |c, &b| crc16(c, b));
        if b.get(end..end + 2)? != sum.to_be_bytes() {
            return None;
        }
        let [first, second, ..] = &mut self.samples;
        if h.stereo > 0 {
            for (a, b) in first.iter_mut().zip(second) {
                (*a, *b) = match h.stereo {
                    1 => (*a, *a - *b),
                    2 => (*a + *b, *b),
                    _ => {
                        let twice = *a << 1 | *b & 1;
                        ((twice + *b) >> 1, (twice - *b) >> 1)
                    }
                };
            }
        }
        Some(end + 2)
    }
}

/// One channel of a block: `n` samples of `bits` bits.
fn subframe(r: &mut Bits, out: &mut Vec<i64>, n: usize, bits: u32) -> Option<()> {
    const POLYNOMIALS: [&[i64]; 5] = [&[], &[1], &[2, -1], &[3, -3, 1], &[4, -6, 4, -1]];
    if r.get(1)? != 0 {
        return None;
    }
    let kind = r.get(6)? as usize;
    // Low bits that all samples have as zeros.
    let unused = if r.get(1)? == 1 { r.unary()? + 1 } else { 0 };
    let bits = bits.checked_sub(unused).filter(|&b| b > 0)?;
    let samples = |r: &mut Bits, out: &mut Vec<i64>, n: usize| -> Option<()> {
        (n <= 65536).then_some(())?;
        for _ in 0..n {
            out.push(r.signed(bits)?);
        }
        Some(())
    };
    match kind {
        0 => {
            samples(r, out, 1)?;
            out.resize(n, out[0]);
        }
        1 => samples(r, out, n)?,
        8..=12 if kind - 8 <= n => {
            samples(r, out, kind - 8)?;
            residue(r, out, n, kind - 8)?;
            predict(out, POLYNOMIALS[kind - 8], 0);
        }
        32..=63 if kind - 31 <= n => {
            let order = kind - 31;
            samples(r, out, order)?;
            let (precision, shift) = (r.get(4)? as u32 + 1, r.signed(5)?);
            if precision == 16 || shift < 0 {
                return None;
            }
            let mut c = [0; 32];
            for c in &mut c[..order] {
                *c = r.signed(precision)?;
            }
            residue(r, out, n, order)?;
            predict(out, &c[..order], shift as u32);
        }
        _ => return None,
    }
    out.iter_mut().for_each(|s| *s <<= unused);
    Some(())
}

/// What the prediction from the first `order` samples on is wrong by, for `n` samples in all.
fn residue(r: &mut Bits, out: &mut Vec<i64>, n: usize, order: usize) -> Option<()> {
    let (field, plain) = match r.get(2)? {
        0 => (4, 15),
        1 => (5, 31),
        _ => return None,
    };
    let parts = 1 << r.get(4)?;
    if !n.is_multiple_of(parts) || n / parts < order {
        return None;
    }
    for part in 0..parts {
        let count = n / parts - if part == 0 { order } else { 0 };
        let low = r.get(field)? as u32;
        if low == plain {
            let bits = r.get(5)? as u32;
            for _ in 0..count {
                out.push(if bits == 0 { 0 } else { r.signed(bits)? });
            }
            continue;
        }
        for _ in 0..count {
            let v = (r.unary()? as u64) << low | r.get(low)?;
            out.push((v >> 1) as i64 ^ -((v & 1) as i64));
        }
    }
    Some(())
}

/// Adds to each sample what the ones before it say that it is.
fn predict(s: &mut [i64], c: &[i64], shift: u32) {
    for i in c.len()..s.len() {
        let (before, rest) = s.split_at_mut(i);
        let sum = before
            .iter()
            .rev()
            .zip(c)
            .fold(0i64, |n, (s, c)| n.wrapping_add(s.wrapping_mul(*c)));
        rest[0] = rest[0].wrapping_add(sum >> shift);
    }
}

fn crc8(c: u8) -> u8 {
    (0..8).fold(c, |c, _| c << 1 ^ if c & 0x80 != 0 { 7 } else { 0 })
}

fn crc16(c: u16, b: u8) -> u16 {
    static TABLE: [u16; 256] = {
        let mut t = [0; 256];
        let mut i = 0;
        while i < 256 {
            let mut c = (i as u16) << 8;
            let mut k = 0;
            while k < 8 {
                c = c << 1 ^ if c & 0x8000 != 0 { 0x8005 } else { 0 };
                k += 1;
            }
            t[i] = c;
            i += 1;
        }
        t
    };
    c << 8 ^ TABLE[(c >> 8) as usize ^ b as usize]
}
