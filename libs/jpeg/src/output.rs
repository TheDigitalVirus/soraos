//! From blocks of samples to rows of pixels: the small channels made as large as the picture and
//! the channels made into colours, as blocks arrive.

use alloc::vec;
use alloc::vec::Vec;

use crate::{Colour, Component, Frame, idct};

/// How a channel is made as large as the picture.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Enlarge {
    /// It already is.
    No,
    /// Smoothly across (4:2:2), down (4:4:0) or both (4:2:0): each new sample is three parts of
    /// the nearest one and one of the next.
    Across,
    Down,
    Both,
    /// Each sample repeated, this many times across and down.
    Repeat(usize, usize),
}

/// A channel's samples: the last two rows of units, by row modulo `rows`.
struct Plane {
    data: Vec<u8>,
    stride: usize,
    rows: usize,
    /// Rows of the channel that belong to the picture.
    height: usize,
    width: usize,
    how: Enlarge,
}

impl Plane {
    fn new(f: &Frame, c: &Component) -> Plane {
        let (h, v) = (f.hmax / c.h, f.vmax / c.v);
        let rows = 2 * 8 * c.v;
        Plane {
            data: vec![0; rows * c.stride * 8],
            stride: c.stride * 8,
            rows,
            height: c.height,
            width: c.width,
            how: match (h, v) {
                (1, 1) => Enlarge::No,
                (2, 1) if c.width > 2 => Enlarge::Across,
                (1, 2) => Enlarge::Down,
                (2, 2) if c.width > 2 => Enlarge::Both,
                _ => Enlarge::Repeat(h, v),
            },
        }
    }

    fn row(&self, y: usize) -> &[u8] {
        &self.data[y % self.rows * self.stride..][..self.stride]
    }

    /// The rows nearest to row `y` of the picture, half as many as it: the nearest, the next.
    fn near(&self, y: usize) -> (&[u8], &[u8]) {
        let a = y / 2;
        let b = if y.is_multiple_of(2) {
            a.saturating_sub(1)
        } else {
            (a + 1).min(self.height - 1)
        };
        (&self.row(a)[..self.width], &self.row(b)[..self.width])
    }

    /// Row `y` of the picture, at its full width.
    fn enlarge(&self, y: usize, out: &mut [u8]) {
        match self.how {
            Enlarge::No => out.copy_from_slice(&self.row(y)[..out.len()]),
            Enlarge::Across => {
                let s = &self.row(y)[..self.width];
                let n = s.len();
                for (x, o) in out.as_chunks_mut::<2>().0.iter_mut().take(n).enumerate() {
                    let v = 3 * s[x] as u32;
                    let (l, r) = (s[x.saturating_sub(1)] as u32, s[(x + 1).min(n - 1)] as u32);
                    *o = [((v + l + 1) >> 2) as u8, ((v + r + 2) >> 2) as u8];
                }
            }
            Enlarge::Down => {
                let (a, b) = self.near(y);
                let round = 1 + y as u32 % 2;
                for ((o, &a), &b) in out.iter_mut().zip(a).zip(b) {
                    *o = ((3 * a as u32 + b as u32 + round) >> 2) as u8;
                }
            }
            Enlarge::Both => {
                let (a, b) = self.near(y);
                let n = a.len().min(b.len());
                let (a, b) = (&a[..n], &b[..n]);
                let at = |x: usize| 3 * a[x] as u32 + b[x] as u32;
                for (x, o) in out.as_chunks_mut::<2>().0.iter_mut().take(n).enumerate() {
                    let v = 3 * at(x);
                    let (l, r) = (at(x.saturating_sub(1)), at((x + 1).min(n - 1)));
                    *o = [((v + l + 8) >> 4) as u8, ((v + r + 7) >> 4) as u8];
                }
            }
            Enlarge::Repeat(h, v) => {
                for (o, &s) in out.chunks_mut(h).zip(self.row(y / v)) {
                    o.fill(s);
                }
            }
        }
    }
}

/// Collects blocks and gives out rows.
pub(crate) struct Output {
    colour: Colour,
    planes: Vec<Plane>,
    /// The rows of the channels that had to be enlarged.
    lines: Vec<Vec<u8>>,
    pixels: Vec<u32>,
    /// The next row to give out.
    next: usize,
    /// Some channel looks at the row below the one it is asked for.
    ahead: bool,
}

