use std::string::ToString;
use std::vec::Vec;

use sora_gfx::{Size, Surface};
use sora_proto::BUILTIN_WALLPAPERS;

use super::*;

/// Made by libs/jpeg/tests/make.py: 45 × 37.
const JPEG: &[u8] = include_bytes!("../../jpeg/tests/pictures/420.jpg");
const PROGRESSIVE: &[u8] = include_bytes!("../../jpeg/tests/pictures/progressive.jpg");
const ON_ITS_SIDE: &[u8] = include_bytes!("../../jpeg/tests/pictures/turned.jpg");

const ROOM: u64 = 64 << 20;

fn differ(a: &Surface<'_>, b: &Surface<'_>) -> f64 {
    let n: u64 = a
        .pixels()
        .iter()
        .zip(b.pixels())
        .flat_map(|(a, b)| {
            [16, 8, 0].map(|s| ((a >> s & 255) as i64 - (b >> s & 255) as i64).unsigned_abs())
        })
        .sum();
    n as f64 / (3 * a.pixels().len()) as f64
}

fn luma(s: &Surface<'_>) -> f64 {
    let n: u64 = s
        .pixels()
        .iter()
        .map(|p| ((p >> 16 & 255) * 299 + (p >> 8 & 255) * 587 + (p & 255) * 114) as u64)
        .sum();
    n as f64 / 1000.0 / s.pixels().len() as f64
}

#[test]
fn every_built_in_one_is_opaque_the_same_every_time_and_its_own() {
    let size = Size::new(160, 100);
    let mut all: Vec<Surface<'static>> = Vec::new();
    for id in BUILTIN_WALLPAPERS {
        for dark in [false, true] {
            let a = builtin(id, size, dark);
            assert_eq!(a.size(), size);
            assert!(a.pixels().iter().all(|p| p >> 24 == 255), "{id}");
            assert_eq!(a.pixels(), builtin(id, size, dark).pixels(), "{id}");
            // White text shows on the dark ones, black on the light ones.
            let l = luma(&a);
            assert!(if dark { l < 90.0 } else { l > 160.0 }, "{id} {dark}: {l}");
            for b in &all {
                assert!(differ(&a, b) > 3.0, "{id} {dark} looks like another one");
            }
            all.push(a);
        }
    }
    // An id that does not exist: the default.
    assert_eq!(
        builtin("lagoon", size, true).pixels(),
        builtin(BUILTIN_WALLPAPERS[0], size, true).pixels()
    );
}

#[test]
fn built_in_ones_are_drawn_at_any_size() {
    for (w, h) in [
        (1, 1),
        (1, 300),
        (300, 1),
        (3, 2),
        (7, 5),
        (64, 64),
        (333, 77),
        (77, 333),
        (0, 0),
    ] {
        for id in BUILTIN_WALLPAPERS {
            let s = builtin(id, Size::new(w, h), w % 2 == 0);
            assert_eq!(s.size(), Size::new(w.max(1), h.max(1)), "{id}");
            assert!(s.pixels().iter().all(|p| p >> 24 == 255), "{id} {w}x{h}");
        }
    }
}

#[test]
fn built_in_ones_look_the_same_large_and_small() {
    for id in BUILTIN_WALLPAPERS {
        let large = builtin(id, Size::new(1280, 720), true);
        let small = builtin(id, Size::new(320, 180), true);
        let scaled = sora_gfx::resample::cover(&large.view(), small.size());
        let d = differ(&small, &scaled);
        assert!(d < 6.0, "{id}: {d}");
    }
}

#[test]
fn soft_light_has_no_bands_and_no_seams() {
    // A slow ramp: dithered, so along a row the level goes up and down between neighbours, and
    // its average follows the ramp within a small part of a level.
    let s = paint::field(Size::new(1024, 256), |x, _| [x / 64.0 + 20.0, 100.0, 255.0]);
    for (y, row) in s.pixels().chunks(1024).enumerate() {
        assert!(
            row.iter().all(|p| p & 0xffff == 0x64ff),
            "{y}: constant light stays constant"
        );
    }
    for x0 in (0..1024 - 32).step_by(8) {
        let mut sum = 0.0;
        for y in 0..32 {
            for x in x0..x0 + 32 {
                sum += (s.pixels()[y * 1024 + x] >> 16 & 255) as f32;
            }
        }
        let (got, want) = (sum / 1024.0, (x0 as f32 + 15.5) / 64.0 + 20.0);
        assert!((got - want).abs() < 0.08, "{x0}: {got} {want}");
    }
    // Light over what a pixel holds is cut, not wrapped.
    let s = paint::field(Size::new(100, 40), |x, y| {
        [900.0, -300.0, x * 40.0 - y * 90.0]
    });
    assert!(s.pixels().iter().all(|p| p >> 8 == 0xffff00));
}

