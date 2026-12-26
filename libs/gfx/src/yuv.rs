//! Pictures as video has them — the brightness of each pixel (Y), and two colours (Cb, Cr) for each
//! four — made pixels of any size: [`YuvPainter`].
//!
//! Between samples it takes the ones around (bilinear). At its own size a picture is only turned to
//! pixels, which costs a third. All of it is whole numbers in 16 bits, so that a processor does
//! eight at a time; the result is within 2 of 255 of the exact one.
//!
//! What was filmed with the camera on its side is turned upright first, as a copy.

use alloc::vec::Vec;

use crate::{Canvas, Rect, Size};

/// A picture: planes of bytes, from their first shown row on.
#[derive(Clone, Copy)]
pub struct YuvImage<'a> {
    /// Y, Cb and Cr. The colours have half the width and height, rounded up.
    pub planes: [&'a [u8]; 3],
    /// Bytes from one row to the next.
    pub strides: [usize; 3],
    /// Pixels.
    pub size: Size,
    /// The colours are those of BT.709 (HD), not of BT.601.
    pub bt709: bool,
    /// Black is 0 and white 255, not 16 and 235.
    pub full: bool,
    /// Quarter turns to the right (0 to 3) to give it: `size` and the planes are as before them.
    pub turned: u8,
}

impl YuvImage<'_> {
    /// Width and height of a plane.
    fn plane_size(&self, i: usize) -> [usize; 2] {
        let half = i32::from(i > 0);
        [self.size.w, self.size.h].map(|n| ((n + half) >> half).max(0) as usize)
    }

    /// Whether the planes have all their rows.
    fn is_whole(&self) -> bool {
        self.size.w > 0
            && self.size.h > 0
            && (0..3).all(|i| {
                let [w, h] = self.plane_size(i);
                let rows = (h - 1).checked_mul(self.strides[i]);
                w <= self.strides[i] && rows.is_some_and(|n| self.planes[i].len() >= n + w)
            })
    }

    fn row(&self, i: usize, y: usize) -> &[u8] {
        let [w, _] = self.plane_size(i);
        &self.planes[i][y * self.strides[i]..][..w]
    }
}

/// Between which samples an output pixel is: the first of the two, and how much of the second, in
/// 256ths.
#[derive(Clone, Copy)]
struct Place {
    at: u32,
    part: u16,
}

/// The places of `n` output pixels over `from` samples of a plane; `half`: of a colour, that has one
/// for two pixels of the picture, `whole` wide.
fn places(n: i32, whole: i32, from: usize, half: bool, out: &mut Vec<Place>) {
    out.clear();
    let last = from.saturating_sub(1) as i64;
    for i in 0..n as i64 {
        // The middle of the pixel, in 256ths of a sample from the middle of the first.
        let samples = (2 * i + 1) * whole as i64 * 128 / n as i64;
        let v = (if half { samples / 2 } else { samples } - 128).clamp(0, last * 256);
        // The last has none after it: all of it is from the one before the end.
        let at = (v >> 8).min((last - 1).max(0));
        out.push(Place {
            at: at as u32,
            part: (v - at * 256) as u16,
        });
    }
}

/// Paints pictures of the same size again and again, and keeps what it needs for that.
#[derive(Default)]
pub struct YuvPainter {
    /// What the places are for.
    sizes: Option<(Size, Size)>,
    across: [Vec<Place>; 2],
    down: [Vec<Place>; 2],
    /// Rows between two rows of a plane, and stretched to the output's width.
    between: [Vec<u8>; 3],
    wide: [Vec<u8>; 3],
    /// The planes of a picture that had to be turned.
    upright: [Vec<u8>; 3],
}

impl YuvPainter {
    /// Without any size yet.
    pub fn new() -> YuvPainter {
        YuvPainter::default()
    }

