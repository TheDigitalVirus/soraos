//! A file being played: its sound, its pictures or both, by one clock.

use alloc::sync::Arc;

use sora_film::Picture;
use sora_rt::time::{Duration, Instant};

use crate::{Track, Video, Why};

/// Plays a file. The clock is the sound that is heard; without sound, or after it, the
/// computer's.
pub struct Player {
    sound: Option<Track>,
    video: Option<Video>,
    /// Why there is no sound, or no picture, though there is the other; or why the sound stopped.
    missing: Option<Why>,
    length: Option<Duration>,
    /// Where it was at some moment; it goes on from there unless it is paused.
    at: Duration,
    since: Instant,
    paused: bool,
}

impl Player {
    /// Opens a file and starts to play it.
    pub fn open(path: &str) -> Result<Player, Why> {
        use sora_film::Error::{Unknown, Video as Broken};
        let (sound, video) = (Track::open(path), Video::open(path));
        let (sound, video, missing) = match (sound, video) {
            (Ok(s), Ok(v)) => (Some(s), Some(v), None),
            // That a file of sound is no video is no reason to say anything.
            (Ok(s), Err(why)) => {
                let film = matches!(why, Why::Video(Unknown(_) | Broken(_)));
                (Some(s), None, Some(why).filter(|_| film))
            }
            (Err(why), Ok(v)) => {
                let silent = matches!(why, Why::Format(sora_audio::Error::NoSound));
                (None, Some(v), Some(why).filter(|_| !silent))
            }
            (Err(_), Err(why @ Why::Video(Unknown(_) | Broken(_)))) => return Err(why),
            (Err(why), Err(_)) => return Err(why),
        };
        let length = sound.as_ref().and_then(|s| s.length());
        let length = length.max(video.as_ref().map(|v| v.length()));
        Ok(Player {
            length,
            sound,
            video,
            missing,
            at: Duration::ZERO,
            since: Instant::now(),
            paused: false,
        })
    }

    pub fn sound(&self) -> Option<&Track> {
        self.sound.as_ref()
    }

    pub fn video(&self) -> Option<&Video> {
        self.video.as_ref()
    }

    /// Why only one of the two is played, or neither any more.
    pub fn missing(&self) -> Option<Why> {
        self.missing
    }

    /// How long it is, if it says so.
    pub fn length(&self) -> Option<Duration> {
        self.length
    }

    /// Where it is.
    pub fn position(&mut self) -> Duration {
        let now = Instant::now();
        let heard = self.sound.as_ref().filter(|s| !s.finished());
        match heard {
            Some(s) => self.at = s.position(),
            None if !self.paused => self.at += now - self.since,
            None => {}
        }
        self.since = now;
        self.length().map_or(self.at, |l| self.at.min(l))
    }

    /// The picture to be seen now, if it is another than before.
    pub fn picture(&mut self) -> Option<Arc<Picture>> {
        let now = self.position();
        self.video.as_ref()?.picture(now)
    }

    /// Asks the video to tell when there is another picture (see [`Video`]).
    pub fn wait(&mut self) {
        let (now, runs) = (self.position(), !self.paused);
        if let Some(v) = &self.video {
            v.wait(now, runs);
        }
    }

    /// Gives the sound what it needs: whenever it is `WRITABLE`. False once it has everything.
    /// After an error there is no sound any more, and the pictures go on without it.
    pub fn pump(&mut self) -> Result<bool, Why> {
        let Some(s) = &mut self.sound else {
            return Ok(false);
        };
        let r = s.pump();
        self.keep_sound(r)
    }

    /// Leaves the sound if it cannot go on: a clock that stands still would hold the pictures.
    fn keep_sound<T>(&mut self, r: Result<T, Why>) -> Result<T, Why> {
        if let Err(why) = r {
            self.position();
            (self.sound, self.missing) = (None, Some(why));
        }
        r
    }

    pub fn paused(&self) -> bool {
        self.paused
    }

    pub fn pause(&mut self, on: bool) -> Result<(), Why> {
        self.position();
        self.paused = on;
        let r = self.sound.as_mut().map_or(Ok(()), |s| s.pause(on));
        self.keep_sound(r)
    }

    /// Goes to a place, or to the end.
    pub fn seek(&mut self, to: Duration) -> Result<(), Why> {
        let to = self.length().map_or(to, |l| to.min(l));
        (self.at, self.since) = (to, Instant::now());
        if let Some(v) = &self.video {
            v.seek(to);
        }
        let r = self.sound.as_mut().map_or(Ok(()), |s| s.seek(to));
        self.keep_sound(r)
    }

    /// Its own volume, up to `sora_rt::audio::UNITY`.
    pub fn set_volume(&self, v: u32) -> Result<(), Why> {
        self.sound.as_ref().map_or(Ok(()), |s| s.set_volume(v))
    }

    /// All was seen and heard.
    pub fn finished(&mut self) -> bool {
        let at = self.position();
        let seen = self.video.as_ref().is_none_or(|v| {
            // The last picture stays for its time.
            v.finished() && (v.failed().is_some() || at >= v.length())
        });
        seen && self.sound.as_ref().is_none_or(|s| s.finished())
    }
}
