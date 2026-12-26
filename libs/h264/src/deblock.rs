//! The edges between blocks are made smooth (clause 8.7), as far as they come from the coding and
//! not from the picture.

use crate::mb::{Edges, Frame, Info, chroma_qp, is};
use crate::picture::{NONE, Picture};

/// Up to which differences an edge is smoothed: across it, for each quantizer;
static ACROSS: [u8; 52] = [
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 4, 4, 5, 6, 7, 8, 9, 10, 12, 13, 15, 17, 20,
    22, 25, 28, 32, 36, 40, 45, 50, 56, 63, 71, 80, 90, 101, 113, 127, 144, 162, 182, 203, 226,
    255, 255,
];
/// and next to it.
static BESIDE: [u8; 52] = [
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 2, 2, 2, 3, 3, 3, 3, 4, 4, 4, 6, 6, 7, 7, 8, 8,
    9, 9, 10, 10, 11, 11, 12, 12, 13, 13, 14, 14, 15, 15, 16, 16, 17, 17, 18, 18,
];
/// How much a sample may change at most, for the strengths 1, 2 and 3.
#[rustfmt::skip]
static MOST: [[u8; 3]; 52] = [
    [0, 0, 0], [0, 0, 0], [0, 0, 0], [0, 0, 0], [0, 0, 0], [0, 0, 0], [0, 0, 0], [0, 0, 0],
    [0, 0, 0], [0, 0, 0], [0, 0, 0], [0, 0, 0], [0, 0, 0], [0, 0, 0], [0, 0, 0], [0, 0, 0],
    [0, 0, 0], [0, 0, 1], [0, 0, 1], [0, 0, 1], [0, 0, 1], [0, 1, 1], [0, 1, 1], [1, 1, 1],
    [1, 1, 1], [1, 1, 1], [1, 1, 1], [1, 1, 2], [1, 1, 2], [1, 1, 2], [1, 1, 2], [1, 2, 3],
    [1, 2, 3], [2, 2, 3], [2, 2, 4], [2, 3, 4], [2, 3, 4], [3, 3, 5], [3, 4, 6], [3, 4, 6],
    [4, 5, 7], [4, 5, 8], [4, 6, 9], [5, 7, 10], [6, 8, 11], [6, 8, 13], [7, 10, 14], [8, 11, 16],
    [9, 12, 18], [10, 13, 20], [11, 15, 23], [13, 17, 25],
];

/// How strongly each quarter of an edge is smoothed: not (0) to fully (4).
type Strength = [u8; 4];

/// The limits for an edge between two quantizers.
struct Limits {
    across: u8,
    beside: u8,
    most: &'static [u8; 3],
}

impl Limits {
    fn new(qp: i32, e: &Edges) -> Limits {
        let a = (qp + e.offsets[0]).clamp(0, 51) as usize;
        let b = (qp + e.offsets[1]).clamp(0, 51) as usize;
        Limits {
            across: ACROSS[a],
            beside: BESIDE[b],
            most: &MOST[a],
        }
    }
}

/// The samples across an edge, `N` places along it: from the farthest before it to the farthest
/// after it, four on each side for Y (`S` = 8) and two for the colours. All places are worked on at
/// once, in bytes: a processor has registers for just that.
type Lines<const N: usize, const S: usize> = [[u8; N]; S];

#[inline(always)]
fn each<const N: usize>(f: impl Fn(usize) -> u8) -> [u8; N] {
    let mut out = [0; N];
    for (i, o) in out.iter_mut().enumerate() {
        *o = f(i);
    }
    out
}

/// The mean of two, rounded up.
#[inline(always)]
fn mean(a: u8, b: u8) -> u8 {
    ((u16::from(a) + u16::from(b) + 1) >> 1) as u8
}

/// All bits of a byte, or none.
#[inline(always)]
fn all(b: bool) -> u8 {
    if b { 0xff } else { 0 }
}