    /// Paints `image` over all of `to`, clipped. One whose planes are too short is not painted.
    pub fn paint(&mut self, c: &mut Canvas<'_>, image: &YuvImage<'_>, to: Rect) {
        let clip = c.clip_abs(to);
        if clip.is_empty() || to.is_empty() || !image.is_whole() {
            return;
        }
        if !image.turned.is_multiple_of(4) {
            let mut planes = core::mem::take(&mut self.upright);
            self.paint(c, &upright(image, &mut planes), to);
            self.upright = planes;
            return;
        }
        let abs = c.to_abs(to);
        let (left, right) = (clip.x - abs.x, clip.right() - abs.x);
        let own = to.size() == image.size;
        if !own && self.sizes != Some((image.size, to.size())) {
            for half in 0..2 {
                let [w, h] = image.plane_size(half);
                let (across, down) = (&mut self.across[half], &mut self.down[half]);
                places(to.w, image.size.w, w, half > 0, across);
                places(to.h, image.size.h, h, half > 0, down);
            }
            self.sizes = Some((image.size, to.size()));
        }
        let colours = Colours::new(image.bt709, image.full);
        let columns = left as usize..right as usize;
        for y in clip.y..clip.bottom() {
            let row = (y - abs.y) as usize;
            let out = c.row_mut(y, clip.x, clip.right());
            if own {
                for (i, wide) in self.wide.iter_mut().enumerate().skip(1) {
                    twice(image.row(i, row / 2), wide);
                }
                let [_, u, v] = &self.wide;
                let y = &image.row(0, row)[columns.clone()];
                colours.row(y, &u[columns.clone()], &v[columns.clone()], out);
                continue;
            }
            for i in 0..3 {
                let half = usize::from(i > 0);
                let place = self.down[half][row];
                let at = place.at as usize;
                let [_, h] = image.plane_size(i);
                let rows = [image.row(i, at), image.row(i, (at + 1).min(h - 1))];
                let from = match place.part {
                    0 => rows[0],
                    256 => rows[1],
                    part => {
                        mix(rows, part, &mut self.between[i]);
                        &self.between[i]
                    }
                };
                stretch(from, &self.across[half][columns.clone()], &mut self.wide[i]);
            }
            let [y, u, v] = &self.wide;
            colours.row(y, u, v, out);
        }
    }
}

/// The picture turned as it is to be seen, in these planes.
fn upright<'a>(image: &YuvImage<'_>, planes: &'a mut [Vec<u8>; 3]) -> YuvImage<'a> {
    let turned = image.turned % 4;
    let mut strides = [0; 3];
    for (i, plane) in planes.iter_mut().enumerate() {
        let [w, h] = image.plane_size(i);
        strides[i] = if turned == 2 { w } else { h };
        plane.resize(w * h, 0);
        turn(image.planes[i], image.strides[i], [w, h], turned, plane);
    }
    let Size { w, h } = image.size;
    YuvImage {
        planes: planes.each_ref().map(|p| &p[..]),
        strides,
        size: if turned == 2 {
            image.size
        } else {
            Size::new(h, w)
        },
        turned: 0,
        ..*image
    }
}

/// A plane, `w` samples wide and `h` high, turned to the right `quarters` times (1 to 3).
fn turn(from: &[u8], stride: usize, [w, h]: [usize; 2], quarters: u8, out: &mut [u8]) {
    if quarters == 2 {
        for (y, row) in out.chunks_exact_mut(w).enumerate() {
            let from = &from[(h - 1 - y) * stride..][..w];
            row.iter_mut()
                .zip(from.iter().rev())
                .for_each(|(o, &v)| *o = v);
        }
        return;
    }
    // In squares: a column of a large picture is too long for the processor's cache.
    const SIDE: usize = 16;
    for top in (0..w).step_by(SIDE) {
        for left in (0..h).step_by(SIDE) {
            for y in top..(top + SIDE).min(w) {
                let row = &mut out[y * h..][left..(left + SIDE).min(h)];
                for (x, o) in row.iter_mut().enumerate() {
                    let x = left + x;
                    *o = match quarters {
                        1 => from[(h - 1 - x) * stride + y],
                        _ => from[x * stride + w - 1 - y],
                    };
                }
            }
        }
    }
}

/// Each sample two times.
fn twice(from: &[u8], out: &mut Vec<u8>) {
    out.resize(2 * from.len(), 0);
    for (o, &v) in out.chunks_exact_mut(2).zip(from) {
        (o[0], o[1]) = (v, v);
    }
}

/// A row between two: `part` 256ths of the second.
fn mix([a, b]: [&[u8]; 2], part: u16, out: &mut Vec<u8>) {
    out.resize(a.len(), 0);
    for ((o, &a), &b) in out.iter_mut().zip(a).zip(b) {
        *o = ((u16::from(a) * (256 - part) + u16::from(b) * part + 128) >> 8) as u8;
    }
}

/// A row with a sample at each of these places.
fn stretch(from: &[u8], places: &[Place], out: &mut Vec<u8>) {
    out.resize(places.len(), 0);
    for (o, p) in out.iter_mut().zip(places) {
        let at = p.at as usize;
        let a = u32::from(from[at]);
        let b = from.get(at + 1).map_or(a, |&b| b.into());
        let part = u32::from(p.part);
        *o = ((a * (256 - part) + b * part + 128) >> 8) as u8;
    }
}

/// From Y, Cb and Cr to red, green and blue.
struct Colours {
    /// What Y is multiplied by, in 128ths, and what black is then, in 64ths.
    bright: u16,
    black: i16,
    /// In 64ths: of Cr in red, of Cb and Cr in green, of Cb in blue.
    red: i16,
    green: [i16; 2],
    blue: i16,
}

