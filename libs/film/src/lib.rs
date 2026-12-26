//! # sora-film — the pictures of a video file, one after another
//!
//! A [`Film`] reads the video of an MP4 file (`sora_mp4`), decodes it (`sora_h264`) and gives its
//! pictures in the order they are shown, each with its time ([`Film::next`]). It goes to any place
//! of the video ([`Film::seek`]), and leaves pictures out when it is told that they come too late.
//!
//! A pure library: whoever uses it says when it works, and shows the pictures.

#![no_std]

extern crate alloc;

use alloc::sync::Arc;
use alloc::vec::Vec;
use core::fmt;

use sora_h264::Decoder;
use sora_mp4::avc::AvcConfig;
use sora_mp4::{Codec, FourCc, Limits, Movie, Sample, Source, Track};

pub use sora_h264::{Colours, Picture};

/// Why there is no film.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    /// The file: it cannot be read, or it is no MP4 file.
    File(sora_mp4::Error),
    /// Its video.
    Video(sora_h264::Error),
    /// It has a video of another kind.
    Unknown(FourCc),
    /// It has none, only sound for example.
    NoVideo,
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        use sora_mp4::Error::*;
        match self {
            Error::File(Io) => f.write_str("it cannot be read"),
            Error::File(NoMovie) => f.write_str("a video file without its table"),
            Error::File(Fragmented) => f.write_str("a video file in fragments cannot be played"),
            Error::File(Malformed(what) | TooLarge(what)) => write!(f, "damaged: {what}"),
            Error::Video(e) => e.fmt(f),
            Error::Unknown(kind) => match &kind.0 {
                b"hvc1" | b"hev1" => f.write_str("H.265 video cannot be played"),
                b"av01" => f.write_str("AV1 video cannot be played"),
                b"vp09" => f.write_str("VP9 video cannot be played"),
                _ => write!(f, "video of the kind {kind:?} cannot be played"),
            },
            Error::NoVideo => f.write_str("there is no video in it"),
        }
    }
}

impl From<sora_mp4::Error> for Error {
    fn from(e: sora_mp4::Error) -> Error {
        Error::File(e)
    }
}

impl From<sora_h264::Error> for Error {
    fn from(e: sora_h264::Error) -> Error {
        Error::Video(e)
    }
}

/// A picture and when it is shown, in microseconds from the start.
#[derive(Clone)]
pub struct Shown {
    pub at: i64,
    pub picture: Arc<Picture>,
}

/// A picture that is so much later than it should be is not waited for.
const LATE: i64 = 100_000;

/// A picture is shown before at most so many that come before it in the file.
const AHEAD: usize = 32;

pub struct Film<S> {
    file: S,
    track: Track,
    config: AvcConfig,
    decoder: Decoder,
    /// The next sample.
    next: usize,
    /// Decoded, but others may have to be shown first.
    waiting: Vec<Shown>,
    /// The first to be shown after the last [`Film::seek`]: its time.
    from: i64,
    size: [usize; 2],
    left_out: u64,
    data: Vec<u8>,
}

impl<S: Source> Film<S> {
    pub fn open(mut file: S) -> Result<Film<S>, Error> {
        let movie = sora_mp4::open(&mut file, &Limits::default())?;
        let (track, config) = video(movie)?;
        let mut decoder = Decoder::new();
        for unit in config.sps.iter().chain(&config.pps) {
            decoder.unit(unit)?;
        }
        let size = decoder.size().ok_or(Error::NoVideo)?;
        let mut film = Film {
            file,
            track,
            config,
            decoder,
            next: 0,
            waiting: Vec::new(),
            from: 0,
            size,
            left_out: 0,
            data: Vec::new(),
        };
        film.seek(0);
        Ok(film)
    }

    /// Width and height as it is to be shown, upright: the samples of some videos are not square.
    pub fn size(&self) -> [usize; 2] {
        let shown = [self.track.width, self.track.height].map(|n| n as usize);
        // The table may have none, or nonsense.
        let near = |a: usize, b: usize| a > 0 && a <= 4 * b && b <= 4 * a;
        let [w, h] = match near(shown[0], self.size[0]) && near(shown[1], self.size[1]) {
            true => shown,
            false => self.size,
        };
        if self.turned() % 2 == 1 {
            [h, w]
        } else {
            [w, h]
        }
    }

    /// Quarter turns to the right that its pictures need to stand upright (0 to 3).
    pub fn turned(&self) -> u8 {
        self.track.turned
    }

    /// In microseconds.
    pub fn length(&self) -> i64 {
        let ticks = match self.track.shown {
            0 => self.track.duration,
            n => n,
        };
        self.track.to_us(ticks.min(i64::MAX as u64) as i64)
    }

    /// Pictures that were not decoded because they came too late.
    pub fn left_out(&self) -> u64 {
        self.left_out
    }

