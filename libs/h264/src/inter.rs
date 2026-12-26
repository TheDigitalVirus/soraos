//! Samples from another picture (clause 8.4.2): at places between samples they are made from those
//! around them.

use crate::picture::{Picture, Vector};

/// A piece of a plane: the rows start every so many bytes.
#[derive(Clone, Copy)]
struct Piece<'a> {
    data: &'a [u8],
    stride: usize,
}

impl<'a> Piece<'a> {
    #[inline]
    fn row<const N: usize>(&self, y: usize) -> &'a [u8; N] {
        let row = &self.data[y * self.stride..][..N];
        // It has just that length.
        row.first_chunk().unwrap_or(&[0; N])
    }

    #[inline]
    fn from(&self, x: usize, y: usize) -> Piece<'a> {
        Piece {
            data: &self.data[y * self.stride + x..],
            stride: self.stride,
        }
    }
}

/// Room to work in: for a piece that is partly outside its plane, and for what is made of each
/// source.
pub struct Room {
    outside: [u8; 24 * 21],
    made: [[u8; 256]; 3],
}

impl Room {
    pub const fn new() -> Room {
        Room {
            outside: [0; 24 * 21],
            made: [[0; 256]; 3],
        }
    }
}

/// The `w` × `h` samples at `(x, y)`. Those outside are as the nearest inside.
fn piece<'a>(
    plane: &'a [u8],
    size: [usize; 3],
    at: [i32; 2],
    w: usize,
    h: usize,
    room: &'a mut [u8],
) -> Piece<'a> {
    let [stride, width, height] = size;
    let [x, y] = at;
    let inside = x >= 0 && y >= 0 && x as usize + w <= width && y as usize + h <= height;
    if inside {
        return Piece {
            data: &plane[y as usize * stride + x as usize..],
            stride,
        };
    }
    for (j, row) in room.chunks_exact_mut(24).take(h).enumerate() {
        let from = (y + j as i32).clamp(0, height as i32 - 1) as usize * stride;
        let from = &plane[from..][..width];
        for (i, p) in row[..w].iter_mut().enumerate() {
            *p = from[(x + i as i32).clamp(0, width as i32 - 1) as usize];
        }
    }
    Piece {
        data: room,
        stride: 24,
    }
}

/// Six samples in a row, or in a column: twice the value between the third and the fourth, 16 times.
#[inline(always)]
fn six(a: i32, b: i32, c: i32, d: i32, e: i32, f: i32) -> i32 {
    a + f - 5 * (b + e) + 20 * (c + d)
}

#[inline(always)]
fn six16(a: u8, b: u8, c: u8, d: u8, e: u8, f: u8) -> i16 {
    let [a, b, c, d, e, f] = [a, b, c, d, e, f].map(i16::from);
    a + f - 5 * (b + e) + 20 * (c + d)
}

#[inline(always)]
fn clip(v: i16) -> u8 {
    v.clamp(0, 255) as u8
}

/// Between two columns. `s`: from two samples to the left on.
#[inline]
fn across<const W: usize>(s: Piece, out: &mut [[u8; W]], h: usize) {
    for (y, o) in out[..h].iter_mut().enumerate() {
        let r = &s.data[y * s.stride..][..W + 5];
        for i in 0..W {
            let v = six16(r[i], r[i + 1], r[i + 2], r[i + 3], r[i + 4], r[i + 5]);
            o[i] = clip((v + 16) >> 5);
        }
    }
}

/// Between two rows. `s`: from two samples above on.
#[inline]
fn down<const W: usize>(s: Piece, out: &mut [[u8; W]], h: usize) {
    for (y, o) in out[..h].iter_mut().enumerate() {
        let r: [&[u8; W]; 6] = core::array::from_fn(|i| s.row(y + i));
        for i in 0..W {
            let v = six16(r[0][i], r[1][i], r[2][i], r[3][i], r[4][i], r[5][i]);
            o[i] = clip((v + 16) >> 5);
        }
    }
}