/// Where the difference at an edge is small enough to come from the coding.
#[inline(always)]
fn chosen<const N: usize>(
    l: &Limits,
    p1: &[u8; N],
    p0: &[u8; N],
    q0: &[u8; N],
    q1: &[u8; N],
) -> [u8; N] {
    each(|i| {
        all(p0[i].abs_diff(q0[i]) < l.across)
            & all(p1[i].abs_diff(p0[i]) < l.beside)
            & all(q1[i].abs_diff(q0[i]) < l.beside)
    })
}

/// Moves the two samples next to an edge towards each other, by `limit` at most.
#[inline(always)]
fn nearer<const N: usize>(
    p1: &[u8; N],
    p0: &mut [u8; N],
    q0: &mut [u8; N],
    q1: &[u8; N],
    limit: &[u8; N],
) {
    // (4 (q0 - p0) + (p1 - q1) + 4) / 8, and 161 more, in means of two.
    let d: [u8; N] = each(|i| {
        let outer = mean(mean(!q1[i], p1[i]), 3);
        mean(outer, (p0[i] ^ q0[i]) & 1).saturating_add(mean(!p0[i], q0[i]))
    });
    let up: [u8; N] = each(|i| d[i].saturating_sub(161).min(limit[i]));
    let down: [u8; N] = each(|i| 161u8.saturating_sub(d[i]).min(limit[i]));
    *p0 = each(|i| p0[i].saturating_sub(down[i]).saturating_add(up[i]));
    *q0 = each(|i| q0[i].saturating_sub(up[i]).saturating_add(down[i]));
}

/// Smooths an edge of Y a little: by about `most` at each place, where `on` says so.
#[inline(always)]
fn little<const N: usize>(e: &mut Lines<N, 8>, on: &[u8; N], most: &[u8; N], l: &Limits) {
    let [_, p2, p1, p0, q0, q1, q2, _] = e;
    let even_p: [u8; N] = each(|i| all(p2[i].abs_diff(p0[i]) < l.beside) & on[i]);
    let even_q: [u8; N] = each(|i| all(q2[i].abs_diff(q0[i]) < l.beside) & on[i]);
    let most: [u8; N] = each(|i| most[i] & on[i]);
    // All bits of a byte are also -1.
    let limit = each(|i| most[i].wrapping_sub(even_p[i]).wrapping_sub(even_q[i]));
    let middle: [u8; N] = each(|i| mean(p0[i], q0[i]));
    // Half of the second and the middle, rounded down, as far as it is near the first.
    let first = |near: &[u8; N], second: &[u8; N], even: &[u8; N]| {
        let goal: [u8; N] =
            each(|i| mean(second[i], middle[i]).wrapping_sub((second[i] ^ middle[i]) & 1));
        let most: [u8; N] = each(|i| most[i] & even[i]);
        each(|i| {
            let (least, largest) = (
                near[i].saturating_sub(most[i]),
                near[i].saturating_add(most[i]),
            );
            goal[i].max(least).min(largest)
        })
    };
    let (new_p1, new_q1) = (first(p1, p2, &even_p), first(q1, q2, &even_q));
    nearer(p1, p0, q0, q1, &limit);
    (*p1, *q1) = (new_p1, new_q1);
}