    /// Goes to a time: the picture that is shown then is the next.
    pub fn seek(&mut self, to: i64) {
        self.waiting.clear();
        self.decoder.restart();
        let times = self.track.samples.iter().map(|s| self.track.to_us(s.pts));
        let times = times.filter(|t| *t >= 0);
        // The last not after it, or the first of all.
        let shown = times.clone().filter(|t| *t <= to).max();
        self.from = shown.or_else(|| times.min()).unwrap_or(0);
        self.next = self.track.seek_index(self.from).unwrap_or(0);
    }

    /// The next picture, or none at the end. `now`: what is to be seen at this moment; what comes
    /// long before that is left out where nothing else is made from it.
    pub fn next(&mut self, now: i64) -> Result<Option<Shown>, Error> {
        loop {
            let ahead = self.track.samples[self.next..].iter().take(AHEAD);
            let earliest = ahead.map(|s| self.track.to_us(s.pts)).min();
            let first = (0..self.waiting.len()).min_by_key(|i| self.waiting[*i].at);
            if let Some(i) = first
                && earliest.is_none_or(|e| self.waiting[i].at <= e)
            {
                return Ok(Some(self.waiting.swap_remove(i)));
            }
            if earliest.is_none() {
                return Ok(None);
            }
            self.decode(now)?;
        }
    }

    /// Decodes the next sample, or passes over some.
    fn decode(&mut self, now: i64) -> Result<(), Error> {
        let goal = self.from.max(now.saturating_sub(LATE));
        let sample = self.track.samples[self.next];
        let at = self.track.to_us(sample.pts);
        if at < goal
            && let Some(later) = self.start_before(goal)
        {
            self.left_out += (later - self.next + self.waiting.len()) as u64;
            self.next = later;
            self.waiting.clear();
            self.decoder.restart();
            return Ok(());
        }
        self.next += 1;
        if !self.read(&sample)? {
            return Ok(());
        }
        let units = || self.config.units(&self.data).map_while(|u| u.ok());
        if at < goal && !units().any(is_kept) {
            self.left_out += u64::from(at >= self.from);
            return Ok(());
        }
        let mut made = None;
        for unit in units() {
            made = self.decoder.unit(unit)?.or(made);
        }
        // It is shown as well as it could be made.
        self.decoder.trouble();
        if let Some(picture) = self.decoder.finish().or(made)
            && at >= self.from
        {
            self.waiting.push(Shown { at, picture });
        }
        Ok(())
    }

    /// Another sample to start from, after the next one, and not after `goal`: the last.
    fn start_before(&self, goal: i64) -> Option<usize> {
        let rest = self.track.samples.iter().enumerate().skip(self.next + 1);
        let near = rest.take_while(|(_, s)| self.track.to_us(s.dts as i64) <= goal);
        let starts = near.filter(|(_, s)| s.sync && self.track.to_us(s.pts) <= goal);
        starts.last().map(|(i, _)| i)
    }

    /// Reads a sample; false if the file ends before it does.
    fn read(&mut self, s: &Sample) -> Result<bool, Error> {
        /// No picture has more, whatever the table says.
        const MOST: usize = 64 << 20;
        self.data.clear();
        let size = (s.size as usize).min(MOST);
        // Memory is taken as the data come, not as many as they say they are.
        while self.data.len() < size {
            let from = self.data.len();
            self.data.resize(size.min(from + (1 << 20)), 0);
            let n = self
                .file
                .read_full(s.offset + from as u64, &mut self.data[from..])?;
            if from + n < self.data.len() {
                self.data.truncate(from + n);
                return Ok(false);
            }
        }
        Ok(true)
    }
}

/// Whether a unit is of a picture that others are made from, or something all others need.
fn is_kept(unit: &[u8]) -> bool {
    let Some(head) = unit.first() else {
        return false;
    };
    match head & 31 {
        1..=5 => head >> 5 & 3 != 0,
        7 | 8 => true,
        _ => false,
    }
}

/// The first video track that can be decoded; or why there is none.
fn video(movie: Movie) -> Result<(Track, AvcConfig), Error> {
    let mut other = None;
    for mut track in movie.tracks {
        if &track.handler.0 != b"vide" {
            continue;
        }
        match &mut track.codec {
            Codec::Avc(config) => {
                let config = config.clone();
                return Ok((track, config));
            }
            Codec::Other(kind) => other = other.or(Some(*kind)),
            Codec::Aac(_) => {}
        }
    }
    Err(other.map_or(Error::NoVideo, Error::Unknown))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_others_are_made_from() {
        assert!(is_kept(&[0x65]) && is_kept(&[0x41]) && is_kept(&[0x67]) && is_kept(&[0x68]));
        assert!(!is_kept(&[0x01]) && !is_kept(&[0x06, 5]) && !is_kept(&[]));
    }
}
