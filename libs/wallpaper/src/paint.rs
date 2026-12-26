//! What the drawings are made of: soft fields of colour, noise, stars, ridges.

use alloc::vec;
use alloc::vec::Vec;

use sora_gfx::{Color, Size, Surface};

use crate::maths::{floor, smoothstep};

/// Red, green and blue, 0..=255 (light may go over: it is cut when painted).
pub(crate) type Light = [f32; 3];

/// `0xRRGGBB` as light.
pub(crate) const fn hex(c: u32) -> Light {
    [
        (c >> 16 & 255) as f32,
        (c >> 8 & 255) as f32,
        (c & 255) as f32,
    ]
}

/// `a` to `b` by `t` (0..=1).
pub(crate) fn mix(a: Light, b: Light, t: f32) -> Light {
    core::array::from_fn(|i| a[i] + (b[i] - a[i]) * t)
}

/// `a` with `k` times `b` added.
pub(crate) fn add(a: Light, b: Light, k: f32) -> Light {
    core::array::from_fn(|i| a[i] + b[i] * k)
}

/// The colour at `t` of a gradient given as `(place, colour)`, places rising.
pub(crate) fn gradient(stops: &[(f32, Light)], t: f32) -> Light {
    let mut last = stops[0];
    for &s in stops {
        if t < s.0 {
            return mix(last.1, s.1, ((t - last.0) / (s.0 - last.0)).max(0.0));
        }
        last = s;
    }
    last.1
}

/// What is added before rounding down, by place in a 4 × 4 square: spread like this, the steps
/// between neighbouring colours do not show as bands.
const DITHER: [[f32; 4]; 4] = {
    const ORDER: [[u8; 4]; 4] = [[0, 8, 2, 10], [12, 4, 14, 6], [3, 11, 1, 9], [15, 7, 13, 5]];
    let mut t = [[0.0; 4]; 4];
    let mut i = 0;
    while i < 16 {
        t[i / 4][i % 4] = (ORDER[i / 4][i % 4] as f32 + 0.5) / 16.0;
        i += 1;
    }
    t
};

/// Light as a pixel, with this dither step.
fn pixel(c: Light, d: f32) -> u32 {
    let v = |c: f32| (c + d).clamp(0.0, 255.0) as u32;
    0xff00_0000 | v(c[0]) << 16 | v(c[1]) << 8 | v(c[2])
}

/// Light in whole numbers with 16 bits of fraction, cut to what a pixel holds.
type Fixed = [i32; 3];

/// A picture of soft light: `f(x, y)` in pixels is asked on a coarse grid and stretched smoothly
/// between its points, so its cost does not grow with the screen.
pub(crate) fn field(size: Size, mut f: impl FnMut(f32, f32) -> Light) -> Surface<'static> {
    let mut s = Surface::new(size.w, size.h);
    let (w, h) = (size.w as usize, size.h as usize);
    // 100 to 200 rows of points on common screens, a power of two of pixels apart, at least the
    // four of the dither.
    let bits = (h / 100).clamp(4, 64).ilog2();
    let step = 1usize << bits;
    let (cols, rows) = (w.div_ceil(step) + 1, h.div_ceil(step) + 1);
    let mut line = |y: usize| -> Vec<Fixed> {
        let at = |x: usize| {
            f((x * step) as f32, (y * step) as f32).map(|v| (v.clamp(0.0, 255.0) * 65536.0) as i32)
        };
        (0..cols).map(at).collect()
    };
    let between = |a: Fixed, b: Fixed, k: usize| -> Fixed {
        core::array::from_fn(|i| a[i] + (((b[i] - a[i]) * k as i32) >> bits))
    };
    let mut above = line(0);
    let mut out = s.pixels_mut().chunks_mut(w).enumerate();
    for y in 1..rows {
        let below = line(y);
        for k in 0..step {
            let Some((py, row)) = out.next() else {
                return s;
            };
            let dither = DITHER[py & 3].map(|d| (d * 65536.0) as i32);
            let mut a = between(above[0], below[0], k);
            for (x, cell) in row.chunks_mut(step).enumerate() {
                let b = between(above[x + 1], below[x + 1], k);
                let slope: Fixed = core::array::from_fn(|i| (b[i] - a[i]) >> bits);
                stretch(cell, a, slope, &dither);
                a = b;
            }
        }
        above = below;
    }
    s
}

/// A run of pixels starting at `a` and growing by `slope` each.
#[inline(always)]
fn stretch(out: &mut [u32], a: Fixed, slope: Fixed, dither: &[i32; 4]) {
    // Both ends are within a pixel's range, so nothing between them needs cutting.
    let at = |i: usize| {
        let v = |c: usize| (a[c] + slope[c] * i as i32 + dither[i & 3]) as u32;
        0xff00_0000 | v(0) & 0xff_0000 | v(1) >> 8 & 0xff00 | v(2) >> 16
    };
    let (fours, rest) = out.as_chunks_mut::<4>();
    let n = fours.len() * 4;
    for (j, p) in fours.iter_mut().enumerate() {
        *p = core::array::from_fn(|i| at(4 * j + i));
    }
    for (i, p) in rest.iter_mut().enumerate() {
        *p = at(n + i);
    }
}