/// And as far as can be: between macroblocks one of which is made from its own picture.
#[inline(always)]
fn fully<const N: usize>(e: &mut Lines<N, 8>, on: &[u8; N], l: &Limits) {
    let near = (l.across >> 2) + 2;
    let [p3, p2, p1, p0, q0, q1, q2, q3] = e;
    let old = [*p3, *p2, *p1, *p0, *q0, *q1, *q2, *q3];
    let small: [u8; N] = each(|i| all(p0[i].abs_diff(q0[i]) < near) & on[i]);
    // Each side in the same way, from the edge outwards.
    let side = |[a3, a2, a1, a0, b0, b1]: [&[u8; N]; 6]| -> [[u8; N]; 3] {
        let far: [u8; N] = each(|i| all(a2[i].abs_diff(a0[i]) < l.beside) & small[i]);
        let mut out = [*a0, *a1, *a2];
        for i in 0..N {
            let [a3, a2, a1, a0, b0, b1] = [a3, a2, a1, a0, b0, b1].map(|v| u16::from(v[i]));
            let sum = a1 + a0 + b0;
            let plain = ((2 * a1 + a0 + b1 + 2) >> 2) as u8;
            let new = [
                ((a2 + 2 * sum + b1 + 4) >> 3) as u8,
                ((a2 + sum + 2) >> 2) as u8,
                ((2 * a3 + 3 * a2 + sum + 4) >> 3) as u8,
            ];
            let (far, on) = (far[i], on[i]);
            out[0][i] = new[0] & far | plain & on & !far | out[0][i] & !on;
            out[1][i] = new[1] & far | out[1][i] & !far;
            out[2][i] = new[2] & far | out[2][i] & !far;
        }
        out
    };
    let [o3, o2, o1, o0, n0, n1, n2, n3] = &old;
    [*p0, *p1, *p2] = side([o3, o2, o1, o0, n0, n1]);
    [*q0, *q1, *q2] = side([n3, n2, n1, n0, o0, o1]);
}

/// The same for a colour: only the samples next to the edge change.
#[inline(always)]
fn colour<const N: usize>(e: &mut Lines<N, 4>, on: &[u8; N], most: &[u8; N], full: bool) {
    let [p1, p0, q0, q1] = e;
    if !full {
        let limit = each(|i| (most[i] + 1) & on[i]);
        return nearer(p1, p0, q0, q1, &limit);
    }
    // (2 near + own + far + 2) / 4
    let side = |near: &[u8; N], own: &[u8; N], far: &[u8; N]| -> [u8; N] {
        each(|i| {
            let sum = 2 * u16::from(near[i]) + u16::from(own[i]) + u16::from(far[i]);
            ((sum + 2) >> 2) as u8 & on[i] | own[i] & !on[i]
        })
    };
    (*p0, *q0) = (side(p1, p0, q1), side(q1, q0, p1));
}

/// Turns a square of 8 × 8 bytes over its diagonal: rows become columns.
#[inline(always)]
fn turn(rows: &mut [u64; 8]) {
    let mut swap = |a: usize, b: usize, bytes: usize, mask: u64| {
        let differ = ((rows[a] >> (8 * bytes)) ^ rows[b]) & mask;
        rows[b] ^= differ;
        rows[a] ^= differ << (8 * bytes);
    };
    // Halves change places, then quarters, then single bytes.
    for i in 0..4 {
        swap(i, i + 4, 4, u64::MAX / 0x1_0000_0001);
    }
    for i in [0, 1, 4, 5] {
        swap(i, i + 2, 2, u64::MAX / 0x1_0001);
    }
    for i in [0, 2, 4, 6] {
        swap(i, i + 1, 1, u64::MAX / 0x101);
    }
}

