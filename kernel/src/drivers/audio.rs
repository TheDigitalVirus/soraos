//! Sound out: the streams programs play and the one device they are heard through.
//!
//! A program's [`Stream`] is a queue of frames (`sora_sound::mix`) in kernel memory, filled by
//! `AUDIO_WRITE`. The device's interrupt asks for one period (10 ms) at a time ([`fill`]); the
//! streams are added up there, which takes a few microseconds, so sound needs no thread and no
//! daemon and does not depend on the scheduler. Any number of programs is heard at once, each at
//! its own volume and all at the machine's ([`set_master`]).
//!
//! The device runs only while there is something to hear: the first frame starts it, and half a
//! second of silence stops it (from a thread: stopping sleeps), after which nothing here uses
//! the processor.
//!
//! Drivers: `virtio::snd` (virtual machines) and [`hda`](super::hda) (PCs). The first one that
//! has an output registers itself with [`register`]; HD Audio codecs are read by a thread of
//! their own after boot, and [`device`] waits for it.

use alloc::boxed::Box;
use alloc::sync::Arc;
use alloc::vec::Vec;
use core::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering, fence};
use core::time::Duration;

use sora_abi::audio as abi;
use sora_sound::mix::{self, Frame, PERIOD, PERIODS, Queue, RATE, Sum, UNITY};

use crate::object::{Error, KResult, SignalState};
use crate::proc::usercopy::slice_bytes;
use crate::sync::{Event, Mutex, Once, SpinLock, WaitQueue};
use crate::{info, sched, time, warn};

const _: () = assert!(abi::RATE == RATE && abi::UNITY == UNITY && abi::PERIOD == PERIOD as u32);

/// A sound device.
pub trait SoundDevice: Send + Sync {
    /// What to call it.
    fn describe(&self) -> abi::Device;
    /// Starts playing: takes [`PERIODS`] periods from [`fill`], then one more each time one has
    /// been played, from its interrupt. May sleep.
    fn start(&self) -> Result<(), &'static str>;
    /// Stops. Once this returns, [`fill`] is not called any more. May sleep.
    fn stop(&self);
}

/// Periods with nothing to hear after which the device is stopped.
const QUIET: u32 = 50;
/// How long the first stream waits for a device whose driver is still looking.
const LOOKING: Duration = Duration::from_secs(3);

static DEVICE: Once<&'static dyn SoundDevice> = Once::new();
/// Drivers that are still looking for an output, and the news that one stopped.
static PENDING: AtomicU32 = AtomicU32::new(0);
static LOOKED: Event = Event::new();

/// The device is running (or being started). Changed under [`POWER`].
static RUNNING: AtomicBool = AtomicBool::new(false);
/// Starting and stopping, one at a time.
static POWER: Mutex<()> = Mutex::new(());
/// Periods in a row with nothing to hear.
static QUIET_FOR: AtomicU32 = AtomicU32::new(0);
/// A closed stream has died away and can be dropped.
static SWEEP: AtomicBool = AtomicBool::new(false);
/// When the last period was mixed (ns).
static LAST: AtomicU64 = AtomicU64::new(0);
/// The machine's volume.
static MASTER: AtomicU32 = AtomicU32::new(UNITY);
/// Work for the thread that stops the device.
static WORK: WaitQueue = WaitQueue::new();
static WORKER: Once<bool> = Once::new();

struct Mixing {
    streams: Vec<Arc<Stream>>,
    /// Working memory: too large for an interrupt's stack.
    scratch: Option<Box<(Sum, [Frame; PERIOD])>>,
}

static MIXING: SpinLock<Mixing> = SpinLock::new(Mixing {
    streams: Vec::new(),
    scratch: None,
});

struct State {
    queue: Queue,
    /// `WRITABLE` while at most this many frames wait.
    wake_at: usize,
    /// The largest position told: it never goes back.
    heard: u64,
    closed: bool,
}

/// The sound of one program (`AUDIO_OPEN`).
pub struct Stream {
    pid: u64,
    pub signals: SignalState,
    state: SpinLock<State>,
}

