use std::string::String;
use std::vec::Vec;

use super::*;
use crate::bits::Bits;

macro_rules! pictures {
    ($($name:literal),*) => { [$(($name, include_bytes!(concat!("../tests/pictures/", $name, ".jpg")).as_slice())),*] };
}

/// Made by `tests/make.py`.
const PICTURES: [(&str, &[u8]); 18] = pictures![
    "444",
    "422",
    "420",
    "440",
    "411",
    "410",
    "grey",
    "rgb",
    "restart",
    "best",
    "worst",
    "progressive",
    "progressive-restart",
    "progressive-grey",
    "progressive-odd",
    "one-by-one",
    "cmyk",
    "turned"
];
/// The sums of the pixels the reference decoder sees.
const SUMS: &str = include_str!("../tests/pictures/sums.txt");

fn picture(name: &str) -> &'static [u8] {
    PICTURES.iter().find(|p| p.0 == name).unwrap().1
}

fn sum(px: &[u32]) -> String {
    let mut h = 0xcbf2_9ce4_8422_2325u64;
    for p in px {
        for b in &p.to_be_bytes()[1..] {
            h = (h ^ *b as u64).wrapping_mul(0x100_0000_01b3);
        }
    }
    std::format!("{h:016x}")
}

fn all(data: &[u8]) -> Result<(Info, Vec<u32>), Error> {
    decode(data, Limits::default())
}

#[test]
fn every_form_gives_the_pixels_of_the_reference_decoder() {
    let mut n = 0;
    for l in SUMS.lines() {
        let (name, want) = l.split_once(' ').unwrap();
        let (info, px) = all(picture(name)).unwrap_or_else(|e| panic!("{name}: {e}"));
        assert_eq!(
            (info.width, info.height, info.orientation),
            (45, 37, 1),
            "{name}"
        );
        assert_eq!(info.progressive, name.starts_with("progressive"), "{name}");
        assert_eq!(
            info.components,
            if name.contains("grey") { 1 } else { 3 },
            "{name}"
        );
        assert_eq!(px.len(), 45 * 37, "{name}");
        assert!(px.iter().all(|p| p >> 24 == 255), "{name}");
        assert_eq!(sum(&px), want, "{name}");
        assert_eq!(read_info(picture(name)), Ok(info), "{name}");
        n += 1;
    }
    assert_eq!(n, 16);
}

#[test]
fn rows_come_once_each_in_order() {
    for (name, data) in PICTURES {
        let (info, px) = all(data).unwrap();
        let mut next = 0;
        decode_rows(data, Limits::default(), |y, row| {
            assert_eq!(y, next, "{name}");
            assert_eq!(
                row,
                &px[y as usize * info.width as usize..][..info.width as usize],
                "{name}"
            );
            next += 1;
        })
        .unwrap();
        assert_eq!(next, info.height, "{name}");
    }
}

#[test]
fn four_inks_make_the_colours_of_the_picture() {
    // The same picture stored in RGB and in inks: close everywhere on average.
    let (info, inks) = all(picture("cmyk")).unwrap();
    assert_eq!(info.components, 4);
    let (_, rgb) = all(picture("best")).unwrap();
    let diff: u64 = inks
        .iter()
        .zip(&rgb)
        .flat_map(|(a, b)| {
            [16, 8, 0].map(|s| ((a >> s & 255) as i64 - (b >> s & 255) as i64).unsigned_abs())
        })
        .sum();
    assert!(
        diff / (3 * rgb.len() as u64) < 16,
        "{}",
        diff / (3 * rgb.len() as u64)
    );
    // One ink over black, both ways round.
    for (ink, black, want) in [
        (255, 255, 255),
        (0, 255, 0),
        (255, 0, 0),
        (128, 128, 64),
        (255, 77, 77),
        (77, 255, 77),
    ] {
        assert_eq!(output::through(ink, black), want, "{ink} {black}");
    }
}