#[test]
fn the_functions_of_numbers_are_close_enough() {
    let near = |a: f32, b: f32, e: f32| assert!((a - b).abs() <= e, "{a} {b}");
    for i in -4000..4000 {
        let x = i as f32 / 100.0;
        near(maths::floor(x), x.floor(), 0.0);
        near(maths::sin(x), x.sin(), 0.002);
        near(maths::sqrt(x.abs()), x.abs().sqrt(), 0.001 * x.abs().sqrt());
        near(maths::exp(x), x.exp(), 0.0008 * x.exp());
    }
    assert_eq!((maths::sqrt(-1.0), maths::sqrt(0.0)), (0.0, 0.0));
    assert!(maths::exp(-1e9) < 1e-30 && maths::exp(1e9).is_finite());
}

#[test]
fn the_dither_adds_at_most_one_level() {
    for v in [0u32, 1, 2, 127, 128, 254, 255] {
        for a in [0u8, 1] {
            for (r, g, b, al) in [(v, 255 - v, v / 2, 0), (255, v, 255, 255), (v, v, v, 7)] {
                let p = al << 24 | r << 16 | g << 8 | b;
                let up = |c: u32| (c as u8).saturating_add(a) as u32;
                let want = 0xff00_0000 | up(r) << 16 | up(g) << 8 | up(b);
                assert_eq!(
                    drawings::dither_px(p, a as u32 * 0x01_0101),
                    want,
                    "{p:08x} +{a}"
                );
            }
        }
    }
}

#[test]
fn titles_and_order() {
    assert_eq!(title("orbit"), "Orbit");
    assert_eq!(
        title("/data/wallpapers/Praia é 2.final.jpg"),
        "Praia é 2.final"
    );
    assert_eq!(title(""), "");
    let mut v = ["b.png", "B.png", "a.png", "Z.png", "Á.png", "a 10.png"];
    v.sort_by(|a, b| by_name(a, b));
    assert_eq!(v, ["a 10.png", "a.png", "B.png", "b.png", "Z.png", "Á.png"]);
}

/// A PNG file of `w` × `h` pixels, `0xAARRGGBB` not premultiplied.
fn png(w: u32, h: u32, interlaced: bool, f: impl Fn(u32, u32) -> u32) -> Vec<u8> {
    let mut raw = Vec::new();
    let passes: &[(u32, u32, u32, u32)] = if interlaced {
        &[
            (0, 0, 8, 8),
            (4, 0, 8, 8),
            (0, 4, 4, 8),
            (2, 0, 4, 4),
            (0, 2, 2, 4),
            (1, 0, 2, 2),
            (0, 1, 1, 2),
        ]
    } else {
        &[(0, 0, 1, 1)]
    };
    for &(x0, y0, dx, dy) in passes {
        if x0 >= w {
            continue;
        }
        for y in (y0..h).step_by(dy as usize) {
            raw.push(0);
            for x in (x0..w).step_by(dx as usize) {
                raw.extend(f(x, y).rotate_left(8).to_be_bytes());
            }
        }
    }
    let mut out = sora_png::SIGNATURE.to_vec();
    let mut chunk = |kind: &[u8], data: &[u8]| {
        out.extend((data.len() as u32).to_be_bytes());
        let at = out.len();
        out.extend(kind);
        out.extend(data);
        let crc = sora_flate::crc32::crc32(&out[at..]);
        out.extend(crc.to_be_bytes());
    };
    let mut head = Vec::new();
    head.extend(w.to_be_bytes());
    head.extend(h.to_be_bytes());
    head.extend([8, 6, 0, 0, interlaced as u8]);
    chunk(b"IHDR", &head);
    chunk(
        b"IDAT",
        &sora_flate::zlib::compress(&raw, sora_flate::deflate::Level::default()),
    );
    chunk(b"IEND", &[]);
    out
}

#[test]
fn a_picture_covers_the_screen_and_is_cut_evenly() {
    // Twice as wide as the screen's shape: the outer quarters are cut.
    let p = png(80, 20, false, |x, _| match x {
        0..20 => 0xffff0000,
        20..60 => 0xff00ff00,
        _ => 0xff0000ff,
    });
    let s = picture(&p, Size::new(40, 20), 0, ROOM).unwrap();
    assert_eq!(s.size(), Size::new(40, 20));
    assert!(s.pixels().iter().all(|&p| p == 0xff00ff00));
    // Its own size: the same pixels.
    let s = picture(&p, Size::new(80, 20), 0, ROOM).unwrap();
    assert_eq!(
        [0, 19, 20, 59, 60, 79].map(|x| s.pixels()[x]),
        [
            0xffff0000, 0xffff0000, 0xff00ff00, 0xff00ff00, 0xff0000ff, 0xff0000ff
        ]
    );
    // JPEG, whatever its form.
    let (a, b) = (
        picture(JPEG, Size::new(100, 60), 0, ROOM).unwrap(),
        picture(PROGRESSIVE, Size::new(100, 60), 0, ROOM).unwrap(),
    );
    assert_eq!(a.pixels(), b.pixels());
    assert!(a.pixels().iter().all(|p| p >> 24 == 255));
}

