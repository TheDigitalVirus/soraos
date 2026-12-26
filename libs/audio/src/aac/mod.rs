//! AAC-LC (ISO/IEC 14496-3): in an MP4 file, whose tables say where each frame is, or one after
//! another, each with a header (ADTS). From RustPi (MIT); the tables are the standard's.
//!
//! Of HE-AAC there is only its AAC-LC half: half the rate, without the high tones. Not here:
//! prediction (Main), gain control (SSR), coupled channels.

mod bits;
mod huffman;
mod imdct;
mod lc;
mod tables;

use alloc::vec::Vec;

use sora_mp4::{Codec, Limits, Sample, Source};

use crate::place::{Cut, Index};
use crate::{Error, Reader, Result, Sound};
use lc::{Decoder, FRAME, RATES};

/// More bytes than a frame can have: 6144 bits for each of 48 channels.
const LARGEST: u32 = 64 << 10;
/// Frames in a row that may be damaged.
const BAD: usize = 64;

pub(crate) struct Aac {
    sound: Sound,
    decoder: Decoder,
    /// Where the frames are; without it they follow each other.
    places: Option<Vec<Sample>>,
    /// The next one's number.
    number: u64,
    index: Index,
    cut: Cut,
    bad: usize,
}

impl Source for Reader {
    fn read_at(&mut self, at: u64, buf: &mut [u8]) -> Result<usize, sora_mp4::Error> {
        self.read_some(at, buf).map_err(|_| sora_mp4::Error::Io)
    }
}

pub(crate) fn open_mp4(r: &mut Reader) -> Result<Aac> {
    let movie = sora_mp4::open(r, &Limits::default()).map_err(|e| match e {
        sora_mp4::Error::Io => Error::Read,
        sora_mp4::Error::Fragmented => Error::Unsupported("an MP4 file in fragments"),
        sora_mp4::Error::NoMovie => Error::Damaged("an MP4 file without its table"),
        sora_mp4::Error::Malformed(what) | sora_mp4::Error::TooLarge(what) => Error::Damaged(what),
    })?;
    let mut tracks = movie.tracks.into_iter().filter(|t| &t.handler.0 == b"soun");
    let track = tracks.next().ok_or(Error::NoSound)?;
    let Codec::Aac(config) = &track.codec else {
        return Err(Error::Unsupported("an MP4 file with other sound than AAC"));
    };
    if config.core_object_type != sora_mp4::aac::AOT_AAC_LC {
        return Err(Error::Unsupported("AAC of another kind than LC"));
    }
    // Times are in frames of sound, or of what HE-AAC makes of it.
    let rate = config.core_sample_rate;
    let frames =
        |ticks: u64| (ticks as u128 * rate as u128 / track.timescale.max(1) as u128) as u64;
    let skip = track
        .samples
        .first()
        .map_or(0, |s| frames((-s.pts).max(0) as u64));
    let whole = (track.samples.len() * FRAME) as u64;
    let left = match track.shown {
        0 => frames(track.duration).saturating_sub(skip),
        shown => frames(shown),
    };
    let left = left.min(whole.saturating_sub(skip));
    Ok(Aac {
        sound: Sound {
            format: "AAC",
            rate,
            channels: config.channels,
            frames: Some(left),
        },
        decoder: Decoder::new(rate),
        places: Some(track.samples),
        number: 0,
        index: Index::default(),
        cut: Cut::new(skip, Some(left)),
        bad: 0,
    })
}

/// The start of a frame, in a file without tables: the bytes of its header and of all of it.
struct Header {
    rate: u32,
    channels: u8,
    head: usize,
    len: usize,
}

impl Header {
    fn read(b: &[u8]) -> Option<Header> {
        let &[a, b, c, d, e, f, _, ..] = b else {
            return None;
        };
        let head = if b & 1 == 0 { 9 } else { 7 };
        let len = (d as usize & 3) << 11 | (e as usize) << 3 | f as usize >> 5;
        let rate = *RATES.get(c as usize >> 2 & 15)?;
        // Of the kinds, only LC.
        (a == 0xff && b & 0xf6 == 0xf0 && c >> 6 == 1 && len > head).then_some(Header {
            rate,
            channels: (c & 1) << 2 | d >> 6,
            head,
            len,
        })
    }
}

pub(crate) fn open_frames(r: &mut Reader) -> Result<Aac> {
    let first =
        Header::read(r.peek(7)?).ok_or(Error::Unsupported("AAC of another kind than LC"))?;
    let mut index = Index::default();
    index.note(0, r.position());
    Ok(Aac {
        sound: Sound {
            format: "AAC",
            rate: first.rate,
            channels: first.channels,
            frames: None,
        },
        decoder: Decoder::new(first.rate),
        places: None,
        number: 0,
        index,
        cut: Cut::new(0, None),
        bad: 0,
    })
}

impl Aac {
    pub(crate) fn sound(&self) -> Sound {
        self.sound
    }

    pub(crate) fn seek(&mut self, r: &mut Reader, frame: u64) -> Result<()> {
        // The one before it sounds along with it.
        let to = (self.cut.go(frame) / FRAME as u64).saturating_sub(1);
        self.number = to;
        if self.places.is_none() {
            let place;
            (self.number, place) = self.index.before(to);
            r.go_to(place);
            while self.number < to {
                let Some(h) = self.header(r)? else { break };
                r.skip(h.len);
                self.number += 1;
            }
        }
        self.cut.at = self.number * FRAME as u64;
        self.decoder.clear();
        Ok(())
    }

    /// Goes on to the next header, over what may be between the frames.
    fn header(&mut self, r: &mut Reader) -> Result<Option<Header>> {
        let b = r.peek(8 << 10)?;
        let hit = (0..b.len()).find_map(|i| Header::read(&b[i..]).map(|h| (i, h)));
        let Some((at, h)) = hit else { return Ok(None) };
        r.skip(at);
        self.index.note(self.number, r.position());
        Ok(Some(h))
    }

    pub(crate) fn next(&mut self, r: &mut Reader, out: &mut Vec<[f32; 2]>) -> Result<bool> {
        if self.cut.left() == 0 {
            return Ok(false);
        }
        let old = out.len();
        let done = if let Some(places) = &self.places {
            let Some(place) = places.get(self.number as usize) else {
                return Ok(false);
            };
            if place.size > LARGEST {
                Err(Error::Damaged("an AAC frame"))
            } else {
                r.go_to(place.offset);
                self.decoder.frame(r.peek(place.size as usize)?, out)
            }
        } else {
            let Some(h) = self.header(r)? else {
                return Ok(false);
            };
            let b = r.peek(h.len)?;
            if b.len() < h.len {
                return Ok(false);
            }
            let done = self.decoder.frame(&b[h.head..], out);
            r.skip(h.len);
            done
        };
        self.number += 1;
        match done {
            Ok(()) => self.bad = 0,
            Err(Error::Damaged(_)) if self.bad < BAD => {
                self.bad += 1;
                out.truncate(old);
                out.resize(old + FRAME, [0.0; 2]);
            }
            Err(e) => return Err(e),
        }
        self.cut.trim(out, old);
        Ok(true)
    }
}
