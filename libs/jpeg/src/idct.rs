//! From coefficients to samples: the inverse cosine transform of an 8 × 8 block, by Loeffler,
//! Ligtenberg and Moschytz's method in 32-bit integers with 13 bits of fraction, which is what
//! the reference decoder does (its "slow", accurate transform): the results are the same.

/// Bits of fraction of the constants.
const FRACTION: u32 = 13;
/// Bits of precision kept between the two passes.
const EXTRA: u32 = 2;
/// Values are held within this so that nothing overflows; a real picture's stay under a third.
const LIMIT: i32 = 15_000;

const fn fix(x: f64) -> i32 {
    (x * (1 << FRACTION) as f64 + 0.5) as i32
}

/// One pass over the eight columns: `rows[k][x]` is coefficient `k` of column `x`, replaced by
/// sample `k`, divided by 2^`shift`.
#[inline(always)]
#[allow(clippy::needless_range_loop)] // `x` is a place in all eight rows
fn pass(rows: &mut [[i32; 8]; 8], shift: u32) {
    let round = 1 << (shift - 1);
    for x in 0..8 {
        let c: [i32; 8] = core::array::from_fn(|k| rows[k][x]);
        // The even half.
        let z = (c[2] + c[6]) * fix(0.541196100);
        let a2 = z - c[6] * fix(1.847759065);
        let a3 = z + c[2] * fix(0.765366865);
        let a0 = (c[0] + c[4]) << FRACTION;
        let a1 = (c[0] - c[4]) << FRACTION;
        let even = [a0 + a3, a1 + a2, a1 - a2, a0 - a3];
        // The odd half.
        let (t0, t1, t2, t3) = (c[7], c[5], c[3], c[1]);
        let z5 = (t0 + t2 + t1 + t3) * fix(1.175875602);
        let z1 = -(t0 + t3) * fix(0.899976223);
        let z2 = -(t1 + t2) * fix(2.562915447);
        let z3 = z5 - (t0 + t2) * fix(1.961570560);
        let z4 = z5 - (t1 + t3) * fix(0.390180644);
        let odd = [
            t3 * fix(1.501321110) + z1 + z4,
            t2 * fix(3.072711026) + z2 + z3,
            t1 * fix(2.053119869) + z2 + z4,
            t0 * fix(0.298631336) + z1 + z3,
        ];
        for k in 0..4 {
            rows[k][x] = (even[k] + odd[k] + round) >> shift;
            rows[7 - k][x] = (even[k] - odd[k] + round) >> shift;
        }
    }
}

fn transposed(a: &[[i32; 8]; 8]) -> [[i32; 8]; 8] {
    core::array::from_fn(|y| core::array::from_fn(|x| a[x][y].clamp(-LIMIT, LIMIT)))
}

/// The samples of a block into `out`, `stride` bytes a row. `last` is the place, in the order
/// they are stored, of the last coefficient that may not be zero.
#[inline]
pub(crate) fn block(
    coefs: &[i16; 64],
    quant: &[u16; 64],
    last: usize,
    out: &mut [u8],
    stride: usize,
) {
    let value = |i: usize| (coefs[i] as i32 * quant[i] as i32).clamp(-LIMIT, LIMIT);
    if last == 0 {
        // One flat colour.
        let v = (((value(0) + 4) >> 3) + 128).clamp(0, 255) as u8;
        for row in out.chunks_mut(stride).take(8) {
            row[..8].fill(v);
        }
        return;
    }
    let mut m: [[i32; 8]; 8] = core::array::from_fn(|y| core::array::from_fn(|x| value(8 * y + x)));
    pass(&mut m, FRACTION - EXTRA);
    m = transposed(&m);
    pass(&mut m, FRACTION + EXTRA + 3);
    for (y, row) in out.chunks_mut(stride).take(8).enumerate() {
        for (x, d) in row[..8].iter_mut().enumerate() {
            *d = (m[x][y] + 128).clamp(0, 255) as u8;
        }
    }
}
