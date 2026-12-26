//! Tones in every kind of file, and what becomes of damaged ones. The files in `sounds/` were
//! made by ffmpeg from the same quarter of a second: 440 Hz on the left, 1000 Hz on the right,
//! both at half of the loudest (`sounds/make.sh`).

use std::f64::consts::PI;

use sora_audio::{Decoder, Error, Input, Sound};

struct File(Vec<u8>);

impl Input for File {
    fn read_at(&mut self, at: u64, buf: &mut [u8]) -> sora_audio::Result<usize> {
        // In small pieces, as a disk may give them.
        let n = buf.len().min(1000);
        (&self.0[..]).read_at(at, &mut buf[..n])
    }
}

fn decode(b: &[u8]) -> Result<(Sound, Vec<[f32; 2]>), Error> {
    let mut d = Decoder::open(Box::new(File(b.to_vec())))?;
    let mut out = Vec::new();
    while d.next(&mut out)? {
        assert!(out.len() < 4_000_000, "it goes on forever");
    }
    Ok((d.sound(), out))
}

fn tone(rate: u32, i: usize) -> [f32; 2] {
    [440.0, 1000.0].map(|hz| (0.5 * (2.0 * PI * hz * i as f64 / rate as f64).sin()) as f32)
}

/// How much louder the tones are than what else there is, in decibels, away from the ends.
fn clean(got: &[[f32; 2]], rate: u32) -> f32 {
    let (mut tones, mut rest) = (0.0f32, 1e-12f32);
    for (i, got) in got.iter().enumerate().take(got.len() - 600).skip(600) {
        for (got, want) in got.iter().zip(tone(rate, i)) {
            tones += want * want;
            rest += (got - want).powi(2);
        }
    }
    10.0 * (tones / rest).log10()
}

/// A WAV file of the tones: its kind (1: whole numbers, 3: floating point, 6 and 7: A-law and
/// µ-law), with each sample as `bytes` makes it.
fn wav(kind: u16, bits: u16, frames: usize, bytes: impl Fn(f32) -> Vec<u8>) -> Vec<u8> {
    let data: Vec<u8> = (0..frames)
        .flat_map(|i| tone(44100, i))
        .flat_map(bytes)
        .collect();
    let block = 2 * bits / 8;
    let mut b = b"RIFF\0\0\0\0WAVEfmt ".to_vec();
    b.extend(16u32.to_le_bytes());
    b.extend([kind, 2].iter().flat_map(|v| v.to_le_bytes()));
    b.extend(
        [44100, 44100 * block as u32]
            .iter()
            .flat_map(|v| v.to_le_bytes()),
    );
    b.extend([block, bits].iter().flat_map(|v| v.to_le_bytes()));
    // Something else comes before the sound, of an odd length.
    b.extend(b"LIST\x03\0\0\0abc\0data");
    b.extend((data.len() as u32).to_le_bytes());
    b.extend(data);
    b
}

/// The number of `kind` that is nearest to `v`, by looking at what all of them mean.
fn law(kind: u16, v: f32) -> Vec<u8> {
    let meaning = |b: u8| match kind {
        6 => {
            let b = b ^ 0x55;
            let (e, m) = (b >> 4 & 7, (b & 15) as i32);
            let size = if e == 0 {
                m * 16 + 8
            } else {
                (m * 16 + 0x108) << (e - 1)
            };
            if b & 0x80 != 0 { size } else { -size }
        }
        _ => {
            let b = !b;
            let size = (((((b & 15) as i32) << 3) + 0x84) << (b >> 4 & 7)) - 0x84;
            if b & 0x80 != 0 { -size } else { size }
        }
    };
    let want = (v * 32768.0) as i32;
    vec![
        (0..=255u8)
            .min_by_key(|b| (meaning(*b) - want).abs())
            .unwrap(),
    ]
}