impl Colours {
    fn new(bt709: bool, full: bool) -> Colours {
        let (red, green, blue) = match (bt709, full) {
            (false, false) => (102, [25, 52], 129),
            (true, false) => (115, [14, 34], 135),
            (false, true) => (90, [22, 46], 113),
            (true, true) => (101, [12, 30], 119),
        };
        Colours {
            bright: if full { 128 } else { 149 },
            black: if full { 0 } else { 16 * 149 / 2 },
            red,
            green,
            blue,
        }
    }

    /// Pixels of a row, opaque. All rows have the same length.
    fn row(&self, y: &[u8], u: &[u8], v: &[u8], out: &mut [u32]) {
        let pixels = out.iter_mut().zip(y).zip(u.iter().zip(v));
        for ((o, &y), (&u, &v)) in pixels {
            let y = ((u16::from(y) * self.bright) >> 1) as i16 - self.black + 32;
            let (u, v) = (i16::from(u) - 128, i16::from(v) - 128);
            // What is too large for 16 bits is brighter than anything: it stays so.
            let clip = |v: i16| (v >> 6).clamp(0, 255) as u32;
            let r = clip(y.saturating_add(self.red * v));
            let g = clip(y - self.green[0] * u - self.green[1] * v);
            let b = clip(y.saturating_add(self.blue * u));
            *o = 0xff00_0000 | r << 16 | g << 8 | b;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Color, Surface};
    use std::vec;

    fn exact([y, u, v]: [u8; 3], bt709: bool, full: bool) -> [f64; 3] {
        let (kr, kb) = if bt709 {
            (0.2126, 0.0722)
        } else {
            (0.299, 0.114)
        };
        let (y, u, v) = (f64::from(y), f64::from(u) - 128.0, f64::from(v) - 128.0);
        let (y, u, v) = match full {
            true => (y / 255.0, u / 255.0, v / 255.0),
            false => ((y - 16.0) / 219.0, u / 224.0, v / 224.0),
        };
        let r = y + 2.0 * (1.0 - kr) * v;
        let b = y + 2.0 * (1.0 - kb) * u;
        let g = (y - kr * r - kb * b) / (1.0 - kr - kb);
        [r, g, b].map(|v| (v * 255.0).clamp(0.0, 255.0))
    }

    #[test]
    fn colours_are_near_the_exact_ones() {
        for (bt709, full) in [(false, false), (true, false), (false, true), (true, true)] {
            let c = Colours::new(bt709, full);
            let mut worst = 0f64;
            for i in 0..17 * 17 * 17 {
                let yuv = [i / 289, i / 17 % 17, i % 17].map(|v| (v * 16).min(255) as u8);
                let mut out = [0];
                c.row(&yuv[..1], &yuv[1..2], &yuv[2..], &mut out);
                assert_eq!(out[0] >> 24, 255);
                let got = [16, 8, 0].map(|s| f64::from(out[0] >> s & 255));
                for (g, w) in got.iter().zip(exact(yuv, bt709, full)) {
                    worst = worst.max((g - w).abs());
                }
            }
            assert!(worst < 2.0, "{bt709} {full}: {worst}");
        }
        let mut out = [0; 2];
        Colours::new(true, false).row(&[16, 235], &[128; 2], &[128; 2], &mut out);
        assert_eq!(out, [0xff00_0000, 0xffff_ffff]);
    }

    /// A picture that is brighter to the right and redder downwards, with rows longer than it is.
    fn slope(w: i32, h: i32) -> [vec::Vec<u8>; 3] {
        let (cw, ch) = ((w + 1) / 2, (h + 1) / 2);
        let y = (0..(w + 5) * h).map(|i| match i % (w + 5) {
            x if x < w => (16 + x * 219 / (w - 1).max(1)) as u8,
            _ => 0,
        });
        let v = (0..cw * ch).map(|i| (128 + i / cw * 100 / (ch - 1).max(1)) as u8);
        [y.collect(), vec![128; (cw * ch) as usize], v.collect()]
    }

    fn image(planes: &[vec::Vec<u8>; 3], w: i32, h: i32) -> YuvImage<'_> {
        let half = (w as usize).div_ceil(2);
        YuvImage {
            planes: [&planes[0], &planes[1], &planes[2]],
            strides: [w as usize + 5, half, half],
            size: Size::new(w, h),
            bt709: false,
            full: false,
            turned: 0,
        }
    }