#[test]
fn the_camera_on_its_side_is_told() {
    assert_eq!(read_info(picture("turned")).unwrap().orientation, 6);
    assert_eq!(all(picture("turned")).unwrap().0.orientation, 6);
    // Both byte orders, a tag after others, and nonsense.
    let tiff = |le: bool, tag: u16, kind: u16, v: u16| {
        let mut t = Vec::new();
        let w =
            |t: &mut Vec<u8>, v: u16| t.extend(if le { v.to_le_bytes() } else { v.to_be_bytes() });
        t.extend(if le { b"II" } else { b"MM" });
        w(&mut t, 42);
        t.extend(if le {
            10u32.to_le_bytes()
        } else {
            10u32.to_be_bytes()
        });
        w(&mut t, 0);
        w(&mut t, 2);
        for (tag, kind, v) in [(0x010f, 2, 0), (tag, kind, v)] {
            w(&mut t, tag);
            w(&mut t, kind);
            t.extend(if le {
                1u32.to_le_bytes()
            } else {
                1u32.to_be_bytes()
            });
            w(&mut t, v);
            w(&mut t, 0);
        }
        t
    };
    for le in [true, false] {
        for v in 1..=8 {
            assert_eq!(orientation(&tiff(le, 0x0112, 3, v)), Some(v as u8));
        }
        assert_eq!(orientation(&tiff(le, 0x0112, 3, 0)), None);
        assert_eq!(orientation(&tiff(le, 0x0112, 3, 9)), None);
        assert_eq!(orientation(&tiff(le, 0x0112, 4, 6)), None);
        assert_eq!(orientation(&tiff(le, 0x0113, 3, 6)), None);
        let whole = tiff(le, 0x0112, 3, 6);
        for n in 0..whole.len() - 2 {
            assert_eq!(orientation(&whole[..n]), None, "{n}");
        }
    }
    // A directory at the end of the address space.
    let mut far = tiff(true, 0x0112, 3, 6);
    far[4..8].fill(0xff);
    assert_eq!(orientation(&far), None);
}

#[test]
fn a_cut_file_is_an_error() {
    for (name, data) in PICTURES {
        // Up to the last marker, and in the middle of it.
        for n in 0..data.len() - 2 {
            let r = all(&data[..n]);
            if n < 3 {
                assert!(
                    matches!(r, Err(Error::Truncated)),
                    "{name} cut at {n}: {r:?}"
                );
            }
            // Sequential pictures end with their last block, whatever comes after it; the last
            // byte may hold nothing but padding.
            let whole = !name.starts_with("progressive") && n + 3 >= data.len();
            assert!(r.is_err() || whole, "{name} cut at {n} of {}", data.len());
        }
    }
}

#[test]
fn no_end_marker_is_needed_after_the_last_block() {
    for name in ["420", "grey", "restart", "one-by-one"] {
        let data = picture(name);
        assert_eq!(
            all(&data[..data.len() - 2]).unwrap().1,
            all(data).unwrap().1,
            "{name}"
        );
    }
    let data = picture("progressive");
    assert_eq!(all(&data[..data.len() - 2]), Err(Error::Truncated));
}

#[test]
fn padding_around_markers_is_skipped() {
    let data = picture("420");
    let mut v = data[..2].to_vec();
    v.extend([0xff, 0xff, 0xff]);
    v.extend(&data[2..data.len() - 2]);
    v.extend([0, 0, 7]);
    v.extend(&data[data.len() - 2..]);
    assert_eq!(all(&v).unwrap().1, all(data).unwrap().1);
}

/// `data` with the bytes at `at` changed.
fn with(data: &[u8], at: usize, new: &[u8]) -> Vec<u8> {
    let mut v = data.to_vec();
    v[at..at + new.len()].copy_from_slice(new);
    v
}

/// Where the first marker `code` is.
fn marker(data: &[u8], code: u8) -> usize {
    data.windows(2).position(|w| w == [0xff, code]).unwrap()
}