#[test]
fn wav_files() {
    let n = 5000;
    for (name, b, least) in [
        (
            "8 bits",
            wav(1, 8, n, |v| vec![(v * 128.0 + 128.0).round() as u8]),
            42.0,
        ),
        (
            "16 bits",
            wav(1, 16, n, |v| {
                ((v * 32768.0).round() as i16).to_le_bytes().to_vec()
            }),
            90.0,
        ),
        (
            "24 bits",
            wav(1, 24, n, |v| {
                ((v * 8_388_608.0).round() as i32).to_le_bytes()[..3].to_vec()
            }),
            110.0,
        ),
        (
            "32 bits",
            wav(1, 32, n, |v| {
                ((v as f64 * 2_147_483_648.0).round() as i32)
                    .to_le_bytes()
                    .to_vec()
            }),
            110.0,
        ),
        (
            "floating point",
            wav(3, 32, n, |v| v.to_le_bytes().to_vec()),
            110.0,
        ),
        (
            "double",
            wav(3, 64, n, |v| (v as f64).to_le_bytes().to_vec()),
            110.0,
        ),
        ("A-law", wav(6, 8, n, |v| law(6, v)), 34.0),
        ("u-law", wav(7, 8, n, |v| law(7, v)), 34.0),
    ] {
        let (s, got) = decode(&b).unwrap_or_else(|e| panic!("{name}: {e:?}"));
        assert_eq!(
            (s.format, s.rate, s.channels, s.frames),
            ("WAV", 44100, 2, Some(n as u64)),
            "{name}"
        );
        assert_eq!(got.len(), n, "{name}");
        assert!(clean(&got, 44100) > least, "{name}: {}", clean(&got, 44100));
    }
}

macro_rules! file {
    ($name:literal) => {
        ($name, &include_bytes!(concat!("sounds/", $name))[..])
    };
}

#[test]
fn files_that_lose_nothing() {
    for ((name, b), frames, least) in [
        (file!("16.flac"), 11025, 85.0),
        (file!("24.flac"), 4410, 110.0),
    ] {
        let (s, got) = decode(b).unwrap();
        assert_eq!(
            (s.format, s.rate, s.channels, s.frames),
            ("FLAC", 44100, 2, Some(frames)),
            "{name}"
        );
        assert_eq!(got.len() as u64, frames, "{name}");
        assert!(clean(&got, 44100) > least, "{name}: {}", clean(&got, 44100));
    }
}

/// Every 37th frame of `got` is what ffmpeg makes of the file; that one leaves what an AAC encoder
/// added at the end.
fn as_ffmpeg(name: &str, got: &[[f32; 2]], some: &[u8]) {
    let some: Vec<f32> = some
        .as_chunks::<4>()
        .0
        .iter()
        .map(|b| f32::from_le_bytes(*b))
        .collect();
    let got: Vec<f32> = got.iter().step_by(37).flatten().copied().collect();
    assert!(
        (some.len() - 28..=some.len()).contains(&got.len()),
        "{name}: {} of {}",
        got.len(),
        some.len()
    );
    let most = got
        .iter()
        .zip(&some)
        .map(|(a, b)| (a - b).abs())
        .fold(0.0, f32::max);
    assert!(most < 1e-5, "{name}: off by {most}");
}

macro_rules! some {
    ($name:literal) => {
        &include_bytes!(concat!("sounds/", $name, ".some"))[..]
    };
}

#[test]
fn files_that_lose_some() {
    // The silence that the encoder added is left out if the file says how much it is; else it
    // comes first.
    for ((name, b), some, format, rate, delay, frames) in [
        (
            file!("lame.mp3"),
            some!("lame.mp3"),
            "MP3",
            44100,
            0,
            Some(11025),
        ),
        (
            file!("low.mp3"),
            some!("low.mp3"),
            "MP3",
            22050,
            0,
            Some(5513),
        ),
        (file!("two.mp2"), some!("two.mp2"), "MP3", 44100, 481, None),
        (
            file!("aac.m4a"),
            some!("aac.m4a"),
            "AAC",
            44100,
            0,
            Some(11025),
        ),
        (file!("aac.aac"), some!("aac.aac"), "AAC", 44100, 1024, None),
    ] {
        let (s, got) = decode(b).unwrap();
        assert_eq!(
            (s.format, s.rate, s.channels, s.frames),
            (format, rate, 2, frames),
            "{name}"
        );
        assert!(
            frames.is_none_or(|n| n == got.len() as u64),
            "{name}: {}",
            got.len()
        );
        // As much as such files have (LAME makes them a twentieth quieter).
        assert!(
            clean(&got[delay..], rate) > 20.0,
            "{name}: {}",
            clean(&got[delay..], rate)
        );
        as_ffmpeg(name, &got, some);
    }
}