    /// Turned, each pixel is where it has to be, at its own size and at others.
    #[test]
    fn turned_upright() {
        // Larger than a square of `turn`, and not a multiple of it.
        let (w, h) = (44, 38);
        let some = |n: i32, k: i32| (0..n).map(move |i| (i * k % 199 + 30) as u8).collect();
        let planes: [vec::Vec<u8>; 3] =
            [some((w + 5) * h, 7), some(22 * 19, 11), some(22 * 19, 13)];
        let mut p = YuvPainter::new();
        let mut paint = |turned: u8, to: Size| {
            let image = YuvImage {
                turned,
                ..image(&planes, w, h)
            };
            let mut s = Surface::new(to.w, to.h);
            p.paint(&mut s.canvas(), &image, Rect::new(0, 0, to.w, to.h));
            s
        };
        let same = paint(0, Size::new(w, h));
        for turned in 1..=4 {
            let to = if turned % 2 == 0 {
                Size::new(w, h)
            } else {
                Size::new(h, w)
            };
            let s = paint(turned, to);
            for y in 0..h {
                for x in 0..w {
                    let (x1, y1) = match turned {
                        1 => (h - 1 - y, x),
                        2 => (w - 1 - x, h - 1 - y),
                        3 => (y, w - 1 - x),
                        _ => (x, y),
                    };
                    assert_eq!(s.pixel(x1, y1), same.pixel(x, y), "{turned}: {x} {y}");
                }
            }
        }
        // Twice as large, on its side: its corners.
        let large = paint(0, Size::new(2 * w, 2 * h));
        let turned = paint(1, Size::new(2 * h, 2 * w));
        for (x, y) in [
            (0, 0),
            (2 * w - 1, 0),
            (0, 2 * h - 1),
            (2 * w - 1, 2 * h - 1),
        ] {
            assert_eq!(turned.pixel(2 * h - 1 - y, x), large.pixel(x, y), "{x} {y}");
        }
    }

    #[test]
    fn any_size_keeps_the_picture() {
        let mut p = YuvPainter::new();
        for (w, h) in [(32, 24), (33, 23), (2, 2), (1, 1)] {
            let planes = slope(w, h);
            for (tw, th) in [(w, h), (2 * w, 2 * h), (77, 50), (9, 7), (1, 1)] {
                let mut s = Surface::new(tw, th);
                p.paint(
                    &mut s.canvas(),
                    &image(&planes, w, h),
                    Rect::new(0, 0, tw, th),
                );
                let at = |x: i32, y: i32| s.pixel(x, y).unwrap();
                let green = |x: i32| at(x, 0) >> 8 & 255;
                assert!(
                    (1..tw).all(|x| green(x) >= green(x - 1)),
                    "{w} {h} {tw} {th}"
                );
                let red = |y: i32| at(0, y) >> 16 & 255;
                assert!((1..th).all(|y| red(y) >= red(y - 1)), "{w} {h} {tw} {th}");
                if tw >= w && w > 1 {
                    assert!(green(0) < 3 && green(tw - 1) > 250, "{w} {h} {tw} {th}");
                }
                assert!((0..th).all(|y| (0..tw).all(|x| at(x, y) >> 24 == 255)));
            }
        }
    }

    /// Only the clip is painted, and it is the same as without one.
    #[test]
    fn clipped() {
        let planes = slope(32, 24);
        let image = image(&planes, 32, 24);
        let mut p = YuvPainter::new();
        for to in [
            Rect::new(-7, -5, 32, 24),
            Rect::new(-10, 3, 70, 45),
            Rect::new(60, 60, 9, 9),
        ] {
            let (mut whole, mut part) = (Surface::new(60, 50), Surface::new(60, 50));
            p.paint(&mut whole.canvas(), &image, to);
            let mut c = part.canvas();
            c.clear(Color(0x1234_5678));
            c.set_clip(Rect::new(9, 4, 20, 17));
            p.paint(&mut c, &image, to);
            for y in 0..50 {
                for x in 0..60 {
                    let inside = (9..29).contains(&x) && (4..21).contains(&y);
                    let inside = inside && to.contains(crate::Point::new(x, y));
                    let want = if inside {
                        whole.pixel(x, y)
                    } else {
                        Some(0x1234_5678)
                    };
                    assert_eq!(part.pixel(x, y), want, "{x} {y}");
                }
            }
        }
    }

    /// Planes that are too short, or no size at all, paint nothing.
    #[test]
    fn nothing_to_paint() {
        let planes = slope(32, 24);
        let mut p = YuvPainter::new();
        let mut s = Surface::new(8, 8);
        let good = image(&planes, 32, 24);
        let short = YuvImage {
            planes: [&planes[0][..700], &planes[1], &planes[2]],
            ..good
        };
        let none = YuvImage {
            size: Size::new(0, 0),
            ..good
        };
        for i in [short, none] {
            p.paint(&mut s.canvas(), &i, Rect::new(0, 0, 8, 8));
        }
        p.paint(&mut s.canvas(), &good, Rect::new(0, 0, 0, 8));
        assert!(s.pixels().iter().all(|p| *p == 0));
    }
}