/// A number 0..1 for a point of the grid, the same every time.
fn hash(x: i32, y: i32, seed: u32) -> f32 {
    let mut h = (x as u32).wrapping_mul(0x9e37_79b1)
        ^ (y as u32).wrapping_mul(0x85eb_ca77)
        ^ seed.wrapping_mul(0xc2b2_ae3d);
    h = (h ^ (h >> 15)).wrapping_mul(0x2c1b_3c6d);
    h = (h ^ (h >> 12)).wrapping_mul(0x297a_2d39);
    h ^= h >> 15;
    (h >> 8) as f32 / (1 << 24) as f32
}

/// Smooth noise 0..1, about one hill per unit.
pub(crate) fn noise(x: f32, y: f32, seed: u32) -> f32 {
    let (fx, fy) = (floor(x), floor(y));
    let (ix, iy) = (fx as i32, fy as i32);
    let (tx, ty) = (smoothstep(0.0, 1.0, x - fx), smoothstep(0.0, 1.0, y - fy));
    let row = |j: i32| {
        let (a, b) = (hash(ix, iy + j, seed), hash(ix + 1, iy + j, seed));
        a + (b - a) * tx
    };
    let (a, b) = (row(0), row(1));
    a + (b - a) * ty
}

/// Noise with finer and fainter hills on the hills, 0..1.
pub(crate) fn clouds(x: f32, y: f32, layers: u32, seed: u32) -> f32 {
    let (mut sum, mut weight, mut size, mut all) = (0.0, 0.5, 1.0, 0.0);
    for i in 0..layers {
        sum += weight * noise(x * size, y * size, seed + i);
        all += weight;
        weight *= 0.5;
        size *= 2.03;
    }
    sum / all
}

/// Points of light over the part of the picture above `bottom` (0..1 of its height), one for
/// about `room` thousandths of the square of the height, most of them faint.
pub(crate) fn stars(s: &mut Surface<'_>, bottom: f32, room: f32, colour: Color, seed: u32) {
    let (w, h) = (s.width() as f32, s.height() as f32);
    let unit = h / 1080.0;
    let n = (w * bottom / (h * room / 1000.0)) as i32;
    let mut c = s.canvas();
    for i in 0..n.clamp(0, 20_000) {
        let (x, y) = (hash(i, 1, seed) * w, hash(i, 2, seed) * h * bottom);
        // Many small and faint, few large and bright; fainter towards the horizon.
        let k = hash(i, 3, seed);
        let k = k * k * k;
        let r = (0.55 + 1.1 * k) * unit.max(0.6);
        let a = (0.18 + 0.75 * k) * (1.0 - 0.6 * y / (h * bottom));
        c.fill_circle(x, y, r, colour.fade((a * 255.0) as u8));
    }
}

/// Everything below a line (its height at each column, in pixels) in one colour a row.
pub(crate) fn below(s: &mut Surface<'_>, line: &[f32], colour: impl Fn(f32) -> Light) {
    let (w, h) = (s.width() as usize, s.height() as usize);
    let first = line.iter().copied().fold(h as f32, f32::min).max(0.0) as usize;
    for (y, row) in s.pixels_mut().chunks_mut(w).enumerate().skip(first) {
        let c = colour(y as f32);
        let px: [u32; 4] = DITHER[y & 3].map(|d| pixel(c, d));
        let bottom = (y + 1) as f32;
        for ((x, p), &top) in row.iter_mut().enumerate().zip(line) {
            let part = bottom - top;
            if part >= 1.0 {
                *p = px[x & 3];
            } else if part > 0.0 {
                *p = over(*p, px[x & 3], part);
            }
        }
    }
}

/// `b` over `a`, covering `t` (0..=1) of the pixel.
pub(crate) fn over(a: u32, b: u32, t: f32) -> u32 {
    let t = (t.clamp(0.0, 1.0) * 256.0) as u32;
    let two = |m: u32| ((a & m) * (256 - t) + (b & m) * t) >> 8 & m;
    0xff00_0000 | two(0xff00ff) | two(0x00ff00)
}

/// A line of hills across `w` columns: heights in pixels.
pub(crate) fn ridge(w: i32, f: impl Fn(f32) -> f32) -> Vec<f32> {
    let mut v = vec![0.0; w.max(0) as usize];
    for (x, y) in v.iter_mut().enumerate() {
        *y = f(x as f32 + 0.5);
    }
    v
}
