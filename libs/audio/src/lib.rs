//! # sora-audio — sound files
//!
//! A pure library (`no_std` + `alloc`, no syscalls): a file of sound ([`Input`]) as frames of two
//! channels at its own rate ([`Decoder`]), and those at the rate of the sound card
//! ([`Resampler`]). Everything is read as it is needed, so a file of any length takes the same
//! memory.
//!
//! * **WAV** ([`wav`]): 8 to 32 bits, floating point, A-law and µ-law.
//! * **FLAC** ([`flac`]): all of it, checked by its own checksums.
//! * **MP3** ([`mp3`]): MPEG 1, 2 and 2.5, layers I to III.
//! * **AAC** ([`aac`]): AAC-LC, in an MP4 file (`.m4a`) or as it is (`.aac`).
//!
//! What is damaged is passed over, as players do; nothing in a file makes it panic, or read
//! forever.

#![no_std]

extern crate alloc;
#[cfg(test)]
extern crate std;

mod aac;
mod bits;
mod flac;
mod math;
mod mp3;
mod place;
mod reader;
mod resample;
mod wav;

use alloc::boxed::Box;
use alloc::vec::Vec;

pub(crate) use reader::Reader;
pub use resample::Resampler;

/// Where the bytes of a file come from.
pub trait Input {
    /// Reads at byte `at`; how many bytes: 0 at the end. An error is [`Error::Read`].
    fn read_at(&mut self, at: u64, buf: &mut [u8]) -> Result<usize>;
}

impl Input for &[u8] {
    fn read_at(&mut self, at: u64, buf: &mut [u8]) -> Result<usize> {
        let from = usize::try_from(at)
            .ok()
            .and_then(|at| self.get(at..))
            .unwrap_or(&[]);
        let n = from.len().min(buf.len());
        buf[..n].copy_from_slice(&from[..n]);
        Ok(n)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    /// The file could not be read.
    Read,
    /// No kind of sound file known here.
    Unknown,
    /// It has something else in it, a video without sound for example.
    NoSound,
    /// Known, but this part of it is not.
    Unsupported(&'static str),
    Damaged(&'static str),
}

pub type Result<T, E = Error> = core::result::Result<T, E>;

/// What a file has.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Sound {
    pub format: &'static str,
    /// Frames per second, and channels in the file (they come out as two).
    pub rate: u32,
    pub channels: u8,
    /// Its length, if it says so.
    pub frames: Option<u64>,
}

#[allow(clippy::large_enum_variant)] // there is one for each file that is played
enum Format {
    Aac(aac::Aac),
    Wav(wav::Wav),
    Flac(flac::Flac),
    Mp3(mp3::Mp3),
}

/// A file being decoded.
pub struct Decoder {
    reader: Reader,
    format: Format,
}

impl Decoder {
    pub fn open(input: Box<dyn Input>) -> Result<Decoder> {
        let mut reader = Reader::new(input);
        let mut start = [0u8; 12];
        reader.read_exact(0, &mut start)?;
        let format = match &start {
            [b'R', b'I', b'F', b'F', .., b'W', b'A', b'V', b'E'] => {
                Format::Wav(wav::open(&mut reader)?)
            }
            [b'f', b'L', b'a', b'C', ..] => Format::Flac(flac::open(&mut reader, 0)?),
            [_, _, _, _, b'f', b't', b'y', b'p', ..] => Format::Aac(aac::open_mp4(&mut reader)?),
            _ => {
                tags(&mut reader)?;
                match reader.peek(2)? {
                    [0xff, b] if b & 0xf6 == 0xf0 => Format::Aac(aac::open_frames(&mut reader)?),
                    _ => Format::Mp3(mp3::open(&mut reader)?),
                }
            }
        };
        let decoder = Decoder { reader, format };
        // Made into another rate, a few frames of the slowest would fill the memory.
        if !(1_000..=768_000).contains(&decoder.sound().rate) {
            return Err(Error::Damaged("the frames a second"));
        }
        Ok(decoder)
    }

    pub fn sound(&self) -> Sound {
        match &self.format {
            Format::Aac(f) => f.sound(),
            Format::Wav(f) => f.sound(),
            Format::Flac(f) => f.sound(),
            Format::Mp3(f) => f.sound(),
        }
    }

    /// Goes to `frame`, or to the end: it is the next that comes.
    pub fn seek(&mut self, frame: u64) -> Result<()> {
        match &mut self.format {
            Format::Aac(f) => f.seek(&mut self.reader, frame),
            Format::Wav(f) => f.seek(&mut self.reader, frame),
            Format::Flac(f) => f.seek(&mut self.reader, frame),
            Format::Mp3(f) => f.seek(&mut self.reader, frame),
        }
    }

    /// Appends some more frames to `out`, left and right, from -1 to 1; false at the end.
    pub fn next(&mut self, out: &mut Vec<[f32; 2]>) -> Result<bool> {
        match &mut self.format {
            Format::Aac(f) => f.next(&mut self.reader, out),
            Format::Wav(f) => f.next(&mut self.reader, out),
            Format::Flac(f) => f.next(&mut self.reader, out),
            Format::Mp3(f) => f.next(&mut self.reader, out),
        }
    }
}

/// The sine of an angle in turns, for sounds that are made and not read.
pub fn sine(turns: f64) -> f32 {
    math::sin(turns * 2.0 * math::PI) as f32
}

/// Passes over tags of the kind "ID3" at the start of a file; there may be several.
fn tags(r: &mut Reader) -> Result<()> {
    while let &[b'I', b'D', b'3', _, _, flags, a, b, c, d] = r.peek(10)? {
        // Bytes of 7 bits.
        let len = [a, b, c, d]
            .iter()
            .fold(0u64, |n, b| n << 7 | (b & 0x7f) as u64);
        let end = if flags & 0x10 != 0 { 10 } else { 0 };
        r.go_to(r.position() + 10 + len + end);
    }
    Ok(())
}

/// A frame of `n` channels as one of two. The orders are those of WAV and FLAC.
pub(crate) fn two(n: usize, at: impl Fn(usize) -> f32) -> [f32; 2] {
    /// Half the power: what comes from the middle or from behind.
    const HALF: f32 = core::f32::consts::FRAC_1_SQRT_2;
    // The middle, and the pairs at the sides and behind; the channel for very low sounds is
    // left out.
    let (middle, pairs): (Option<usize>, &[[usize; 2]]) = match n {
        0 | 1 => return [at(0); 2],
        2 => return [at(0), at(1)],
        3 => (Some(2), &[]),
        4 => (None, &[[2, 3]]),
        5 => (Some(2), &[[3, 4]]),
        6 => (Some(2), &[[4, 5]]),
        7 => (Some(2), &[[4, 4], [5, 6]]),
        _ => (Some(2), &[[4, 5], [6, 7]]),
    };
    let parts = middle.iter().count() + pairs.len();
    let gain = 1.0 / (1.0 + HALF * parts as f32);
    let side = |k: usize| {
        let sum: f32 = middle
            .iter()
            .copied()
            .chain(pairs.iter().map(|p| p[k]))
            .map(&at)
            .sum();
        (at(k) + HALF * sum) * gain
    };
    [side(0), side(1)]
}