#[test]
fn going_to_a_place() {
    // Long enough for the parts of a file that are looked for in halves, or noted as they pass.
    let long = |b: &[u8], times: usize, header: usize| {
        let mut all = b[..header].to_vec();
        (0..times).for_each(|_| all.extend(&b[header..]));
        all
    };
    for (name, b) in [
        (
            "wav",
            wav(1, 16, 9000, |v| {
                ((v * 32768.0) as i16).to_le_bytes().to_vec()
            }),
        ),
        ("16.flac", file!("16.flac").1.to_vec()),
        ("lame.mp3", file!("lame.mp3").1.to_vec()),
        ("two.mp2", file!("two.mp2").1.to_vec()),
        ("long mp2", long(file!("two.mp2").1, 40, 0)),
        ("aac.m4a", file!("aac.m4a").1.to_vec()),
        ("aac.aac", file!("aac.aac").1.to_vec()),
        ("long aac", long(file!("aac.aac").1, 40, 0)),
    ] {
        let all = decode(&b).unwrap().1;
        let mut d = Decoder::open(Box::new(File(b))).unwrap();
        let mut seed = 7usize;
        for k in 0..40 {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223) & 0xffff_ffff;
            // The start, the end, past it, anywhere.
            let to = [0, all.len() - 1, all.len() + 5]
                .get(k)
                .copied()
                .unwrap_or((seed >> 7) % all.len());
            d.seek(to as u64).unwrap();
            let mut got = Vec::new();
            while got.len() < 3000 && d.next(&mut got).unwrap() {}
            let want = &all[to.min(all.len())..];
            let n = want.len().min(3000);
            assert!(
                got.len() >= n,
                "{name} at {to}: {} of {}",
                got.len(),
                want.len()
            );
            let most = got[..n]
                .iter()
                .flatten()
                .zip(want.iter().flatten())
                .map(|(a, b)| (a - b).abs());
            let most = most.fold(0.0, f32::max);
            assert!(most < 1e-6, "{name} at {to}: off by {most}");
        }
    }
}

/// One frame a second would be 48 000 for the device.
#[test]
fn rates_that_nothing_has() {
    let mut b = wav(1, 16, 300, |_| vec![0, 0]);
    for (rate, ok) in [(0u32, false), (1, false), (999, false), (1_000, true)] {
        b[24..28].copy_from_slice(&rate.to_le_bytes());
        assert_eq!(decode(&b).is_ok(), ok, "{rate}");
    }
}

/// A frame that says it has gigabytes: no memory is asked for them, and the others sound.
#[test]
fn a_frame_of_gigabytes() {
    struct Small(File);
    impl Input for Small {
        fn read_at(&mut self, at: u64, buf: &mut [u8]) -> sora_audio::Result<usize> {
            assert!(buf.len() <= 1 << 20, "{} bytes at once", buf.len());
            self.0.read_at(at, buf)
        }
    }
    let (_, b) = file!("aac.m4a");
    let whole = decode(b).unwrap().1.len();
    let mut b = b.to_vec();
    let sizes = b.windows(4).position(|w| w == b"stsz").unwrap() + 16;
    b[sizes + 4 * 5] = 0xff;
    let mut d = Decoder::open(Box::new(Small(File(b)))).unwrap();
    let mut got = Vec::new();
    while d.next(&mut got).unwrap() {}
    assert_eq!(got.len(), whole);
}

#[test]
fn damaged_files() {
    let mut seed = 1u32;
    let mut random = |n: usize| {
        seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        (seed >> 8) as usize % n
    };
    let rounds = std::env::var("ROUNDS").map_or(60, |v| v.parse().unwrap());
    for (name, b) in [
        file!("16.flac"),
        file!("24.flac"),
        file!("lame.mp3"),
        file!("low.mp3"),
        file!("two.mp2"),
        file!("aac.m4a"),
        file!("aac.aac"),
        (
            "wav",
            &wav(1, 16, 3000, |v| {
                ((v * 32768.0) as i16).to_le_bytes().to_vec()
            })[..],
        ),
    ] {
        let whole = decode(b).unwrap().1.len();
        // Cut anywhere, it plays as far as it goes, or is an error.
        for _ in 0..rounds {
            if let Ok((_, got)) = decode(&b[..random(b.len())]) {
                assert!(got.len() <= whole + 1152, "{name}");
            }
        }
        // Bytes that are others, more of them near the start.
        for _ in 0..rounds {
            let mut b = b.to_vec();
            for _ in 0..1 + random(4) {
                let n = if random(2) == 0 {
                    200.min(b.len())
                } else {
                    b.len()
                };
                b[random(n)] = random(256) as u8;
            }
            if let Ok((_, got)) = decode(&b) {
                assert!(got.iter().flatten().all(|v| v.is_finite()), "{name}");
            }
            if let Ok(mut d) = Decoder::open(Box::new(File(b))) {
                let mut out = Vec::new();
                let _ = d.seek(random(12_000) as u64);
                let _ = d.next(&mut out);
            }
        }
    }
    // Nothing, zeros, noise.
    assert_eq!(
        decode(&[]).unwrap_err(),
        Error::Damaged("a file that ends too soon")
    );
    assert_eq!(decode(&[0; 5000]).unwrap_err(), Error::Unknown);
    let noise: Vec<u8> = (0..300_000).map(|_| random(256) as u8).collect();
    let _ = decode(&noise);
}
