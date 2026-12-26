//! # sora-media — playing files
//!
//! A [`Track`] is a file of sound on its way to the loudspeakers: read and decoded a bit ahead
//! (`sora_audio`), at the device's rate, into a stream (`sora_rt::audio`). Whoever has one calls
//! [`Track::pump`] each time the stream is `WRITABLE`: three times a second, for a fraction of a
//! millisecond each, so it needs no thread of its own.
//!
//! A [`Video`] is the pictures of a file (`sora_film`), decoded a few ahead by a thread of their own:
//! they take a good part of a processor. A [`Player`] has both, and one clock for them: the sound
//! that is heard, so that they stay together however slow the computer is.

#![no_std]

extern crate alloc;

use alloc::boxed::Box;
use alloc::vec::Vec;
use core::fmt;

use sora_audio::{Decoder, Input, Resampler, Sound};
use sora_rt::Error;
use sora_rt::audio::{Frame, RATE, RUNNING, Stream};
use sora_rt::fs::File;
use sora_rt::handle::{AsHandle, Handle};
use sora_rt::time::{Duration, Instant};

mod player;
mod video;

pub use player::Player;
pub use sora_film::Picture;
pub use video::Video;

/// Why a file cannot be played.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Why {
    /// It cannot be opened.
    File(Error),
    /// It is no sound file, or one that is not known here, or damaged.
    Format(sora_audio::Error),
    /// The same for a video.
    Video(sora_film::Error),
    /// There is no sound device (`NOT_FOUND`), or it does not work.
    Device(Error),
}

impl fmt::Display for Why {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        use sora_audio::Error::*;
        match self {
            Why::File(e) => e.fmt(f),
            Why::Format(Read) => f.write_str("it cannot be read"),
            Why::Format(Unknown) => f.write_str("not a file of sound or video that is known here"),
            Why::Format(NoSound) => f.write_str("there is no sound in it"),
            Why::Format(Unsupported(what)) => write!(f, "{what} cannot be played"),
            Why::Format(Damaged(what)) => write!(f, "damaged: {what}"),
            Why::Video(e) => e.fmt(f),
            Why::Device(Error::NOT_FOUND) => f.write_str("this computer has no sound device"),
            Why::Device(e) => write!(f, "the sound device does not work: {e}"),
        }
    }
}

impl From<sora_audio::Error> for Why {
    fn from(e: sora_audio::Error) -> Why {
        Why::Format(e)
    }
}

struct FromFile(File);

impl Input for FromFile {
    fn read_at(&mut self, at: u64, buf: &mut [u8]) -> sora_audio::Result<usize> {
        let n = self.0.read_at(buf, at);
        n.map_err(|_| sora_audio::Error::Read)
    }
}

/// A file being played.
pub struct Track {
    decoder: Decoder,
    sound: Sound,
    resampler: Resampler,
    stream: Stream,
    /// The last frames from the file, at its rate and at the device's.
    raw: Vec<[f32; 2]>,
    made: Vec<[f32; 2]>,
    /// The same as the device takes them, and how many of them the stream has.
    ready: Vec<Frame>,
    written: usize,
    /// The file has no more.
    done: bool,
    /// Its stream stands still until it is full: the first part alone would be over before a busy
    /// machine has the next.
    held: bool,
    /// So does it while this is wanted.
    paused: bool,
    /// The place that was gone to last, and what the stream had given to the device until then.
    from: Duration,
    before: u64,
}

impl Track {
    /// Opens a file, ready to play from its start.
    pub fn open(path: &str) -> Result<Track, Why> {
        let file = File::open(path).map_err(Why::File)?;
        let decoder = Decoder::open(Box::new(FromFile(file)))?;
        let sound = decoder.sound();
        let stream = Stream::open().map_err(Why::Device)?;
        stream.pause().map_err(Why::Device)?;
        Ok(Track {
            decoder,
            sound,
            resampler: Resampler::new(sound.rate, RATE),
            stream,
            raw: Vec::new(),
            made: Vec::new(),
            ready: Vec::new(),
            written: 0,
            done: false,
            held: true,
            paused: false,
            from: Duration::ZERO,
            before: 0,
        })
    }

    pub fn sound(&self) -> Sound {
        self.sound
    }

    /// How long it is, if the file says so.
    pub fn length(&self) -> Option<Duration> {
        let frames = self.sound.frames? as u128;
        Some(Duration::from_micros(
            (frames * 1_000_000 / self.sound.rate.max(1) as u128) as u64,
        ))
    }

