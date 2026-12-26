//! Samples from those around them (clause 8.3). The borders are gathered first, then the block is
//! written over the picture.

use crate::{Error, Result};

const ODD: Error = Error::Damaged("a prediction from samples that there are not");

/// What is around a block of `N` × `N`: the row above it, as long again to the right; the column
/// at its left; and the corner between them.
pub struct Around<const N: usize> {
    /// Twice as many as `N` are used (the constant expression cannot say so).
    pub top: [u8; 16],
    pub left: [u8; 8],
    pub corner: u8,
    pub has_top: bool,
    pub has_left: bool,
    pub has_corner: bool,
}

impl<const N: usize> Around<N> {
    /// Gathers them for the block that starts at `at`; `has`: top, top right, left, corner.
    pub fn new(plane: &[u8], stride: usize, at: usize, has: [bool; 4]) -> Around<N> {
        let [has_top, has_right, has_left, has_corner] = has;
        let mut a = Around {
            top: [0; 16],
            left: [0; 8],
            corner: 0,
            has_top,
            has_left,
            has_corner,
        };
        if has_top {
            let n = if has_right { 2 * N } else { N };
            a.top[..n].copy_from_slice(&plane[at - stride..][..n]);
            if !has_right {
                let last = a.top[N - 1];
                a.top[N..2 * N].fill(last);
            }
        }
        if has_left {
            for (i, l) in a.left[..N].iter_mut().enumerate() {
                *l = plane[at + i * stride - 1];
            }
        }
        if has_corner {
            a.corner = plane[at - stride - 1];
        }
        a
    }

    /// The sample `i` of the border that goes from the lowest at the left (`-N`) through the corner
    /// (0) to the last above at the right.
    #[inline]
    fn at(&self, i: i32) -> i32 {
        i32::from(match i {
            0 => self.corner,
            1.. => self.top[i as usize - 1],
            _ => self.left[(-i) as usize - 1],
        })
    }

    #[inline]
    fn two(&self, i: i32) -> u8 {
        ((self.at(i) + self.at(i + 1) + 1) >> 1) as u8
    }

    /// Of `i` and those next to it, itself counting twice.
    #[inline]
    fn three(&self, i: i32) -> u8 {
        ((self.at(i - 1) + 2 * self.at(i) + self.at(i + 1) + 2) >> 2) as u8
    }

    /// Predicts the block at the start of `out` in one of the nine ways.
    pub fn predict(&self, mode: u8, out: &mut [u8], stride: usize) -> Result<()> {
        let (top, left, corner) = (self.has_top, self.has_left, self.has_corner);
        let ok = match mode {
            0 | 3 | 7 => top,
            1 | 8 => left,
            2 => true,
            _ => top && left && corner,
        };
        if !ok || mode > 8 {
            return Err(ODD);
        }
        let n = N as i32;
        let mut put = |f: &dyn Fn(i32, i32) -> u8| {
            for (y, row) in (0..n).zip(out.chunks_mut(stride)) {
                (0..n).zip(row).for_each(|(x, p)| *p = f(x, y));
            }
        };
        match mode {
            0 => put(&|x, _| self.top[x as usize]),
            1 => put(&|_, y| self.left[y as usize]),
            2 => {
                let sum = |s: &[u8]| s[..N].iter().map(|&v| u32::from(v)).sum::<u32>();
                let n = N as u32;
                let v = match (top, left) {
                    (true, true) => (sum(&self.top) + sum(&self.left) + n) / (2 * n),
                    (true, false) => (sum(&self.top) + n / 2) / n,
                    (false, true) => (sum(&self.left) + n / 2) / n,
                    _ => 128,
                };
                put(&|_, _| v as u8);
            }
            // Down and to the left.
            3 => put(&|x, y| match x + y {
                s if s == 2 * n - 2 => ((self.at(2 * n - 1) + 3 * self.at(2 * n) + 2) >> 2) as u8,
                s => self.three(s + 2),
            }),
            // Down and to the right.
            4 => put(&|x, y| self.three(x - y)),
            // Down, a little to the right.
            5 => put(&|x, y| match 2 * x - y {
                z if z >= 0 && z % 2 == 0 => self.two(x - (y >> 1)),
                z if z >= -1 => self.three(x - (y >> 1)),
                _ => self.three(-(y - 2 * x - 1)),
            }),
            // To the right, a little down.
            6 => put(&|x, y| match 2 * y - x {
                z if z >= 0 && z % 2 == 0 => self.two(-(y - (x >> 1)) - 1),
                z if z >= -1 => self.three(-(y - (x >> 1))),
                _ => self.three(x - 2 * y - 1),
            }),
            // Down, a little to the left.
            7 => put(&|x, y| match y % 2 {
                0 => self.two(x + (y >> 1) + 1),
                _ => self.three(x + (y >> 1) + 2),
            }),
            // To the right, a little up.
            _ => put(&|x, y| {
                let last = 2 * n - 3;
                match x + 2 * y {
                    z if z > last => self.left[N - 1],
                    z if z == last => ((self.at(1 - n) + 3 * self.at(-n) + 2) >> 2) as u8,
                    z if z % 2 == 0 => self.two(-(y + (x >> 1)) - 2),
                    _ => self.three(-(y + (x >> 1)) - 2),
                }
            }),
        }
        Ok(())
    }
}