/// Smooths an edge of a plane that starts at `at`, of `N` samples: `S` across it are looked at.
/// `down`: it is between two rows. `smooth`: does it to the samples where it is told to.
#[inline(always)]
fn edge<const N: usize, const S: usize>(
    p: &mut [u8],
    at: usize,
    stride: usize,
    down: bool,
    s: Strength,
    l: &Limits,
    smooth: impl Fn(&mut Lines<N, S>, &[u8; N], &[u8; N], bool),
) {
    if l.across == 0 || l.beside == 0 || s == [0; 4] {
        return;
    }
    let half = S / 2;
    let mut e = [[0; N]; S];
    if down {
        for (line, row) in e.iter_mut().zip(p[at - half * stride..].chunks(stride)) {
            line.copy_from_slice(&row[..N]);
        }
    } else if S == 8 {
        for first in (0..N).step_by(8) {
            let mut rows = core::array::from_fn(|i| {
                let row = p[at + (first + i) * stride - half..].first_chunk();
                u64::from_le_bytes(row.copied().unwrap_or_default())
            });
            turn(&mut rows);
            for (line, r) in e.iter_mut().zip(rows) {
                line[first..first + 8].copy_from_slice(&r.to_le_bytes());
            }
        }
    } else {
        for i in 0..N {
            let row = &p[at + i * stride - half..][..S];
            e.iter_mut().zip(row).for_each(|(line, p)| line[i] = *p);
        }
    }
    let on = chosen(l, &e[half - 2], &e[half - 1], &e[half], &e[half + 1]);
    // What each quarter may change, and whether it may.
    let (mut most, mut may) = ([0; N], [0; N]);
    let quarters = most
        .chunks_exact_mut(N / 4)
        .zip(may.chunks_exact_mut(N / 4));
    for ((most, may), &s) in quarters.zip(&s).filter(|(_, s)| **s > 0) {
        most.fill(l.most[usize::from(s - 1).min(2)]);
        may.fill(0xff);
    }
    let on = each(|i| on[i] & may[i]);
    if on == [0; N] {
        return;
    }
    smooth(&mut e, &on, &most, s[0] == 4);
    if down {
        let rows = p[at - half * stride..].chunks_mut(stride);
        for (line, row) in e.iter().zip(rows).skip(1).take(S - 2) {
            row[..N].copy_from_slice(line);
        }
    } else if S == 8 {
        for first in (0..N).step_by(8) {
            let mut rows = core::array::from_fn(|i| {
                let line = e[i][first..].first_chunk();
                u64::from_le_bytes(line.copied().unwrap_or_default())
            });
            turn(&mut rows);
            for (i, r) in rows.iter().enumerate() {
                p[at + (first + i) * stride - half..][..8].copy_from_slice(&r.to_le_bytes());
            }
        }
    } else {
        for i in 0..N {
            let row = &mut p[at + i * stride - 1..][..2];
            (row[0], row[1]) = (e[half - 1][i], e[half][i]);
        }
    }
}

/// Whether two blocks of 4 × 4, given by where they are, moved differently.
fn differ(pic: &Picture, a: [usize; 2], b: [usize; 2]) -> bool {
    let (wide, narrow) = (pic.width / 4, pic.width / 8);
    let at = |p: [usize; 2]| (p[1] * wide + p[0], p[1] / 2 * narrow + p[0] / 2);
    let ((a, a8), (b, b8)) = (at(a), at(b));
    let from = |i: usize| [pic.from[0][i], pic.from[1][i]];
    let (fa, fb) = (from(a8), from(b8));
    let far = |la: usize, lb: usize| {
        let (v, w) = (pic.vectors[la][a], pic.vectors[lb][b]);
        fa[la] != NONE && (0..2).any(|i| (i32::from(v[i]) - i32::from(w[i])).unsigned_abs() >= 4)
    };
    let straight = fa == fb;
    let crossed = fa[0] == fb[1] && fa[1] == fb[0];
    match (straight, crossed) {
        (false, false) => true,
        (true, false) => far(0, 0) || far(1, 1),
        (false, true) => far(0, 1) || far(1, 0),
        (true, true) => (far(0, 0) || far(1, 1)) && (far(0, 1) || far(1, 0)),
    }
}

