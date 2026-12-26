//! From 32 bands to sound: a cosine transform of the samples at one moment, and a window over the
//! last 16 of them.

use super::tables::{SECANTS, WINDOW};

/// Transforms before the current ones that the window reaches: four values of each place, those
/// of the left and right channel of two transforms.
const BEFORE: usize = 15 * 64;

pub struct Synth {
    before: [f32; BEFORE],
}

impl Synth {
    pub fn new() -> Synth {
        Synth {
            before: [0.0; BEFORE],
        }
    }

    /// Turns `n` samples of each band (those of band `b` start at `18 * b`) into 32 times as many
    /// frames of sound.
    pub fn granule(
        &mut self,
        lines: &mut [[f32; 576]; 2],
        n: usize,
        channels: usize,
        out: &mut [[f32; 2]],
    ) {
        for lines in &mut lines[..channels] {
            (0..n).for_each(|k| transform(lines, k));
        }
        let mut z = [0.0; BEFORE + 18 * 64];
        z[..BEFORE].copy_from_slice(&self.before);
        let [left, right] = &*lines;
        let right = if channels == 1 { left } else { right };
        for (k, out) in (0..n).step_by(2).zip(out.chunks_exact_mut(64)) {
            pair(&left[k..], &right[k..], &mut z[64 * k..], out);
        }
        self.before.copy_from_slice(&z[64 * n..][..BEFORE]);
    }
}

/// The cosine transform (II) of the 32 values at `k`, `k + 18` and so on.
fn transform(lines: &mut [f32; 576], k: usize) {
    let y = |i: usize| k + 18 * i;
    let mut t = [[0.0f32; 8]; 4];
    for i in 0..8 {
        let [x0, x1, x2, x3] = [i, 15 - i, 16 + i, 31 - i].map(|i| lines[y(i)]);
        let (t0, t1) = (x0 + x3, x1 + x2);
        let t2 = (x1 - x2) * SECANTS[3 * i];
        let t3 = (x0 - x3) * SECANTS[3 * i + 1];
        t[0][i] = t0 + t1;
        t[1][i] = (t0 - t1) * SECANTS[3 * i + 2];
        t[2][i] = t3 + t2;
        t[3][i] = (t3 - t2) * SECANTS[3 * i + 2];
    }
    for x in &mut t {
        const HALF: f32 = core::f32::consts::FRAC_1_SQRT_2;
        let [x0, x1, x2, x3, x4, x5, x6, x7] = *x;
        let (xt, x0) = (x0 - x7, x0 + x7);
        let (x7, x1) = (x1 - x6, x1 + x6);
        let (x6, x2) = (x2 - x5, x2 + x5);
        let (x5, x3) = (x3 - x4, x3 + x4);
        let (x4, x0) = (x0 - x3, x0 + x3);
        let (x3, x1) = (x1 - x2, x1 + x2);
        let x5 = x5 + x6;
        let x6 = (x6 + x7) * HALF;
        let x7 = x7 + xt;
        let x3 = (x3 + x4) * HALF;
        // A turn by an eighth of a right angle.
        let x5 = x5 - x7 * 0.198_912_37;
        let x7 = x7 + x5 * 0.382_683_43;
        let x5 = x5 - x7 * 0.198_912_37;
        let (b0, xt) = (xt - x6, xt + x6);
        *x = [
            x0 + x1,
            (xt + x7) * 0.509_795_6,
            (x4 + x3) * 0.541_196_1,
            (b0 - x5) * 0.601_344_9,
            (x0 - x1) * HALF,
            (b0 + x5) * 0.899_976_2,
            (x4 - x3) * 1.306_563,
            (xt - x7) * 2.562_915_6,
        ];
    }
    for i in 0..8 {
        let next = |row: usize| if i < 7 { t[row][i + 1] } else { 0.0 };
        lines[y(4 * i)] = t[0][i];
        lines[y(4 * i + 1)] = t[2][i] + t[3][i] + next(3);
        lines[y(4 * i + 2)] = t[1][i] + next(1);
        lines[y(4 * i + 3)] = next(2) + t[3][i] + next(3);
    }
}

/// The sound of two moments, 64 frames. `z` has the 15 before the first, and gets these.
fn pair(left: &[f32], right: &[f32], z: &mut [f32], out: &mut [[f32; 2]]) {
    const SCALE: f32 = 1.0 / 32768.0;
    let new = BEFORE;
    // The values that `out` does not need the window of 16 numbers for.
    for (at, band) in [(15, 16), (31, 16)] {
        let odd = usize::from(at == 31);
        let zero = odd;
        z[new + 4 * at..][..4].copy_from_slice(&[
            left[odd + 18 * band],
            right[odd + 18 * band],
            left[zero],
            right[zero],
        ]);
    }
    for c in 0..2 {
        for (half, z) in [(0, &z[4 * 15 + c..]), (32, &z[4 * 15 + 64 + c..])] {
            let at = |k: usize| z[64 * k];
            out[half][c] = SCALE
                * ((at(14) - at(0)) * 29.0
                    + (at(1) + at(13)) * 213.0
                    + (at(12) - at(2)) * 459.0
                    + (at(3) + at(11)) * 2037.0
                    + (at(10) - at(4)) * 5153.0
                    + (at(5) + at(9)) * 6574.0
                    + (at(8) - at(6)) * 37489.0
                    + at(7) * 75038.0);
            let at = |k: usize| z[64 * k + 2];
            out[half + 16][c] = SCALE
                * (at(14) * 104.0 + at(12) * 1567.0 + at(10) * 9727.0 + at(8) * 64019.0
                    - at(6) * 9975.0
                    - at(4) * 45.0
                    + at(2) * 146.0
                    - at(0) * 5.0);
        }
    }
    for (i, w) in (0..15).rev().zip(WINDOW.as_chunks::<16>().0) {
        let up = 18 * (31 - i);
        let down = 18 * (1 + i);
        z[new + 4 * i..][..4].copy_from_slice(&[left[up], right[up], left[1 + up], right[1 + up]]);
        z[new + 4 * (i + 16)..][..2].copy_from_slice(&[left[1 + down], right[1 + down]]);
        z[new + 4 * i - 64 + 2..][..2].copy_from_slice(&[left[down], right[down]]);
        let (mut a, mut b) = ([0.0f32; 4], [0.0f32; 4]);
        for (k, w) in w.as_chunks::<2>().0.iter().enumerate() {
            let newer = &z[new + 4 * i - 64 * k..][..4];
            let older = &z[new + 4 * i - 64 * (15 - k)..][..4];
            for j in 0..4 {
                b[j] += newer[j] * w[1] + older[j] * w[0];
                let d = newer[j] * w[0] - older[j] * w[1];
                a[j] += if k % 2 == 0 { d } else { -d };
            }
        }
        for c in 0..2 {
            out[15 - i][c] = a[c] * SCALE;
            out[17 + i][c] = b[c] * SCALE;
            out[47 - i][c] = a[2 + c] * SCALE;
            out[49 + i][c] = b[2 + c] * SCALE;
        }
    }
}
