//! The pictures of a video file, decoded a few ahead by a thread of their own.

use alloc::boxed::Box;
use alloc::collections::VecDeque;
use alloc::sync::Arc;

use sora_film::{Film, Picture, Shown};
use sora_rt::fs::File;
use sora_rt::handle::{AsHandle, Handle};
use sora_rt::sync::{Condvar, Mutex};
use sora_rt::sysinfo::Timer;
use sora_rt::thread::{self, JoinHandle};
use sora_rt::time::{Duration, Instant};

use crate::Why;

/// Pictures that are ready at once: some take much longer to decode than others.
const READY: usize = 6;

struct FromFile(File);

impl sora_mp4::Source for FromFile {
    fn read_at(&mut self, at: u64, buf: &mut [u8]) -> Result<usize, sora_mp4::Error> {
        let n = self.0.read_at(buf, at);
        n.map_err(|_| sora_mp4::Error::Io)
    }
}

#[derive(Default)]
struct State {
    /// In the order they are shown.
    ready: VecDeque<Shown>,
    /// Where to go next, if asked to.
    go: Option<i64>,
    /// What is to be seen now: the thread leaves out what comes too late for it.
    now: i64,
    /// Pictures that came too late and were not decoded.
    left_out: u64,
    /// There are no more pictures.
    ended: bool,
    /// It cannot go on.
    failed: Option<sora_film::Error>,
    /// Somebody waits for the next picture, and it is not ready yet.
    wanted: bool,
    stop: bool,
}

struct Shared {
    state: Mutex<State>,
    /// There is room for more, or something else to do.
    work: Condvar,
    /// It is time for the next picture.
    due: Timer,
}

/// A video being played: the clock is somebody else's. Its handle is `SIGNALED` when there is
/// another picture to be seen, as [`Video::wait`] asked.
pub struct Video {
    shared: Arc<Shared>,
    thread: Option<JoinHandle<()>>,
    size: [usize; 2],
    turned: u8,
    length: Duration,
}

fn micros(d: Duration) -> i64 {
    d.as_micros().min(i64::MAX as u128) as i64
}

impl Video {
    pub(crate) fn open(path: &str) -> Result<Video, Why> {
        let file = File::open(path).map_err(Why::File)?;
        // It is large, and it moves to the thread.
        let film = Box::new(Film::open(FromFile(file)).map_err(Why::Video)?);
        let (size, turned, length) = (film.size(), film.turned(), film.length().max(0));
        let shared = Arc::new(Shared {
            state: Mutex::new(State::default()),
            work: Condvar::new(),
            due: Timer::create().map_err(Why::File)?,
        });
        let own = shared.clone();
        let thread = thread::Builder::new().spawn(move || work(film, &own));
        Ok(Video {
            shared,
            thread: Some(thread.map_err(Why::File)?),
            size,
            turned,
            length: Duration::from_micros(length as u64),
        })
    }

    /// Width and height in pixels, as it is to be shown.
    pub fn size(&self) -> [usize; 2] {
        self.size
    }

    /// Quarter turns to the right that its pictures need to stand upright (0 to 3).
    pub fn turned(&self) -> u8 {
        self.turned
    }

    pub fn length(&self) -> Duration {
        self.length
    }

    /// The picture to be seen at `now`, if that is another than before.
    pub fn picture(&self, now: Duration) -> Option<Arc<Picture>> {
        let now = micros(now);
        let mut s = self.shared.state.lock();
        s.now = now;
        let mut found = None;
        while s.ready.front().is_some_and(|p| p.at <= now) {
            found = s.ready.pop_front();
        }
        if found.is_some() {
            self.shared.work.notify_one();
        }
        found.map(|s| s.picture)
    }

    /// Asks to be told when the next picture is to be seen, if it is `now` in the video and it `runs`;
    /// if it stands still, only if there is one for this place that was not ready before.
    pub fn wait(&self, now: Duration, runs: bool) {
        let mut s = self.shared.state.lock();
        s.wanted = s.ready.is_empty() && !s.ended;
        let next = s.ready.front().map(|p| p.at.saturating_sub(micros(now)));
        let next = next.filter(|left| runs || *left <= 0);
        let left = |us: i64| Duration::from_micros(us.max(0) as u64);
        let _ = self
            .shared
            .due
            .set(next.map(|us| Instant::now() + left(us)));
    }

    /// It was heard: until the next [`Video::wait`] there is nothing to tell.
    pub fn rest(&self) {
        let _ = self.shared.due.set(None);
    }

    /// Goes to a place: the picture there is the next.
    pub fn seek(&self, to: Duration) {
        let mut s = self.shared.state.lock();
        s.ready.clear();
        (s.go, s.now, s.ended) = (Some(micros(to)), micros(to), false);
        self.shared.work.notify_one();
    }

    /// The last picture was given.
    pub fn finished(&self) -> bool {
        let s = self.shared.state.lock();
        s.ended && s.ready.is_empty()
    }

    /// Pictures that were left out because they came too late, since it was opened.
    pub fn left_out(&self) -> u64 {
        self.shared.state.lock().left_out
    }

    /// Why it stopped, if not because it was over.
    pub fn failed(&self) -> Option<sora_film::Error> {
        self.shared.state.lock().failed
    }
}

impl AsHandle for Video {
    fn as_handle(&self) -> &Handle {
        self.shared.due.as_handle()
    }
}

impl Drop for Video {
    fn drop(&mut self) {
        self.shared.state.lock().stop = true;
        self.shared.work.notify_one();
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

/// Decodes a few pictures ahead until it is told to stop.
fn work(mut film: Box<Film<FromFile>>, shared: &Shared) {
    let mut s = shared.state.lock();
    loop {
        if s.stop {
            return;
        }
        if let Some(to) = s.go.take() {
            drop(s);
            film.seek(to);
            s = shared.state.lock();
            continue;
        }
        if s.ended || s.ready.len() >= READY {
            s = shared.work.wait(s);
            continue;
        }
        let now = s.now;
        drop(s);
        let next = film.next(now);
        s = shared.state.lock();
        s.left_out = film.left_out();
        // Somewhere else in the meantime: this one is no longer wanted.
        if s.go.is_some() {
            continue;
        }
        match next {
            Ok(Some(p)) => s.ready.push_back(p),
            Ok(None) => s.ended = true,
            Err(e) => (s.ended, s.failed) = (true, Some(e)),
        }
        if core::mem::take(&mut s.wanted) {
            let _ = shared.due.set(Some(Instant::now()));
        }
    }
}