/// A driver starts looking for an output in a thread of its own; it ends with [`looked`].
pub fn looking() {
    PENDING.fetch_add(1, Ordering::AcqRel);
}

pub fn looked() {
    PENDING.fetch_sub(1, Ordering::AcqRel);
    LOOKED.set();
}

/// Driver side: offers a device. The first one is used.
pub fn register(d: &'static dyn SoundDevice) {
    let mut m = MIXING.lock();
    if m.scratch.is_none() {
        m.scratch = Some(Box::new(([[0; 2]; PERIOD], [[0; 2]; PERIOD])));
    }
    drop(m);
    if DEVICE.set(d).is_err() {
        info!(
            "audio: {} is not used: there is a device already",
            d.describe().name()
        );
    }
}

/// The device, once every driver has looked.
pub fn device() -> Option<&'static dyn SoundDevice> {
    if DEVICE.get().is_none() {
        let done = || PENDING.load(Ordering::Acquire) == 0 || DEVICE.get().is_some();
        let deadline = time::Instant::now() + LOOKING;
        while !done() && time::Instant::now() < deadline {
            LOOKED.reset();
            if !done() {
                LOOKED.wait_timeout(Duration::from_millis(200));
            }
        }
    }
    DEVICE.get().copied()
}

/// The machine's volume, up to [`UNITY`].
pub fn set_master(v: u32) {
    MASTER.store(v.min(UNITY), Ordering::Relaxed);
}

/// Driver side, from its interrupt (or from [`SoundDevice::start`]): mixes the next period and
/// hands its bytes to `write`.
pub fn fill(write: impl FnOnce(&[u8])) {
    let master = MASTER.load(Ordering::Relaxed);
    let mut m = MIXING.lock();
    let m = &mut *m;
    let Some(scratch) = m.scratch.as_mut() else {
        return;
    };
    let (sum, out) = &mut **scratch;
    *sum = [[0; 2]; PERIOD];
    LAST.store(time::now_ns(), Ordering::Release);
    let mut busy = false;
    let mut gone = false;
    for s in &m.streams {
        let mut st = s.state.lock();
        busy |= st.queue.active();
        st.queue.mix(sum, master);
        gone |= st.closed && !st.queue.active();
        if st.queue.len() <= st.wake_at {
            s.signals.update(0, sora_abi::signals::WRITABLE);
        }
    }
    mix::finish(sum, out);
    // Little-endian samples, as the devices take them.
    const { assert!(cfg!(target_endian = "little")) };
    write(slice_bytes(&out[..]));
    let quiet = if busy {
        QUIET_FOR.store(0, Ordering::Relaxed);
        0
    } else {
        QUIET_FOR.fetch_add(1, Ordering::Relaxed) + 1
    };
    if gone {
        SWEEP.store(true, Ordering::Release);
    }
    if gone || quiet == QUIET || (quiet > QUIET && quiet.is_multiple_of(100)) {
        WORK.wake_all();
    }
}

/// Something is to be heard: the device runs when this returns.
fn run() -> KResult<()> {
    // The frame just queued is seen by `worker` before it stops the device, or its stop is seen
    // here.
    fence(Ordering::SeqCst);
    if RUNNING.load(Ordering::SeqCst) {
        return Ok(());
    }
    let d = device().ok_or(Error::NOT_FOUND)?;
    WORKER.call_once(|| {
        let ok = sched::spawn("audio", worker).is_ok();
        if !ok {
            warn!("audio: no thread to stop the device with: it stays on");
        }
        ok
    });
    let _power = POWER.lock();
    if RUNNING.load(Ordering::SeqCst) {
        return Ok(());
    }
    QUIET_FOR.store(0, Ordering::Relaxed);
    RUNNING.store(true, Ordering::SeqCst);
    if let Err(why) = d.start() {
        RUNNING.store(false, Ordering::SeqCst);
        warn!("audio: {}: {}", d.describe().name(), why);
        return Err(Error::IO);
    }
    Ok(())
}