    /// Writes as much as the stream has room for. False once it has everything.
    pub fn pump(&mut self) -> Result<bool, Why> {
        loop {
            while self.written < self.ready.len() {
                match self.stream.write(&self.ready[self.written..]) {
                    Ok(0) => {
                        self.release()?;
                        return Ok(true);
                    }
                    Ok(n) => self.written += n,
                    Err(e) => return Err(Why::Device(e)),
                }
            }
            if self.done {
                self.release()?;
                return Ok(false);
            }
            self.raw.clear();
            self.made.clear();
            if self.decoder.next(&mut self.raw)? {
                self.resampler.push(&self.raw, &mut self.made);
            } else {
                self.resampler.finish(&mut self.made);
                self.done = true;
            }
            self.ready.clear();
            self.ready.extend(self.made.iter().map(|f| f.map(sample)));
            self.written = 0;
        }
    }

    /// There is enough to start with.
    fn release(&mut self) -> Result<(), Why> {
        match core::mem::take(&mut self.held) && !self.paused {
            true => self.stream.play().map_err(Why::Device),
            false => Ok(()),
        }
    }

    /// Everything was heard.
    pub fn finished(&self) -> bool {
        let heard = match self.stream.info() {
            Ok(i) => i.queued == 0 && (i.heard >= i.taken || i.flags & RUNNING == 0),
            Err(_) => true,
        };
        self.done && self.written == self.ready.len() && heard
    }

    /// What is heard now.
    pub fn position(&self) -> Duration {
        let heard = self
            .stream
            .info()
            .map_or(0, |i| i.heard.saturating_sub(self.before));
        let at = self.from + Duration::from_micros(heard * 1_000_000 / RATE as u64);
        self.length().map_or(at, |end| at.min(end))
    }

    /// Goes to a place, or to the end; what was written and not heard yet is not heard.
    pub fn seek(&mut self, to: Duration) -> Result<(), Why> {
        let to = self.length().map_or(to, |end| to.min(end));
        let frame = to.as_micros() * self.sound.rate as u128 / 1_000_000;
        self.held = true;
        self.stream.pause().map_err(Why::Device)?;
        self.stream.clear().map_err(Why::Device)?;
        self.before = self.stream.info().map_err(Why::Device)?.taken;
        self.from = to;
        self.resampler.clear();
        self.ready.clear();
        (self.written, self.done) = (0, false);
        Ok(self.decoder.seek(frame as u64)?)
    }

    /// Stops, or goes on where it stopped.
    pub fn pause(&mut self, on: bool) -> Result<(), Why> {
        self.paused = on;
        let r = match on || self.held {
            true => self.stream.pause(),
            false => self.stream.play(),
        };
        r.map_err(Why::Device)
    }

    /// Its own volume, up to `sora_rt::audio::UNITY`.
    pub fn set_volume(&self, v: u32) -> Result<(), Why> {
        self.stream.set_volume(v).map_err(Why::Device)
    }

    /// Waits until it is time for [`pump`](Track::pump), or until `deadline`.
    pub fn wait(&self, deadline: Option<Instant>) {
        let _ = self.stream.wait(deadline);
    }
}

/// `WRITABLE` when it is time for [`Track::pump`].
impl AsHandle for Track {
    fn as_handle(&self) -> &Handle {
        self.stream.as_handle()
    }
}

/// The nearest of 65536 steps.
fn sample(v: f32) -> i16 {
    let v = v * 32768.0;
    (v + if v < 0.0 { -0.5 } else { 0.5 }) as i16
}

/// Two notes, one over the other, for half a second: what a test of the sound plays. Returns once
/// they were heard.
pub fn chime() -> sora_rt::Result<()> {
    const NOTES: [(f64, usize); 2] = [(659.26, 0), (880.0, 6_000)];
    let stream = Stream::open()?;
    let mut frames = Vec::with_capacity(27_000);
    for i in 0..27_000 {
        let mut v = 0.0;
        for (hz, from) in NOTES {
            if i >= from {
                // Each rises for a moment and dies away.
                let t = (i - from) as f32;
                let loud = (t / 240.0).min(1.0) * (1.0 - t / 27_000.0).max(0.0);
                v += 0.3 * loud * loud * loud * sora_audio::sine(hz * t as f64 / RATE as f64);
            }
        }
        frames.push([sample(v); 2]);
    }
    let mut left = &frames[..];
    while !left.is_empty() {
        left = &left[stream.write(left)?..];
        stream.wait(None)?;
    }
    stream.finish()
}

/// A time as `3:07` or `1:02:07`.
pub struct Clock(pub Duration);

impl fmt::Display for Clock {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let s = self.0.as_secs();
        match s / 3600 {
            0 => write!(f, "{}:{:02}", s / 60, s % 60),
            h => write!(f, "{h}:{:02}:{:02}", s / 60 % 60, s % 60),
        }
    }
}
