//! MP3 (ISO 11172-3 and 13818-3): MPEG 1, 2 and 2.5, layers I to III, any bitrate, constant or
//! not. The way it is computed is that of minimp3 (Lion, in the public domain).
//!
//! The file is a row of frames that each say how long they are. Anything else between them (tags,
//! pictures, damage) is passed over: a frame counts if others like it follow. In layer III the
//! data of a frame may start in the ones before it.

#![allow(clippy::excessive_precision)] // numbers with the digits that the standard gives

mod header;
mod layer12;
mod layer3;
mod synth;
mod tables;

use alloc::boxed::Box;
use alloc::vec::Vec;

use crate::place::{Cut, Index};
use crate::{Error, Reader, Result, Sound};
use header::Header;

/// How far back the data of a frame may start, and how many frames that may be (of 24 bytes, the
/// shortest).
const RESERVOIR: usize = 511;
const BEFORE: u64 = 24;
/// As much as is looked at to find a frame, and the longest of them (layer II, 384 kbit/s, 32 kHz).
const WINDOW: usize = 32 << 10;
const LONGEST: usize = 1729;
/// Files start with tags of any size, but what is no tag is not searched forever.
const SEARCH: u64 = 1 << 20;

/// Bits, the most significant first; zeros past the end.
struct Bits<'a> {
    data: &'a [u8],
    /// In bits.
    at: usize,
    end: usize,
}

impl<'a> Bits<'a> {
    fn new(data: &'a [u8]) -> Bits<'a> {
        Bits {
            data,
            at: 0,
            end: data.len() * 8,
        }
    }

    /// Up to 17 bits.
    fn get(&mut self, n: usize) -> u32 {
        let at = self.at;
        self.at += n;
        if n == 0 || self.at > self.end {
            return 0;
        }
        let byte = |k| self.data.get(at / 8 + k).copied().unwrap_or(0) as u32;
        let word = byte(0) << 24 | byte(1) << 16 | byte(2) << 8 | byte(3);
        word << (at % 8) >> (32 - n)
    }
}

/// What a decoder keeps from one frame to the next.
struct State {
    /// The end of the last frames' data.
    kept: Vec<u8>,
    overlap: [[f32; 9 * 32]; 2],
    /// Scale factors, or directions, of the granule before.
    places: [[u8; 40]; 2],
    synth: synth::Synth,
}

pub(crate) struct Mp3 {
    first: Header,
    channels: usize,
    frames: Option<u64>,
    cut: Cut,
    /// The next frame's number.
    number: u64,
    index: Index,
    state: Box<State>,
}

/// The header of the next frame of `r`, where it is left, with `like` it if given.
fn find(r: &mut Reader, like: Option<&Header>, mut most: u64) -> Result<Option<Header>> {
    loop {
        let b = r.peek(WINDOW)?;
        let whole = b.len() < WINDOW;
        // To the last place that a frame and two more fit after, or to the end.
        let last = if whole {
            b.len().saturating_sub(3)
        } else {
            WINDOW - 3 * LONGEST - 4
        };
        let hit = (0..last).find_map(|i| {
            let h = Header::read(&b[i..]).filter(|h| like.is_none_or(|l| h.is_like(l)))?;
            followed(&b[i..], &h, whole).then_some((i, h))
        });
        if let Some((i, h)) = hit {
            r.skip(i);
            return Ok(Some(h));
        }
        r.skip(last);
        most = most.saturating_sub(last as u64);
        if whole || most == 0 {
            return Ok(None);
        }
    }
}

/// Whether frames like `h`, at the start of `b`, come after it as far as `b` goes.
fn followed(b: &[u8], h: &Header, whole: bool) -> bool {
    let mut at = h.len;
    for n in 0..10 {
        if at + 4 > b.len() {
            // The last of a file has none after it.
            return n > 0 || whole && at == b.len();
        }
        match Header::read(&b[at..]).filter(|next| next.is_like(h)) {
            Some(next) => at += next.len,
            // Or tags.
            None => return n > 1 || b[at..].starts_with(b"TAG") || b[at..].starts_with(b"APET"),
        }
    }
    true
}

/// Reads up to the first frame of sound.
pub(crate) fn open(r: &mut Reader) -> Result<Mp3> {
    let first = find(r, None, SEARCH)?.ok_or(Error::Unknown)?;
    let (mut delay, mut frames) = (0, None);
    // The first frame may only have a table of the others, which is silent.
    let b = r.peek(first.len)?;
    if let Some(t) = header::Table::read(b, &first) {
        frames = t.frames.map(|n| n as u64 * first.samples as u64);
        if let Some((start, end)) = t.padding {
            // What a decoder is late by, too.
            delay = start as u64 + 529;
            let sound = |n: u64| n.saturating_sub((start as u64 + end as u64).max(delay));
            frames = frames.map(sound);
        }
        r.skip(first.len);
    }
    let mut index = Index::default();
    index.note(0, r.position());
    Ok(Mp3 {
        channels: first.channels,
        first,
        frames,
        cut: Cut::new(delay, frames),
        number: 0,
        index,
        state: State::new(),
    })
}

impl Mp3 {
    pub(crate) fn sound(&self) -> Sound {
        Sound {
            format: "MP3",
            rate: self.first.rate,
            channels: self.channels as u8,
            frames: self.frames,
        }
    }

