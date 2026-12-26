//! From coefficients to samples (clause 8.5). A block is in rows; what it adds goes on what was
//! predicted, which is in the picture already.
//!
//! In a video that is right no value on the way needs more than 16 bits. In one that is not they
//! wrap around: that is as wrong as everything else then.

/// A coefficient times its scale, at the quantizer `qp`; `shift`: 4 for blocks of 4 × 4, 6 for the
/// others.
#[inline]
pub fn scaled(v: i32, scale: i32, qp: i32, shift: i32) -> i16 {
    let (v, up) = (v.wrapping_mul(scale), qp / 6 - shift);
    let v = match up {
        0.. => v << up,
        _ => v.wrapping_add(1 << (-up - 1)) >> -up,
    };
    v.clamp(-0x8000, 0x7fff) as i16
}

/// Turns a square over its diagonal: rows become columns.
#[inline(always)]
#[allow(clippy::needless_range_loop)] // two rows at once: there is no iterator for that
fn turn<const N: usize>(b: &mut [[i16; N]]) {
    for y in 0..N {
        for x in 0..y {
            (b[y][x], b[x][y]) = (b[x][y], b[y][x]);
        }
    }
}

/// Adds the block to the samples at the start of `out`, and leaves only zeros in it.
#[inline(always)]
fn add<const N: usize>(b: &mut [[i16; N]], out: &mut [u8], stride: usize) {
    for (row, r) in out.chunks_mut(stride).zip(b.iter_mut()) {
        for (p, v) in row[..N].iter_mut().zip(r.iter()) {
            *p = (i16::from(*p) + (v >> 6)).clamp(0, 255) as u8;
        }
        *r = [0; N];
    }
}

#[inline(always)]
fn four(s: [i16; 4]) -> [i16; 4] {
    let (p, m) = (i16::wrapping_add, i16::wrapping_sub);
    let (e, f) = (p(s[0], s[2]), m(s[0], s[2]));
    let (g, h) = (m(s[1] >> 1, s[3]), p(s[1], s[3] >> 1));
    [p(e, h), p(f, g), m(f, g), m(e, h)]
}

/// Adds a block of 4 × 4 at the start of `out`, and leaves only zeros in it.
pub fn add4(block: &mut [i16; 16], out: &mut [u8], stride: usize) {
    if block[1..] == [0; 15] {
        let v = block[0].wrapping_add(32) >> 6;
        block[0] = 0;
        for row in out.chunks_mut(stride).take(4) {
            for p in &mut row[..4] {
                *p = (i16::from(*p) + v).clamp(0, 255) as u8;
            }
        }
        return;
    }
    let (b, _) = block.as_chunks_mut::<4>();
    b[0][0] = b[0][0].wrapping_add(32);
    // The rows first, then the columns; either is done in all columns at once.
    for _ in 0..2 {
        turn(b);
        let [r0, r1, r2, r3] = b else { return };
        for x in 0..4 {
            [r0[x], r1[x], r2[x], r3[x]] = four([r0[x], r1[x], r2[x], r3[x]]);
        }
    }
    add(b, out, stride);
}

#[inline(always)]
fn eight(s: [i16; 8]) -> [i16; 8] {
    let (p, m) = (i16::wrapping_add, i16::wrapping_sub);
    let (a0, a2) = (p(s[0], s[4]), m(s[0], s[4]));
    let (a4, a6) = (m(s[2] >> 1, s[6]), p(s[2], s[6] >> 1));
    let (b0, b2, b4, b6) = (p(a0, a6), p(a2, a4), m(a2, a4), m(a0, a6));
    let a1 = m(m(s[5], s[3]), p(s[7], s[7] >> 1));
    let a3 = m(p(s[1], s[7]), p(s[3], s[3] >> 1));
    let a5 = p(m(s[7], s[1]), p(s[5], s[5] >> 1));
    let a7 = p(p(s[3], s[5]), p(s[1], s[1] >> 1));
    let (b1, b3) = (p(a1, a7 >> 2), p(a3, a5 >> 2));
    let (b5, b7) = (m(a3 >> 2, a5), m(a7, a1 >> 2));
    let first = [p(b0, b7), p(b2, b5), p(b4, b3), p(b6, b1)];
    let [f0, f1, f2, f3] = first;
    [f0, f1, f2, f3, m(b6, b1), m(b4, b3), m(b2, b5), m(b0, b7)]
}