/// Between four samples. `s`: from two to the left and two above on.
#[inline]
fn middle<const W: usize>(s: Piece, out: &mut [[u8; W]], h: usize) {
    let mut sums = [[0i16; W]; 21];
    for (y, o) in sums[..h + 5].iter_mut().enumerate() {
        let r = &s.data[y * s.stride..][..W + 5];
        for i in 0..W {
            o[i] = six16(r[i], r[i + 1], r[i + 2], r[i + 3], r[i + 4], r[i + 5]);
        }
    }
    for (y, o) in out[..h].iter_mut().enumerate() {
        let r: [&[i16; W]; 6] = core::array::from_fn(|i| &sums[y + i]);
        for i in 0..W {
            let r = r.map(|r| i32::from(r[i]));
            let v = six(r[0], r[1], r[2], r[3], r[4], r[5]);
            o[i] = ((v + 512) >> 10).clamp(0, 255) as u8;
        }
    }
}

#[inline]
fn mean<const W: usize>(out: &mut [[u8; W]], with: Piece, h: usize) {
    for (y, o) in out[..h].iter_mut().enumerate() {
        let r = with.row::<W>(y);
        for i in 0..W {
            o[i] = ((u16::from(o[i]) + u16::from(r[i]) + 1) >> 1) as u8;
        }
    }
}

/// Y at a fourth of a sample. `s`: from two to the left and two above on.
fn bright<const W: usize>(
    s: Piece,
    x: usize,
    y: usize,
    out: &mut [[u8; W]],
    other: &mut [[u8; W]],
    h: usize,
) {
    match (x, y) {
        (0, 0) => {
            let s = s.from(2, 2);
            for (y, o) in out[..h].iter_mut().enumerate() {
                *o = *s.row(y);
            }
        }
        (_, 0) => {
            across(s.from(0, 2), out, h);
            if x != 2 {
                mean(out, s.from(2 + x / 3, 2), h);
            }
        }
        (0, _) => {
            down(s.from(2, 0), out, h);
            if y != 2 {
                mean(out, s.from(2, 2 + y / 3), h);
            }
        }
        (2, _) | (_, 2) => {
            middle(s, out, h);
            match (x, y) {
                (2, 2) => return,
                (2, _) => across(s.from(0, 2 + y / 3), other, h),
                _ => down(s.from(2 + x / 3, 0), other, h),
            }
            mean(out, whole(other), h);
        }
        _ => {
            across(s.from(0, 2 + y / 3), out, h);
            down(s.from(2 + x / 3, 0), other, h);
            mean(out, whole(other), h);
        }
    }
}

fn whole<const W: usize>(t: &[[u8; W]]) -> Piece<'_> {
    Piece {
        data: t.as_flattened(),
        stride: W,
    }
}

/// A colour, at an eighth of a sample.
fn dull<const W: usize>(s: Piece, x: usize, y: usize, out: &mut [[u8; W]], h: usize) {
    let (x, y) = (x as u16, y as u16);
    let (a, b) = ((8 - x) * (8 - y), x * (8 - y));
    let (c, d) = ((8 - x) * y, x * y);
    for (j, o) in out[..h].iter_mut().enumerate() {
        let r = &s.data[j * s.stride..][..W + 1];
        let n = &s.data[(j + 1) * s.stride..][..W + 1];
        for i in 0..W {
            let v = a * u16::from(r[i]) + b * u16::from(r[i + 1]);
            let v = v + c * u16::from(n[i]) + d * u16::from(n[i + 1]);
            o[i] = ((v + 32) >> 6) as u8;
        }
    }
}

/// How a prediction counts: its weight and offset, and the power of two to divide by.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Scale {
    pub shift: u32,
    pub weight: [i32; 2],
    pub offset: [i32; 2],
}