/// The strengths of the edges of a macroblock in one direction, from the first on. `down`: of those
/// between rows. `before`: the macroblock before it, if that edge is to be smoothed.
fn strengths(
    pic: &Picture,
    at: [usize; 2],
    this: &Info,
    before: Option<&Info>,
    down: bool,
) -> [Strength; 4] {
    let mut out = [[0; 4]; 4];
    let intra = |i: &Info| i.kind & is::INTRA != 0;
    if intra(this) {
        out = [[3; 4]; 4];
        out[0] = [if before.is_some() { 4 } else { 0 }; 4];
        return out;
    }
    let bit = |coded: u16, e: usize, i: usize| {
        let at = if down { 4 * e + i } else { 4 * i + e };
        coded >> at & 1 != 0
    };
    let place = |e: usize, i: usize| {
        let (x, y) = if down { (i, e) } else { (e, i) };
        [4 * at[0] + x, 4 * at[1] + y]
    };
    if let Some(before) = before {
        for (i, s) in out[0].iter_mut().enumerate() {
            *s = match () {
                _ if intra(before) => 4,
                _ if bit(this.coded, 0, i) || bit(before.coded, 3, i) => 2,
                _ => {
                    let q = place(0, i);
                    let p = if down {
                        [q[0], q[1] - 1]
                    } else {
                        [q[0] - 1, q[1]]
                    };
                    u8::from(differ(pic, p, q))
                }
            };
        }
    }
    let one = this.kind & is::ONE != 0;
    if one && this.coded == 0 {
        return out;
    }
    let step = if this.kind & is::EIGHT != 0 { 2 } else { 1 };
    for (e, s) in out.iter_mut().enumerate().step_by(step).skip(1) {
        for (i, s) in s.iter_mut().enumerate() {
            *s = match () {
                _ if bit(this.coded, e, i) || bit(this.coded, e - 1, i) => 2,
                _ if one => 0,
                _ => u8::from(differ(pic, place(e - 1, i), place(e, i))),
            };
        }
    }
    out
}

/// Smooths a whole picture.
pub fn picture(f: &mut Frame) {
    let width = f.pic.width / 16;
    let stride = f.pic.stride;
    for (mb, this) in f.info.iter().enumerate() {
        let Some(e) = f.slices.get(this.slice as usize).filter(|e| e.mode != 1) else {
            continue;
        };
        let (x, y) = (mb % width, mb / width);
        let before = |there: bool, n: usize| {
            let i = there.then(|| &f.info[mb - n]);
            i.filter(|i| e.mode == 0 || i.slice == this.slice)
        };
        for (down, before) in [(false, before(x > 0, 1)), (true, before(y > 0, width))] {
            let s = strengths(&f.pic, [x, y], this, before, down);
            if s == [[0; 4]; 4] {
                continue;
            }
            let eight = this.kind & is::EIGHT != 0;
            let inside = Limits::new(this.qp.into(), e);
            for (i, &s) in s.iter().enumerate().filter(|(_, s)| **s != [0; 4]) {
                if eight && i % 2 == 1 {
                    continue;
                }
                let border;
                let limits = match before.filter(|_| i == 0) {
                    Some(b) => {
                        let qp = (i32::from(b.qp) + i32::from(this.qp) + 1) >> 1;
                        border = Limits::new(qp, e);
                        &border
                    }
                    None => &inside,
                };
                let at = 16 * (y * stride + x);
                let plane = &mut f.pic.planes[0];
                let at = at + 4 * i * if down { stride } else { 1 };
                edge::<16, 8>(plane, at, stride, down, s, limits, |e, on, most, full| {
                    if full {
                        fully(e, on, limits);
                    } else {
                        little(e, on, most, limits);
                    }
                });
            }
            for (c, offset) in e.chroma_qp.into_iter().enumerate() {
                let qp = |i: &Info| chroma_qp(i32::from(i.qp) + offset);
                let stride = stride / 2;
                let at = 8 * (y * stride + x);
                let plane = &mut f.pic.planes[1 + c];
                for i in [0, 2] {
                    if s[i] == [0; 4] {
                        continue;
                    }
                    let other = before.filter(|_| i == 0).unwrap_or(this);
                    let l = Limits::new((qp(other) + qp(this) + 1) >> 1, e);
                    let at = at + 2 * i * if down { stride } else { 1 };
                    edge::<8, 4>(plane, at, stride, down, s[i], &l, colour);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_square_turned() {
        let mut rows = core::array::from_fn(|y| {
            u64::from_le_bytes(core::array::from_fn(|x| (16 * y + x) as u8))
        });
        turn(&mut rows);
        for (y, r) in rows.into_iter().enumerate() {
            for (x, v) in r.to_le_bytes().into_iter().enumerate() {
                assert_eq!(usize::from(v), 16 * x + y);
            }
        }
    }
}