    pub(crate) fn seek(&mut self, r: &mut Reader, frame: u64) -> Result<()> {
        let samples = self.first.samples as u64;
        // What is wanted needs the data and the sound of the ones before it.
        let to = (self.cut.go(frame) / samples).saturating_sub(BEFORE);
        let (number, place) = self.index.before(to);
        self.number = number;
        r.go_to(place);
        while self.number < to {
            let Some(h) = self.header(r)? else { break };
            r.skip(h.len);
            self.number += 1;
        }
        self.cut.at = self.number * samples;
        self.state = State::new();
        Ok(())
    }

    /// Goes on to the next header: it is where the last frame ended, or it is looked for.
    fn header(&mut self, r: &mut Reader) -> Result<Option<Header>> {
        let next = Header::read(r.peek(4)?).filter(|h| h.is_like(&self.first));
        let found = match next {
            Some(h) => Some(h),
            None => find(r, Some(&self.first), u64::MAX)?,
        };
        if found.is_some() {
            self.index.note(self.number, r.position());
        }
        Ok(found)
    }

    pub(crate) fn next(&mut self, r: &mut Reader, out: &mut Vec<[f32; 2]>) -> Result<bool> {
        if self.cut.left() == 0 {
            return Ok(false);
        }
        let Some(h) = self.header(r)? else {
            return Ok(false);
        };
        let b = r.peek(h.len)?;
        if b.len() < h.len {
            return Ok(false);
        }
        let old = out.len();
        out.resize(old + h.samples, [0.0; 2]);
        self.state.frame(b, &h, &mut out[old..]);
        r.skip(h.len);
        self.number += 1;
        self.cut.trim(out, old);
        Ok(true)
    }
}

impl State {
    fn new() -> Box<State> {
        Box::new(State {
            kept: Vec::new(),
            overlap: [[0.0; 9 * 32]; 2],
            places: [[0; 40]; 2],
            synth: synth::Synth::new(),
        })
    }

    /// Decodes a frame; what is damaged is silent.
    fn frame(&mut self, b: &[u8], h: &Header, out: &mut [[f32; 2]]) {
        let mut bits = Bits::new(&b[4..]);
        if h.checked {
            bits.get(16);
        }
        if h.layer < 3 {
            layer12::frame(&mut bits, h, &mut self.synth, out);
            return;
        }
        let Some(side) = layer3::side_info(&mut bits, h) else {
            self.kept.clear();
            return;
        };
        let rest = bits.data.get(bits.at / 8..).unwrap_or(&[]);
        let whole = self.kept.len() >= side.back;
        let from = self.kept.len().saturating_sub(side.back);
        self.kept.drain(..from);
        self.kept.extend_from_slice(rest);
        let mut end = 0;
        if whole {
            let mut data = Bits::new(&self.kept);
            let granules = side.granules.chunks(h.channels).take(h.samples / 576);
            for (g, out) in granules.zip(out.chunks_mut(576)) {
                let mut lines = [[0.0; 576]; 2];
                layer3::granule(
                    &mut data,
                    h,
                    g,
                    &mut self.places,
                    &mut lines,
                    &mut self.overlap,
                );
                self.synth.granule(&mut lines, 18, h.channels, out);
            }
            end = data.at.div_ceil(8);
        }
        let end = end
            .max(self.kept.len().saturating_sub(RESERVOIR))
            .min(self.kept.len());
        self.kept.drain(..end);
    }
}