#[test]
fn what_is_not_read_is_named() {
    assert_eq!(all(b""), Err(Error::Truncated));
    assert_eq!(all(b"\xff"), Err(Error::Truncated));
    assert_eq!(all(b"\x89PNG\r\n\x1a\n"), Err(Error::NotJpeg));
    assert!(is_jpeg(picture("420")) && !is_jpeg(b"\xff\xd8") && !is_jpeg(b"\x89PNG"));
    let data = picture("420");
    let sof = marker(data, 0xc0);
    for (code, why) in [
        (0xc3, "lossless"),
        (0xc5, "hierarchical"),
        (0xc9, "arithmetic coding"),
        (0xca, "arithmetic coding"),
    ] {
        assert_eq!(
            all(&with(data, sof + 1, &[code])),
            Err(Error::Unsupported(why))
        );
    }
    assert_eq!(
        all(&with(data, sof + 4, &[12])),
        Err(Error::Unsupported("more than 8 bits a sample"))
    );
    assert_eq!(
        all(&with(data, sof + 5, &[0, 0])),
        Err(Error::Unsupported("the height is given after the picture"))
    );
    assert_eq!(
        all(&with(data, sof + 7, &[0, 0])),
        Err(Error::Invalid("picture size"))
    );
    // Three across with two across: no whole number of samples.
    let odd = with(&with(data, sof + 11, &[0x31]), sof + 14, &[0x21]);
    assert_eq!(all(&odd), Err(Error::Unsupported("the chroma subsampling")));
    // Two channels.
    let mut two = data.to_vec();
    two[sof + 3] -= 3;
    two[sof + 9] = 2;
    two.drain(sof + 16..sof + 19);
    assert_eq!(
        all(&two),
        Err(Error::Unsupported("the number of colour channels"))
    );
}

#[test]
fn the_size_is_checked_before_the_work() {
    let small = Limits {
        max_pixels: 45 * 37 - 1,
        ..Limits::default()
    };
    let big = Limits {
        max_pixels: 45 * 37,
        ..Limits::default()
    };
    for name in ["420", "progressive"] {
        assert_eq!(decode(picture(name), small), Err(Error::TooLarge));
        assert!(decode(picture(name), big).is_ok());
    }
    // 45 × 37 in units of 16 × 16 is 3 × 3 of six blocks of 128 bytes.
    let memory = |m| Limits {
        max_memory: m,
        ..Limits::default()
    };
    assert_eq!(
        decode(picture("progressive"), memory(3 * 3 * 6 * 128 - 1)),
        Err(Error::TooLarge)
    );
    assert!(decode(picture("progressive"), memory(3 * 3 * 6 * 128)).is_ok());
    assert!(decode(picture("420"), memory(0)).is_ok());
    // A header that promises more than the sides allowed.
    let data = picture("420");
    let sof = marker(data, 0xc0);
    assert_eq!(
        all(&with(data, sof + 5, &[0x40, 0x01])),
        Err(Error::TooLarge)
    );
}

#[test]
fn scans_must_follow_from_each_other() {
    let data = picture("progressive");
    let sos = marker(data, 0xda);
    // The scan again (its bytes up to the next segment): the same bits twice.
    let end = sos
        + 2
        + data[sos + 2..]
            .windows(2)
            .position(|w| w[0] == 0xff && !matches!(w[1], 0 | 0xd0..=0xd7))
            .unwrap();
    let mut twice = data[..end].to_vec();
    twice.extend(&data[sos..]);
    assert_eq!(
        all(&twice),
        Err(Error::Invalid("the scans are out of order"))
    );
    // Only the flat colours, and the end: a picture without detail.
    let mut flat = data[..end].to_vec();
    flat.extend([0xff, 0xd9]);
    assert!(all(&flat).is_ok());
    // No scan at all.
    let mut none = data[..sos].to_vec();
    none.extend([0xff, 0xd9]);
    assert_eq!(all(&none), Err(Error::Invalid("no picture data")));
    // One channel's scans are missing.
    let data = picture("one-by-one");
    let sos = marker(data, 0xda);
    let end = sos
        + 2
        + data[sos + 2..]
            .windows(2)
            .position(|w| w[0] == 0xff && w[1] != 0)
            .unwrap();
    let mut one = data[..end].to_vec();
    one.extend([0xff, 0xd9]);
    assert_eq!(
        all(&one),
        Err(Error::Invalid("a colour channel is missing"))
    );
}

#[test]
fn restart_markers_must_be_the_expected_ones() {
    let data = picture("restart");
    let at = marker(data, 0xd1);
    assert_eq!(
        all(&with(data, at + 1, &[0xd2])),
        Err(Error::Invalid("restart marker"))
    );
    // A unit lost: the marker comes too early, or data is left before it.
    let mut v = data.to_vec();
    v.drain(at - 6..at);
    assert!(all(&v).is_err());
}