/// Stops the device after a while of silence, and drops the streams of programs that are gone.
fn worker() {
    let idle = || RUNNING.load(Ordering::SeqCst) && QUIET_FOR.load(Ordering::Relaxed) >= QUIET;
    loop {
        WORK.wait_until(|| idle() || SWEEP.load(Ordering::Acquire));
        if SWEEP.swap(false, Ordering::AcqRel) {
            sweep();
        }
        let _power = POWER.lock();
        if !idle() {
            continue;
        }
        RUNNING.store(false, Ordering::SeqCst);
        fence(Ordering::SeqCst);
        let streams = MIXING.lock().streams.clone();
        if streams.iter().any(|s| s.state.lock().queue.active()) {
            // A frame came in at the last moment: its writer saw the device running.
            QUIET_FOR.store(0, Ordering::Relaxed);
            RUNNING.store(true, Ordering::SeqCst);
            continue;
        }
        if let Some(d) = DEVICE.get() {
            d.stop();
        }
        for s in &streams {
            s.state.lock().queue.settle();
        }
    }
}

/// Drops closed streams that have died away. In thread context: their memory goes with them.
fn sweep() {
    let mut gone = Vec::new();
    let mut m = MIXING.lock();
    let mut i = 0;
    while i < m.streams.len() {
        let s = &m.streams[i];
        let st = s.state.lock();
        let done = st.closed && (!st.queue.active() || !RUNNING.load(Ordering::SeqCst));
        drop(st);
        if done && gone.try_reserve(1).is_ok() {
            gone.push(m.streams.swap_remove(i));
        } else {
            i += 1;
        }
    }
    drop(m);
    drop(gone);
}

impl Stream {
    /// A new stream for process `pid`. `NOT_FOUND`: the machine has no sound device; `LIMIT`:
    /// too many streams.
    pub fn open(pid: u64) -> KResult<Arc<Stream>> {
        device().ok_or(Error::NOT_FOUND)?;
        let queue = Queue::new(abi::QUEUE_FRAMES as usize).ok_or(Error::NO_MEMORY)?;
        let s = Arc::new(Stream {
            pid,
            signals: SignalState::new(sora_abi::signals::WRITABLE),
            state: SpinLock::new(State {
                queue,
                wake_at: abi::QUEUE_FRAMES as usize / 2,
                heard: 0,
                closed: false,
            }),
        });
        sweep();
        let mut m = MIXING.lock();
        if m.streams.len() >= abi::STREAMS_MAX
            || m.streams.iter().filter(|s| s.pid == pid).count() >= abi::STREAMS_PER_PROCESS
        {
            return Err(Error::LIMIT);
        }
        m.streams.try_reserve(1).map_err(|_| Error::NO_MEMORY)?;
        m.streams.push(s.clone());
        Ok(s)
    }

    /// Appends as many of `frames` as there is room for and returns how many; the device plays.
    pub fn write(&self, frames: &[Frame]) -> usize {
        let mut st = self.state.lock();
        let n = st.queue.push(frames);
        self.level(&st);
        n
    }

    /// Makes sure that what was written is heard. `IO`: the device does not work.
    pub fn go(&self) -> KResult<()> {
        if self.state.lock().queue.active() {
            run()
        } else {
            Ok(())
        }
    }

    /// `WRITABLE` as the queue is now. Under the state's lock, so it cannot be a moment old.
    fn level(&self, st: &State) {
        let w = sora_abi::signals::WRITABLE;
        if st.queue.len() <= st.wake_at {
            self.signals.update(0, w);
        } else {
            self.signals.update(w, 0);
        }
    }

    pub fn room(&self) -> usize {
        self.state.lock().queue.room()
    }

    /// Goes on or pauses.
    pub fn play(&self, on: bool) -> KResult<()> {
        self.state.lock().queue.play(on);
        self.go()
    }

    /// Forgets what waits.
    pub fn clear(&self) {
        let mut st = self.state.lock();
        st.queue.clear();
        self.level(&st);
    }

    pub fn set_volume(&self, v: u32) {
        self.state.lock().queue.set_volume(v);
    }

    /// `WRITABLE` while at most `frames` wait.
    pub fn set_wake(&self, frames: usize) {
        let mut st = self.state.lock();
        st.wake_at = frames;
        self.level(&st);
    }

