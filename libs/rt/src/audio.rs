//! Sound: streams to play, what they come out of, the machine's volume.
//!
//! ```ignore
//! let s = Stream::open()?;                        // NOT_FOUND: no sound device
//! while !frames.is_empty() {
//!     let n = s.write(&frames)?;                  // never blocks; 0: no room now
//!     frames = &frames[n..];
//!     s.wait(None)?;                              // or wait_many for `WRITABLE`
//! }
//! s.finish()?;                                    // until the last frame was heard
//! ```
//!
//! A stream has one form: [`RATE`] frames a second of two 16-bit samples ([`Frame`]).
//! `sora_audio` turns others into it. Any number of programs is heard at once.

use sora_abi::audio::op;
use sora_abi::signals;

pub use sora_abi::audio::{
    Device, HEADPHONES, Info, LINE, PERIOD, PLAYING, QUEUE_FRAMES, RATE, RUNNING, SPEAKER, UNITY,
};

use crate::error::{Error, Result};
use crate::handle::{AsHandle, Handle};
use crate::sys;
use crate::time::{self, Duration, Instant};

/// Left, right.
pub type Frame = [i16; 2];

/// A stream of sound. It ends when the handle is dropped: what the device has not taken is not
/// heard ([`Stream::finish`] waits for it).
#[derive(Debug)]
pub struct Stream(Handle);

impl Stream {
    /// A new stream, playing as soon as something is written. `NOT_FOUND`: this machine has no
    /// sound device.
    pub fn open() -> Result<Stream> {
        // SAFETY: the kernel has just made this handle for the caller, and nobody else has it.
        sys::audio_open().map(|h| Stream(unsafe { Handle::from_raw(h) }))
    }

    /// Appends as many of `frames` as there is room for and returns how many (0: none now, wait
    /// for `WRITABLE`).
    pub fn write(&self, frames: &[Frame]) -> Result<usize> {
        match sys::audio_write(self.0.raw(), frames) {
            Err(Error::SHOULD_WAIT) => Ok(0),
            r => r,
        }
    }

    /// Goes on after [`pause`](Stream::pause).
    pub fn play(&self) -> Result<()> {
        self.control(op::PLAY, 0)
    }

    /// Stops at once, without a click; what waits stays.
    pub fn pause(&self) -> Result<()> {
        self.control(op::PAUSE, 0)
    }

    /// Forgets what waits (before writing from another place).
    pub fn clear(&self) -> Result<()> {
        self.control(op::CLEAR, 0)
    }

    /// This stream's own volume, up to [`UNITY`] (see [`gain`]).
    pub fn set_volume(&self, v: u32) -> Result<()> {
        self.control(op::VOLUME, v as u64)
    }

    /// `WRITABLE` while at most `frames` wait: how far ahead the program wants to write.
    pub fn wake_at(&self, frames: u32) -> Result<()> {
        self.control(op::WAKE, frames as u64)
    }

    fn control(&self, what: u64, value: u64) -> Result<()> {
        sys::audio_control(self.0.raw(), what, value).map(|_| ())
    }

    /// Where it is.
    pub fn info(&self) -> Result<Info> {
        let mut i = Info::default();
        sys::audio_info(self.0.raw(), &mut i)?;
        Ok(i)
    }

    /// Waits until it is time to write more.
    pub fn wait(&self, deadline: Option<Instant>) -> Result<()> {
        self.0.wait(signals::WRITABLE, deadline).map(|_| ())
    }

    /// Waits until everything written has been heard. The stream must not be paused.
    pub fn finish(&self) -> Result<()> {
        self.wake_at(0)?;
        self.wait(None)?;
        loop {
            let i = self.info()?;
            if i.queued == 0 && (i.heard >= i.taken || i.flags & RUNNING == 0) {
                return Ok(());
            }
            let left = (i.queued as u64 + i.taken - i.heard) * 1_000_000 / RATE as u64;
            time::sleep(Duration::from_micros(left.clamp(1_000, 50_000)));
        }
    }
}

impl AsHandle for Stream {
    fn as_handle(&self) -> &Handle {
        &self.0
    }
}

/// What sound comes out of. `NOT_FOUND`: nothing.
pub fn device() -> Result<Device> {
    let mut d = Device::empty();
    sys::audio_device(&mut d)?;
    Ok(d)
}

/// Sets the machine's volume (up to [`UNITY`]). `resource` needs `MANAGE`: the desktop does it.
pub fn set_master(resource: &Handle, volume: u32) -> Result<()> {
    sys::audio_master(resource.raw(), volume).map(|_| ())
}

/// The volume for a slider at `percent`: its cube, so that every part of the slider changes the
/// loudness by about as much (50 % is 18 dB less than 100 %).
pub fn gain(percent: u8) -> u32 {
    let p = percent.min(100) as u64;
    ((p * p * p * UNITY as u64 + 500_000) / 1_000_000) as u32
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_slider() {
        assert_eq!((gain(0), gain(100), gain(255)), (0, UNITY, UNITY));
        assert_eq!(gain(50), UNITY / 8);
        for p in 5..100 {
            assert!(gain(p) < gain(p + 1), "{p}");
        }
    }
}