/// Where one block comes from: a picture, and how far from its own place.
#[derive(Clone, Copy)]
pub struct Source<'a> {
    pub pic: &'a Picture,
    pub vector: Vector,
}

/// A block to be made: of which plane, where (in samples of Y), and how large.
#[derive(Clone, Copy)]
pub struct Target {
    pub plane: usize,
    pub at: [usize; 2],
    pub size: [usize; 2],
}

impl Room {
    /// Predicts a block from one or two sources, into `out`. `scale`: how much they count, if not
    /// the same.
    pub fn block(
        &mut self,
        out: &mut [u8],
        stride: usize,
        t: Target,
        from: &[Option<Source>; 2],
        scale: Option<Scale>,
    ) {
        match t.size[0] >> usize::from(t.plane > 0) {
            16 => self.sized::<16>(out, stride, t, from, scale),
            8 => self.sized::<8>(out, stride, t, from, scale),
            4 => self.sized::<4>(out, stride, t, from, scale),
            _ => self.sized::<2>(out, stride, t, from, scale),
        }
    }

    fn sized<const W: usize>(
        &mut self,
        out: &mut [u8],
        stride: usize,
        t: Target,
        from: &[Option<Source>; 2],
        scale: Option<Scale>,
    ) {
        let half = usize::from(t.plane > 0);
        let h = t.size[1] >> half;
        let at = t.at.map(|v| (v >> half) as i32);
        let [one, two, other] = &mut self.made;
        let [one, two, other] = [one, two, other].map(|m| m.as_chunks_mut::<W>().0);
        // The first there is goes first.
        let [first, second] = match from {
            [Some(a), b] => [Some((0, a)), b.as_ref().map(|b| (1, b))],
            [None, b] => [b.as_ref().map(|b| (1, b)), None],
        };
        for (made, from) in [&mut *one, &mut *two].into_iter().zip([first, second]) {
            let Some((_, &Source { pic, vector })) = from else {
                continue;
            };
            let size = [pic.stride >> half, pic.width >> half, pic.height >> half];
            let [x, y] = vector.map(i32::from);
            let plane = &pic.planes[t.plane];
            if half == 0 {
                // Two more at one side of each row and column are looked at, and three at the other.
                let at = [at[0] + (x >> 2) - 2, at[1] + (y >> 2) - 2];
                let s = piece(plane, size, at, W + 5, h + 5, &mut self.outside);
                bright(s, (x & 3) as usize, (y & 3) as usize, made, other, h);
            } else {
                let at = [at[0] + (x >> 3), at[1] + (y >> 3)];
                let s = piece(plane, size, at, W + 1, h + 1, &mut self.outside);
                dull(s, (x & 7) as usize, (y & 7) as usize, made, h);
            }
        }
        let one = &mut one[..h];
        match (scale, first, second) {
            (None, _, None) => {}
            (None, _, Some(_)) => mean(one, whole(two), h),
            (Some(s), _, Some(_)) => {
                let offset = (s.offset[0] + s.offset[1] + 1) >> 1;
                let two = two[..h].as_flattened();
                for (a, b) in one.as_flattened_mut().iter_mut().zip(two) {
                    let v = i32::from(*a) * s.weight[0] + i32::from(*b) * s.weight[1];
                    let v = (v + (1 << s.shift)) >> (s.shift + 1);
                    *a = (v + offset).clamp(0, 255) as u8;
                }
            }
            (Some(s), first, None) => {
                let which = first.map_or(0, |f| f.0);
                let (weight, offset) = (s.weight[which], s.offset[which]);
                let round = (1 << s.shift) >> 1;
                for p in one.as_flattened_mut() {
                    let v = (i32::from(*p) * weight + round) >> s.shift;
                    *p = (v + offset).clamp(0, 255) as u8;
                }
            }
        }
        for (row, made) in out.chunks_mut(stride).zip(one) {
            row[..W].copy_from_slice(made);
        }
    }
}