impl Around<8> {
    /// The borders of a block of 8 × 8 are smoothed before they are used.
    pub fn smooth(&mut self) {
        let old = Around::<8> { ..*self };
        if old.has_top {
            let first = if old.has_corner { old.at(0) } else { old.at(1) };
            self.top[0] = ((first + 2 * old.at(1) + old.at(2) + 2) >> 2) as u8;
            for i in 2..16 {
                self.top[i as usize - 1] = old.three(i);
            }
            self.top[15] = ((old.at(15) + 3 * old.at(16) + 2) >> 2) as u8;
        }
        if old.has_corner {
            self.corner = match (old.has_top, old.has_left) {
                (true, true) => old.three(0),
                (true, false) => ((3 * old.at(0) + old.at(1) + 2) >> 2) as u8,
                (false, true) => ((3 * old.at(0) + old.at(-1) + 2) >> 2) as u8,
                _ => old.corner,
            };
        }
        if old.has_left {
            let first = if old.has_corner {
                old.at(0)
            } else {
                old.at(-1)
            };
            self.left[0] = ((first + 2 * old.at(-1) + old.at(-2) + 2) >> 2) as u8;
            for i in 2..8 {
                self.left[i as usize - 1] = old.three(-i);
            }
            self.left[7] = ((old.at(-7) + 3 * old.at(-8) + 2) >> 2) as u8;
        }
    }
}

/// A plane fitted to the borders of a block of `n` × `n`. `at`: its first sample.
fn plane(p: &mut [u8], stride: usize, at: usize, n: usize) {
    let half = n as i32 / 2;
    let v = |i: usize| i32::from(p[i]);
    let (top, left) = (at - stride, at - 1);
    let (mut h, mut u) = (0, 0);
    for i in 1..=half {
        let k = i as usize;
        let (m, l) = (half as usize - 1, half as usize - 1);
        // The last on one side is the corner.
        h += i * (v(top + m + k) - v(top + m - k));
        u += i * (v(left + (l + k) * stride) - v((left + l * stride) - k * stride));
    }
    let (b, c) = match n {
        16 => ((5 * h + 32) >> 6, (5 * u + 32) >> 6),
        _ => ((34 * h + 32) >> 6, (34 * u + 32) >> 6),
    };
    let a = 16 * (v(left + (n - 1) * stride) + v(top + n - 1));
    for (y, row) in (0..n as i32).zip(p[at..].chunks_mut(stride)) {
        for (x, s) in (0..n as i32).zip(row) {
            let v = a + b * (x - half + 1) + c * (y - half + 1) + 16;
            *s = (v >> 5).clamp(0, 255) as u8;
        }
    }
}

/// A whole macroblock of Y, in one of four ways. `at`: its first sample; `has`: top, left, corner.
pub fn whole(p: &mut [u8], stride: usize, at: usize, mode: u8, has: [bool; 3]) -> Result<()> {
    let [top, left, corner] = has;
    match mode {
        0 if top => {
            (0..16).for_each(|y| p.copy_within(at - stride..at - stride + 16, at + y * stride))
        }
        1 if left => (0..16).for_each(|y| {
            let row = &mut p[at + y * stride - 1..][..17];
            row.fill(row[0]);
        }),
        2 => {
            let above: u32 = match top {
                true => p[at - stride..][..16].iter().map(|&v| u32::from(v)).sum(),
                false => 0,
            };
            let beside: u32 = match left {
                true => (0..16).map(|y| u32::from(p[at + y * stride - 1])).sum(),
                false => 0,
            };
            let v = match (top, left) {
                (true, true) => (above + beside + 16) >> 5,
                (false, false) => 128,
                _ => (above + beside + 8) >> 4,
            };
            p[at..]
                .chunks_mut(stride)
                .take(16)
                .for_each(|r| r[..16].fill(v as u8));
        }
        3 if top && left && corner => plane(p, stride, at, 16),
        _ => return Err(ODD),
    }
    Ok(())
}

/// The 8 × 8 samples of a colour, in one of four ways.
pub fn colour(p: &mut [u8], stride: usize, at: usize, mode: u8, has: [bool; 3]) -> Result<()> {
    let [top, left, corner] = has;
    match mode {
        0 => {
            // Each quarter by itself: the borders next to it, or the other one.
            let above = |p: &[u8], x: usize| -> u32 {
                p[at - stride + x..][..4]
                    .iter()
                    .map(|&v| u32::from(v))
                    .sum()
            };
            let beside = |p: &[u8], y: usize| -> u32 {
                (y..y + 4).map(|y| u32::from(p[at + y * stride - 1])).sum()
            };
            let mut quarters = [0u8; 4];
            for (i, q) in quarters.iter_mut().enumerate() {
                let (x, y) = (4 * (i & 1), 4 * (i >> 1));
                let (a, b) = (top.then(|| above(p, x)), left.then(|| beside(p, y)));
                *q = match (a, b) {
                    (Some(a), Some(b)) if x == y => (a + b + 4) >> 3,
                    (Some(a), _) if x > 0 || b.is_none() => (a + 2) >> 2,
                    (_, Some(b)) => (b + 2) >> 2,
                    (Some(a), None) => (a + 2) >> 2,
                    _ => 128,
                } as u8;
            }
            for (y, row) in p[at..].chunks_mut(stride).take(8).enumerate() {
                let q = 2 * (y / 4);
                row[..4].fill(quarters[q]);
                row[4..8].fill(quarters[q + 1]);
            }
        }
        1 if left => (0..8).for_each(|y| {
            let row = &mut p[at + y * stride - 1..][..9];
            row.fill(row[0]);
        }),
        2 if top => {
            (0..8).for_each(|y| p.copy_within(at - stride..at - stride + 8, at + y * stride))
        }
        3 if top && left && corner => plane(p, stride, at, 8),
        _ => return Err(ODD),
    }
    Ok(())
}