#[test]
fn huffman_tables_that_do_not_fit_are_refused() {
    let mut counts = [0u8; 16];
    counts[0] = 2;
    assert!(Huffman::new(&counts, &[1, 2]).is_some());
    counts[1] = 1;
    assert!(Huffman::new(&counts, &[1, 2, 3]).is_none());
    // Codes of 1 to 16 bits, each found, and one that does not exist.
    let counts = [1u8; 16];
    let values: Vec<u8> = (100..116).collect();
    let t = Huffman::new(&counts, &values).unwrap();
    for len in 1..=16u32 {
        let code = ((1u32 << len) - 2) << (32 - len);
        let mut data = Vec::new();
        for b in code.to_be_bytes() {
            data.push(b);
            if b == 0xff {
                data.push(0);
            }
        }
        data.extend([0; 8]);
        let mut b = Bits::new(&data, 0);
        assert_eq!(t.decode(&mut b), Ok(99 + len as u8), "{len}");
    }
    let mut b = Bits::new(&[0xff, 0, 0xff, 0, 0, 0, 0, 0], 0);
    assert_eq!(t.decode(&mut b), Err(Error::Invalid("Huffman code")));
}

#[test]
fn bits_stop_at_a_marker() {
    // 0xff 0x00 is one byte of ones; 0xff 0xd9 ends the data.
    let data = [0xa5, 0xff, 0x00, 0x0f, 0xff, 0xd9, 0x55, 0x55, 0x55, 0x55];
    let mut b = Bits::new(&data, 0);
    assert_eq!(b.number(8), 0xa5);
    assert_eq!(b.number(16), 0xff0f);
    assert_eq!(b.check(), Ok(()));
    assert_eq!(b.position(), 4);
    assert!(!b.bit());
    assert_eq!(
        b.check(),
        Err(Error::Invalid("the picture data ends early"))
    );
    assert_eq!(b.number(16), 0);
    // The numbers JPEG stores: a first 0 bit means negative.
    let mut b = Bits::new(&[0b0100_0110, 0b1100_0111, 0, 0], 0);
    assert_eq!(
        [1, 1, 2, 2, 2, 2, 3, 3].map(|n| b.signed(n)),
        [-1, 1, -3, -2, 2, 3, -7, 7]
    );
}

/// Pseudo-random numbers.
struct Rng(u64);

impl Rng {
    fn next(&mut self, n: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 16) as usize % n
    }
}

/// Damaged files are errors or odd pictures, never panics (built with overflow checks).
/// `ROUNDS` and `SEED` in the environment change how many and which.
#[test]
fn damaged_files_never_panic() {
    let env = |k: &str, d: u64| {
        std::env::var(k)
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or(d)
    };
    let mut rng = Rng((env("SEED", 1) * 0x9e37_79b9_7f4a_7c15) | 1);
    let limits = Limits {
        max_pixels: 1 << 20,
        max_memory: 8 << 20,
    };
    let (mut ok, mut bad) = (0, 0);
    for _ in 0..env("ROUNDS", 60) {
        for (_, data) in PICTURES {
            let mut v = data.to_vec();
            for _ in 0..1 + rng.next(4) {
                let at = rng.next(v.len());
                match rng.next(6) {
                    0 => v[at] ^= 1 << rng.next(8),
                    1 => v[at] = rng.next(256) as u8,
                    2 => v[at] = 0xff,
                    3 => {
                        let n = rng.next(20).min(v.len() - at);
                        v.drain(at..at + n);
                    }
                    4 => {
                        let from = rng.next(v.len());
                        let part = v[from..(from + rng.next(40)).min(v.len())].to_vec();
                        v.splice(at..at, part);
                    }
                    _ => v.truncate(at + 1),
                }
                if v.is_empty() {
                    v.push(0xff);
                }
            }
            match decode(&v, limits) {
                Ok((i, px)) => {
                    assert_eq!(px.len(), i.width as usize * i.height as usize);
                    ok += 1;
                }
                Err(_) => bad += 1,
            }
        }
    }
    assert!(ok > 0 && bad > 0);
}