    pub fn info(&self) -> abi::Info {
        let mut st = self.state.lock();
        let now = time::now_ns();
        let running = RUNNING.load(Ordering::SeqCst);
        let since = now.saturating_sub(LAST.load(Ordering::Acquire));
        let since = (since.saturating_mul(RATE as u64) / 1_000_000_000).min(PERIOD as u64);
        st.heard = st.heard.max(st.queue.heard(since as usize));
        abi::Info {
            time_ns: now,
            heard: st.heard,
            taken: st.queue.taken(),
            queued: st.queue.len() as u32,
            dry: st.queue.dry(),
            flags: if st.queue.playing() { abi::PLAYING } else { 0 }
                | if running { abi::RUNNING } else { 0 },
            _reserved: 0,
        }
    }

    /// Its program is gone or has closed it: what the device has not taken is not heard.
    pub fn close(&self) {
        let mut st = self.state.lock();
        st.closed = true;
        st.queue.play(false);
        st.queue.clear();
        drop(st);
        // Out of the list now if nothing is left of it, else once it has died away.
        sweep();
    }
}

/// Streams open (the tests').
#[cfg(feature = "selftest")]
pub fn streams() -> usize {
    MIXING.lock().streams.len()
}

/// The device runs (the tests').
#[cfg(feature = "selftest")]
pub fn running() -> bool {
    RUNNING.load(Ordering::SeqCst)
}

/// The time the device's periods last, all together.
pub const HELD: Duration = Duration::from_millis((PERIODS * PERIOD * 1000 / RATE as usize) as u64);

/// Late-init stage: PCs' sound controllers (virtio sound devices were found with the others).
pub fn init() {
    super::hda::init();
}

/// A device name from text, cut to what fits.
pub fn device_info(kind: u32, name: &str, outputs: u32) -> abi::Device {
    let mut d = abi::Device {
        kind,
        outputs,
        jack: 0,
        name_len: 0,
        name: [0; abi::NAME_MAX],
    };
    let mut n = name.len().min(abi::NAME_MAX);
    while !name.is_char_boundary(n) {
        n -= 1;
    }
    d.name[..n].copy_from_slice(&name.as_bytes()[..n]);
    d.name_len = n as u32;
    d
}

/// The device's name, for the log and the tests.
#[cfg(feature = "selftest")]
pub fn device_name() -> Option<alloc::string::String> {
    device().map(|d| d.describe().name().into())
}

#[cfg(feature = "selftest")]
mod tests {
    use super::*;

    fn soon(what: &str, done: impl Fn() -> bool) {
        let deadline = time::Instant::now() + Duration::from_secs(5);
        while !done() {
            assert!(time::Instant::now() < deadline, "{what} never happened");
            sched::sleep(Duration::from_millis(1));
        }
    }

    crate::ktest!(
        fn sound_comes_and_goes() {
            if device().is_none() {
                assert!(!crate::bootargs::has("sound"), "no sound device was found");
                return;
            }
            soon("the first silence", || !running());
            let open = streams();
            let s = Stream::open(0).expect("a stream");
            assert_eq!(
                (streams(), running()),
                (open + 1, false),
                "nothing to play, nothing runs"
            );
            // Two periods and a half: the device starts, and stops once it is quiet.
            let frames = [[200, -200]; PERIOD * 5 / 2];
            assert_eq!(s.write(&frames), frames.len());
            s.go().expect("the device starts");
            assert!(running());
            soon("the end of the sound", || {
                s.info().heard == frames.len() as u64
            });
            assert_eq!(s.info().dry, 1);
            soon("the device's stop", || !running());
            let i = s.info();
            assert_eq!(
                (i.heard, i.taken, i.queued),
                (frames.len() as u64, frames.len() as u64, 0)
            );
            // A stream closed in the middle is gone once it has died away, its frames with it.
            for _ in 0..20 {
                s.write(&frames);
            }
            s.go().expect("the device starts");
            soon("the first frames", || s.info().taken > frames.len() as u64);
            let weak = Arc::downgrade(&s);
            s.close();
            drop(s);
            soon("the end of the stream", || {
                streams() == open && weak.strong_count() == 0
            });
            soon("the device's stop", || !running());
        }
    );
}