#[test]
fn transparent_parts_show_the_ground() {
    let p = png(
        2,
        1,
        false,
        |x, _| if x == 0 { 0x00ffffff } else { 0x80ffffff },
    );
    let s = picture(&p, Size::new(2, 1), 0xff102030, ROOM).unwrap();
    assert_eq!(s.pixels()[0], 0xff102030);
    let half = s.pixels()[1];
    assert!(
        half >> 24 == 255 && (0x86..=0x89).contains(&(half >> 16 & 255)),
        "{half:08x}"
    );
}

#[test]
fn a_picture_taken_on_its_side_is_turned() {
    assert_eq!(picture_size(ON_ITS_SIDE), Ok((37, 45)));
    assert_eq!(picture_size(JPEG), Ok((45, 37)));
    let flat = picture(JPEG, Size::new(45, 37), 0, ROOM).unwrap();
    let up = picture(ON_ITS_SIDE, Size::new(37, 45), 0, ROOM).unwrap();
    // Orientation 6: a quarter turn clockwise. The top left goes to the top right.
    for (x, y) in [(0, 0), (44, 0), (0, 36), (28, 15), (11, 20)] {
        assert_eq!(up.pixel(36 - y, x), flat.pixel(x, y), "{x},{y}");
    }
}

#[test]
fn every_orientation_puts_the_corners_where_they_belong() {
    // The four corners of what is stored, and where each orientation shows them: the stored
    // first row is the visual top (1), top mirrored (2), bottom mirrored (3), bottom (4), left
    // (5), right (6), right mirrored (7), left mirrored (8).
    let stored = |w: i32, h: i32| {
        let mut s = Surface::new(w, h);
        for (i, p) in s.pixels_mut().iter_mut().enumerate() {
            *p = i as u32;
        }
        s
    };
    let (w, h) = (37, 23);
    for o in 1..=8u8 {
        let s = turned(stored(w, h), o);
        let (tw, th) = if o >= 5 { (h, w) } else { (w, h) };
        assert_eq!(s.size(), Size::new(tw, th));
        for y in 0..h {
            for x in 0..w {
                let (tx, ty) = match o {
                    1 => (x, y),
                    2 => (w - 1 - x, y),
                    3 => (w - 1 - x, h - 1 - y),
                    4 => (x, h - 1 - y),
                    5 => (y, x),
                    6 => (h - 1 - y, x),
                    7 => (h - 1 - y, w - 1 - x),
                    _ => (y, w - 1 - x),
                };
                assert_eq!(
                    s.pixel(tx, ty),
                    Some((y * w + x) as u32),
                    "orientation {o}, {x},{y}"
                );
            }
        }
    }
}

#[test]
fn what_is_no_picture_is_said() {
    let e = |data: &[u8], room| {
        picture(data, Size::new(40, 30), 0, room)
            .err()
            .map(|e| e.to_string())
            .unwrap_or_default()
    };
    assert_eq!(e(b"GIF89a", ROOM), "neither a PNG nor a JPEG picture");
    assert_eq!(e(b"", ROOM), "neither a PNG nor a JPEG picture");
    assert_eq!(e(&JPEG[..JPEG.len() / 2], ROOM), "the file is cut short");
    assert_eq!(
        e(&png(8, 8, false, |_, _| !0)[..60], ROOM),
        "the file is cut short"
    );
    assert_eq!(picture_size(b"GIF89a"), Err(Error::Unknown));
    // Pictures that need memory are refused when there is none; the others are not.
    let (plain, interlaced) = (
        png(64, 64, false, |_, _| !0),
        png(64, 64, true, |x, y| 0xff000000 | (x * y)),
    );
    assert_eq!(e(&plain, 0), "");
    assert_eq!(e(JPEG, 0), "");
    assert_eq!(e(&interlaced, 64 * 64 * 4), "");
    assert_eq!(e(&interlaced, 64 * 64 * 4 - 1), "picture too large");
    assert_eq!(e(PROGRESSIVE, 0), "picture too large");
    // A header that promises a huge picture.
    let huge = png(70_000, 1, false, |_, _| !0);
    assert_eq!(e(&huge, ROOM), "picture too large");
}

/// Damaged pictures are errors or odd pictures, never panics.
#[test]
fn damaged_pictures_never_panic() {
    let files = [
        png(33, 17, false, |x, y| (x * 1_000_003) ^ (y << 9)),
        png(33, 17, true, |x, y| (x * 77) ^ y),
        JPEG.to_vec(),
        PROGRESSIVE.to_vec(),
        ON_ITS_SIDE.to_vec(),
    ];
    let mut x = 0x2545_f491_4f6c_dd1du64;
    let mut next = |n: usize| {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        (x >> 16) as usize % n
    };
    for i in 0..400 {
        let mut f = files[i % files.len()].clone();
        for _ in 0..1 + next(4) {
            let at = next(f.len());
            f[at] = next(256) as u8;
        }
        if next(4) == 0 {
            f.truncate(next(f.len()));
        }
        if let Ok(s) = picture(&f, Size::new(31, 21), 0, 1 << 20) {
            assert!(s.pixels().iter().all(|p| p >> 24 == 255));
        }
    }
}