/// The same for one of 8 × 8.
pub fn add8(block: &mut [i16; 64], out: &mut [u8], stride: usize) {
    let (b, _) = block.as_chunks_mut::<8>();
    b[0][0] = b[0][0].wrapping_add(32);
    for _ in 0..2 {
        turn(b);
        columns(b);
    }
    add(b, out, stride);
}

#[inline(always)]
fn columns(b: &mut [[i16; 8]]) {
    let [r0, r1, r2, r3, r4, r5, r6, r7] = b else {
        return;
    };
    for x in 0..8 {
        let s = [r0[x], r1[x], r2[x], r3[x], r4[x], r5[x], r6[x], r7[x]];
        [r0[x], r1[x], r2[x], r3[x], r4[x], r5[x], r6[x], r7[x]] = eight(s);
    }
}

/// The DC coefficients of a macroblock predicted as one, in rows, for each of its 16 blocks.
/// `scale`: of a DC coefficient at this quantizer's remainder by 6.
pub fn luma_dc(c: [i32; 16], scale: i32, qp: i32) -> [i16; 16] {
    let half = |[a, b, c, d]: [i32; 4]| {
        let (e, f, g, h) = (a + b, a - b, c + d, c - d);
        [e + g, e - g, f - h, f + h]
    };
    let rows: [[i32; 4]; 4] =
        core::array::from_fn(|y| half([c[4 * y], c[4 * y + 1], c[4 * y + 2], c[4 * y + 3]]));
    let columns: [[i32; 4]; 4] = core::array::from_fn(|x| half(rows.map(|r| r[x])));
    core::array::from_fn(|i| scaled(columns[i % 4][i / 4], scale, qp, 6))
}

/// And those of a colour, one for each of its 4 blocks.
pub fn chroma_dc([a, b, d, e]: [i32; 4], scale: i32, qp: i32) -> [i16; 4] {
    let sums = [a + b + d + e, a - b + d - e, a + b - d - e, a - b - d + e];
    sums.map(|v| {
        let v = v.wrapping_mul(scale) << (qp / 6) >> 5;
        v.clamp(-0x8000, 0x7fff) as i16
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A block with one value is flat, however it is made; and the result stays within a sample.
    #[test]
    fn flat_blocks() {
        for v in [-3000, -640, 0, 64, 1000, 20000] {
            let want = |p: u8| (i32::from(p) + ((i32::from(v) + 32) >> 6)).clamp(0, 255) as u8;
            let mut out = [100u8; 80];
            let mut b = [0i16; 16];
            b[0] = v;
            add4(&mut b, &mut out, 10);
            for (i, p) in out.iter().enumerate() {
                let inside = i % 10 < 4 && i < 40;
                assert_eq!(*p, if inside { want(100) } else { 100 }, "{v}: {i}");
            }
            let mut b = [0i16; 64];
            b[0] = v;
            let mut out = [100u8; 80];
            add8(&mut b, &mut out, 10);
            for (i, p) in out.iter().enumerate() {
                assert_eq!(*p, if i % 10 < 8 { want(100) } else { 100 }, "{v}: {i}");
            }
            assert_eq!(b, [0; 64]);
        }
    }

    /// The two ways to add a block of 4 × 4 are the same one.
    #[test]
    fn four_by_the_long_way() {
        let mut b = [0i16; 16];
        b[0] = 512;
        let (mut one, mut two) = ([10u8; 16], [10u8; 16]);
        add4(&mut b.clone(), &mut one, 4);
        b[15] = 1; // too little to be seen
        add4(&mut b, &mut two, 4);
        assert_eq!(one, two);
    }

    /// Each coefficient by itself makes the wave that is its own: along rows, or down columns.
    #[test]
    fn rows_are_rows() {
        let (mut b, mut out) = ([0i16; 16], [100u8; 16]);
        b[1] = 640;
        add4(&mut b, &mut out, 4);
        assert_eq!(out[..4], [110, 105, 95, 90]);
        assert_eq!(out[..4], out[12..]);
        let (mut b, mut out) = ([0i16; 64], [100u8; 64]);
        b[1] = 640;
        add8(&mut b, &mut out, 8);
        assert!(out[..8].is_sorted_by(|a, b| a >= b) && out[0] > out[7]);
        assert_eq!(out[..8], out[56..]);
    }
}