impl Output {
    pub(crate) fn new(f: &Frame, colour: Colour) -> Output {
        let planes: Vec<Plane> = f.comps.iter().map(|c| Plane::new(f, c)).collect();
        // A whole number of enlarged samples.
        let width = f.units_x * 8 * f.hmax;
        Output {
            colour,
            lines: planes
                .iter()
                .map(|p| {
                    if p.how == Enlarge::No {
                        Vec::new()
                    } else {
                        vec![0; width]
                    }
                })
                .collect(),
            pixels: vec![0; f.width],
            next: 0,
            ahead: planes
                .iter()
                .any(|p| matches!(p.how, Enlarge::Down | Enlarge::Both)),
            planes,
        }
    }

    /// Channel `i`'s block at column `bx` and row `by` of blocks.
    #[inline(always)]
    pub(crate) fn block(
        &mut self,
        i: usize,
        bx: usize,
        by: usize,
        coefs: &[i16; 64],
        quant: &[u16; 64],
        last: usize,
    ) {
        let p = &mut self.planes[i];
        let at = by * 8 % p.rows * p.stride + bx * 8;
        idct::block(coefs, quant, last, &mut p.data[at..], p.stride);
    }

    /// Gives out the rows that are ready once `units` rows of units are in.
    pub(crate) fn emit<F: FnMut(u32, &[u32])>(&mut self, f: &Frame, units: usize, sink: &mut F) {
        let end = if units >= f.units_y {
            f.height
        } else {
            (units * 8 * f.vmax - self.ahead as usize).min(f.height)
        };
        while self.next < end {
            let y = self.next;
            for (p, l) in self.planes.iter().zip(&mut self.lines) {
                if !l.is_empty() {
                    p.enlarge(y, l);
                }
            }
            let line = |i: usize| -> &[u8] {
                let p = &self.planes[i];
                let l = if self.lines[i].is_empty() {
                    p.row(y)
                } else {
                    &self.lines[i][..]
                };
                &l[..f.width]
            };
            let px = &mut self.pixels[..];
            match self.colour {
                Colour::Grey => {
                    for (d, &v) in px.iter_mut().zip(line(0)) {
                        *d = 0xff00_0000 | (v as u32 * 0x01_0101);
                    }
                }
                Colour::Rgb => {
                    for (((d, &r), &g), &b) in px.iter_mut().zip(line(0)).zip(line(1)).zip(line(2))
                    {
                        *d = rgb([r, g, b]);
                    }
                }
                Colour::YCbCr => {
                    for (((d, &y), &cb), &cr) in
                        px.iter_mut().zip(line(0)).zip(line(1)).zip(line(2))
                    {
                        *d = rgb(ycc(y, cb, cr));
                    }
                }
                Colour::Cmyk | Colour::Ycck => {
                    let four = line(0).iter().zip(line(1)).zip(line(2)).zip(line(3));
                    for (d, (((&a, &b), &c), &k)) in px.iter_mut().zip(four) {
                        let ink = if self.colour == Colour::Ycck {
                            ycc(a, b, c).map(|v| 255 - v)
                        } else {
                            [a, b, c]
                        };
                        *d = rgb(ink.map(|v| through(v, k)));
                    }
                }
            }
            sink(y as u32, &self.pixels);
            self.next += 1;
        }
    }
}

#[inline(always)]
fn rgb(c: [u8; 3]) -> u32 {
    0xff00_0000 | (c[0] as u32) << 16 | (c[1] as u32) << 8 | c[2] as u32
}

/// Light through one ink and the black one (stored as the light they let through).
#[inline(always)]
pub(crate) fn through(ink: u8, black: u8) -> u8 {
    let t = (255 - ink as u32) * black as u32 + 128;
    black - ((t + (t >> 8)) >> 8) as u8
}

/// JFIF's YCbCr to RGB, with 16 bits of fraction.
#[inline(always)]
fn ycc(y: u8, cb: u8, cr: u8) -> [u8; 3] {
    const HALF: i32 = 1 << 15;
    let (y, cb, cr) = (y as i32, cb as i32 - 128, cr as i32 - 128);
    [
        y + ((91_881 * cr + HALF) >> 16),
        y + ((-22_554 * cb - 46_802 * cr + HALF) >> 16),
        y + ((116_130 * cb + HALF) >> 16),
    ]
    .map(|v| v.clamp(0, 255) as u8)
}
