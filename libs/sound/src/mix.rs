//! Mixing: every program that plays sound has a [`Queue`]; each period (10 ms) the device's
//! interrupt takes a period's frames from each, adds them up and gives the device the sum.
//!
//! **No clicks.** A volume moves to its new value over a few milliseconds ([`STEP`]); sound that
//! ends in the middle of a wave (a pause, a seek, a program that came late) dies away over
//! [`FADE`] frames, and comes back rising from silence.
//!
//! **What is being heard.** The device holds [`PERIODS`] periods: a period mixed now is heard
//! after the ones in front of it. Each queue remembers how much it gave to the last ones, so
//! [`Queue::heard`] can say which of its frames is at the loudspeaker: the clock pictures are
//! shown by.

use alloc::vec::Vec;

/// Frames (a sample for the left, one for the right) a second.
pub const RATE: u32 = 48_000;
/// Frames in a period: 10 ms.
pub const PERIOD: usize = 480;
/// Periods the device holds.
pub const PERIODS: usize = 4;
/// Volume 1: samples as they are.
pub const UNITY: u32 = 1 << 15;
/// Most a volume changes from a frame to the next: all the way in 256 frames (5 ms).
const STEP: i32 = UNITY as i32 / 256;
/// Frames in which cut sound dies away (2.7 ms).
const FADE: usize = 128;

/// A frame: left, right.
pub type Frame = [i16; 2];
/// A period being added up.
pub type Sum = [[i32; 2]; PERIOD];

/// The sound of one program, waiting to be mixed.
pub struct Queue {
    /// A ring of the frames written and not taken yet.
    ring: Vec<Frame>,
    head: usize,
    len: usize,
    playing: bool,
    /// Its own volume, and the volume (with the machine's) its last frame had, in
    /// [`UNITY`]ths.
    volume: u32,
    level: i32,
    /// It has sounded before: it comes back from silence.
    sounded: bool,
    /// The last frame mixed, volume included: what cut sound dies away from.
    last: [i32; 2],
    /// Frames taken since the start.
    taken: u64,
    /// For the last periods mixed, oldest first: frames taken before, and in it.
    recent: [(u64, u32); PERIODS],
    /// Times it ran out of frames while playing.
    dry: u32,
}

impl Queue {
    /// An empty queue for `capacity` frames, playing; `None` without memory.
    pub fn new(capacity: usize) -> Option<Queue> {
        let mut ring = Vec::new();
        ring.try_reserve_exact(capacity).ok()?;
        ring.resize(capacity, [0; 2]);
        Some(Queue {
            ring,
            head: 0,
            len: 0,
            playing: true,
            volume: UNITY,
            level: 0,
            sounded: false,
            last: [0; 2],
            taken: 0,
            recent: [(0, 0); PERIODS],
            dry: 0,
        })
    }

    /// Frames waiting.
    pub fn len(&self) -> usize {
        self.len
    }

    /// Nothing waits.
    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// Frames that can be written now.
    pub fn room(&self) -> usize {
        self.ring.len() - self.len
    }

    /// Appends as many of `frames` as there is room for; returns how many.
    pub fn push(&mut self, frames: &[Frame]) -> usize {
        let n = frames.len().min(self.room());
        let at = (self.head + self.len) % self.ring.len().max(1);
        let first = n.min(self.ring.len() - at);
        self.ring[at..at + first].copy_from_slice(&frames[..first]);
        self.ring[..n - first].copy_from_slice(&frames[first..n]);
        self.len += n;
        n
    }

    /// Forgets the frames that wait (a seek). Those the device holds are still heard.
    pub fn clear(&mut self) {
        self.head = 0;
        self.len = 0;
    }

    /// Goes on (`true`) or stops taking frames.
    pub fn play(&mut self, on: bool) {
        self.playing = on;
    }

    /// Not paused.
    pub fn playing(&self) -> bool {
        self.playing
    }

    /// Its own volume, up to [`UNITY`].
    pub fn set_volume(&mut self, v: u32) {
        self.volume = v.min(UNITY);
    }

    /// The device has something to do for it: frames to play or a sound to let die away.
    pub fn active(&self) -> bool {
        (self.playing && self.len > 0) || self.last != [0; 2]
    }

    /// Times it ran out of frames while playing.
    pub fn dry(&self) -> u32 {
        self.dry
    }

    /// Frames taken for the device since the start.
    pub fn taken(&self) -> u64 {
        self.taken
    }

    /// Adds the next period of this queue to `sum`. `master`: the machine's volume, up to
    /// [`UNITY`]. To be called once for every period the device is given, also when there is
    /// nothing to play: the clock counts them.
    pub fn mix(&mut self, sum: &mut Sum, master: u32) {
        let n = if self.playing {
            self.len.min(PERIOD)
        } else {
            0
        };
        self.recent.rotate_left(1);
        self.recent[PERIODS - 1] = (self.taken, n as u32);
        self.taken += n as u64;
        if n > 0 {
            let target = (self.volume * master.min(UNITY) / UNITY) as i32;
            if !self.sounded {
                // The first sound starts as it is: nothing was cut.
                self.sounded = true;
                self.level = target;
            }
            let first = n.min(self.ring.len() - self.head);
            let (a, b) = (
                &self.ring[self.head..self.head + first],
                &self.ring[..n - first],
            );
            let mut level = self.level;
            if level == target {
                for (s, f) in sum.iter_mut().zip(a.iter().chain(b)) {
                    s[0] += (f[0] as i32 * level) >> 15;
                    s[1] += (f[1] as i32 * level) >> 15;
                }
            } else {
                for (s, f) in sum.iter_mut().zip(a.iter().chain(b)) {
                    level += (target - level).clamp(-STEP, STEP);
                    s[0] += (f[0] as i32 * level) >> 15;
                    s[1] += (f[1] as i32 * level) >> 15;
                }
            }
            self.level = level;
            let end = self.ring[(self.head + n - 1) % self.ring.len()];
            self.last = end.map(|v| (v as i32 * level) >> 15);
            self.head = (self.head + n) % self.ring.len();
            self.len -= n;
        }
        if n < PERIOD {
            if n > 0 && self.playing {
                self.dry += 1;
            }
            // Cut: let the last frame die away, and come back from silence.
            if self.last != [0; 2] {
                for (i, s) in sum[n..].iter_mut().take(FADE).enumerate() {
                    let left = (FADE - 1 - i) as i32;
                    s[0] += self.last[0] * left / FADE as i32;
                    s[1] += self.last[1] * left / FADE as i32;
                }
                self.last = [0; 2];
            }
            self.level = 0;
        }
    }

    /// The device stopped after playing everything it had.
    pub fn settle(&mut self) {
        self.recent = [(self.taken, 0); PERIODS];
    }

    /// Frames heard so far, `since` frames after the last call of [`Queue::mix`].
    pub fn heard(&self, since: usize) -> u64 {
        // The oldest period the device holds is the one at the loudspeaker.
        let (before, n) = self.recent[0];
        before + (n as u64).min(since as u64)
    }
}

/// How many periods of the device's ring were played, when period `next` is the next to be filled
/// and the device is at frame `at` of the ring. Its position may lag behind the interrupt a little;
/// and the interrupt may come once more for a period that was filled already, when the one before
/// was late. In both `at` is in `next`: near its end, or near its start.
pub fn played(next: usize, at: usize) -> usize {
    let at = at.min(PERIODS * PERIOD - 1);
    match (at / PERIOD + PERIODS - next) % PERIODS {
        0 => usize::from(at % PERIOD >= PERIOD / 2),
        n => n,
    }
}

/// The sum as samples: what does not fit is cut.
pub fn finish(sum: &Sum, out: &mut [Frame; PERIOD]) {
    for (o, s) in out.iter_mut().zip(sum) {
        *o = s.map(|v| v.clamp(i16::MIN as i32, i16::MAX as i32) as i16);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::vec;

    fn queue(frames: &[Frame]) -> Queue {
        let mut q = Queue::new(4096).unwrap();
        assert_eq!(q.push(frames), frames.len());
        q
    }

    /// `n` periods of what `qs` play.
    fn run(qs: &mut [&mut Queue], n: usize, master: u32) -> Vec<Frame> {
        let mut all = Vec::new();
        for _ in 0..n {
            let mut sum = [[0; 2]; PERIOD];
            for q in qs.iter_mut() {
                q.mix(&mut sum, master);
            }
            let mut out = [[0; 2]; PERIOD];
            finish(&sum, &mut out);
            all.extend(out);
        }
        all
    }

    fn largest_jump(v: &[Frame]) -> i32 {
        v.windows(2)
            .map(|w| (w[1][0] as i32 - w[0][0] as i32).abs())
            .max()
            .unwrap()
    }

    #[test]
    fn one_queue_comes_out_as_it_went_in() {
        let f: Vec<Frame> = (0..2 * PERIOD as i32 + 100)
            .map(|i| {
                [
                    (i * 37 % 60_000 - 30_000) as i16,
                    (i * 91 % 60_000 - 30_000) as i16,
                ]
            })
            .collect();
        let mut q = queue(&f);
        let out = run(&mut [&mut q], 3, UNITY);
        assert_eq!(out[..f.len()], f[..]);
        // Then it dies away and is silent.
        assert_eq!(out[f.len() + FADE], [0, 0]);
        assert!(out[f.len() + FADE..].iter().all(|f| *f == [0, 0]));
        assert_eq!(
            (q.dry(), q.taken(), q.len(), q.active()),
            (1, f.len() as u64, 0, false)
        );
    }

    #[test]
    fn queues_add_up_and_what_is_too_loud_is_cut() {
        let (mut a, mut b, mut c) = (
            queue(&[[1000, -1000]; PERIOD]),
            queue(&[[-300, 5]; PERIOD]),
            queue(&[[30_000, -30_000]; PERIOD]),
        );
        assert_eq!(run(&mut [&mut a, &mut b], 1, UNITY)[7], [700, -995]);
        let (mut a, mut b) = (
            queue(&[[30_000, -30_000]; PERIOD]),
            queue(&[[10_000, -10_000]; PERIOD]),
        );
        assert!(
            run(&mut [&mut a, &mut b, &mut c], 1, UNITY)
                .iter()
                .all(|f| *f == [32767, -32768])
        );
        // At a third of the volume the same three fit: they are turned down before they are
        // added.
        let mut qs = [30_000i16, 10_000, 30_000].map(|v| queue(&[[v, -v]; PERIOD]));
        let mut qs: Vec<&mut Queue> = qs.iter_mut().collect();
        let v = run(&mut qs, 1, UNITY / 3)[100][0];
        assert!((23_325..=23_335).contains(&v), "{v}");
    }

    #[test]
    fn the_ring_goes_round() {
        let mut q = Queue::new(1000).unwrap();
        let (mut x, mut want, mut got) = (0i32, Vec::<Frame>::new(), Vec::<Frame>::new());
        for step in 0..200 {
            let f: Vec<Frame> = (0..(step * 131) % 700)
                .map(|_| {
                    x += 1;
                    [(x % 20_000) as i16, (x % 777) as i16]
                })
                .collect();
            let n = q.push(&f);
            assert_eq!(n, f.len().min(n));
            want.extend(&f[..n]);
            x -= (f.len() - n) as i32;
            let mut sum = [[0; 2]; PERIOD];
            let before = q.len();
            q.mix(&mut sum, UNITY);
            got.extend(
                sum[..before.min(PERIOD)]
                    .iter()
                    .map(|s| s.map(|v| v as i16)),
            );
        }
        // Whatever the volume did where it ran dry, the frames are the right ones.
        assert_eq!(got.len(), q.taken() as usize);
        assert_eq!(got.len() + q.len(), want.len());
        let close = got.iter().zip(&want).filter(|(a, b)| a == b).count();
        assert!(close * 10 > got.len() * 3, "{close} of {}", got.len());
        assert!(got.iter().zip(&want).all(|(a, b)| a[0].abs() <= b[0].abs()));
    }

    #[test]
    fn a_volume_moves_without_a_jump() {
        let mut q = queue(&[[20_000, 20_000]; 4 * PERIOD]);
        let mut out = run(&mut [&mut q], 1, UNITY);
        q.set_volume(UNITY / 4);
        out.extend(run(&mut [&mut q], 1, UNITY));
        out.extend(run(&mut [&mut q], 1, UNITY / 2));
        out.extend(run(&mut [&mut q], 1, 0));
        assert!(largest_jump(&out) < 100, "{}", largest_jump(&out));
        assert_eq!(
            [PERIOD - 1, 2 * PERIOD - 1, 3 * PERIOD - 1, 4 * PERIOD - 1].map(|i| out[i][0]),
            [20_000, 5_000, 2_500, 0]
        );
        // Louder than as it is: no.
        q.set_volume(10 * UNITY);
        assert_eq!(q.volume, UNITY);
    }

    #[test]
    fn a_pause_and_what_follows_make_no_click() {
        let mut q = queue(&[[-25_000, 25_000]; 5 * PERIOD]);
        let mut out = run(&mut [&mut q], 1, UNITY);
        assert_eq!(out[0], [-25_000, 25_000], "the first sound is not softened");
        q.play(false);
        out.extend(run(&mut [&mut q], 2, UNITY));
        assert!(!q.active());
        assert_eq!(
            (q.len(), q.taken()),
            (4 * PERIOD, PERIOD as u64),
            "a pause loses nothing"
        );
        q.play(true);
        out.extend(run(&mut [&mut q], 1, UNITY));
        assert_eq!(out[4 * PERIOD - 1], [-25_000, 25_000]);
        // A seek.
        q.clear();
        out.extend(run(&mut [&mut q], 1, UNITY));
        q.push(&[[12_000, 0]; PERIOD]);
        out.extend(run(&mut [&mut q], 2, UNITY));
        assert!(largest_jump(&out[1..]) < 250, "{}", largest_jump(&out[1..]));
        assert_eq!(out.last(), Some(&[0, 0]));
        assert_eq!(
            q.dry(),
            0,
            "neither a pause, a seek nor an end at a period's edge is running dry"
        );
    }

    #[test]
    fn the_clock_says_what_is_heard() {
        let mut q = Queue::new(8 * PERIOD).unwrap();
        let mut sum = [[0; 2]; PERIOD];
        q.push(&vec![[1, 1]; 5 * PERIOD + 100]);
        // The start: the device takes four periods and plays the first at once.
        for _ in 0..PERIODS {
            q.mix(&mut sum, UNITY);
        }
        assert_eq!(
            (q.heard(0), q.heard(100), q.heard(PERIOD), q.heard(9999)),
            (0, 100, 480, 480)
        );
        // From then on one period each time the one before was played.
        for k in 1..=5u64 {
            q.mix(&mut sum, UNITY);
            assert_eq!(q.heard(0), k * PERIOD as u64);
        }
        assert_eq!(
            q.heard(300),
            5 * PERIOD as u64 + 100,
            "the end is not passed"
        );
        q.mix(&mut sum, UNITY);
        assert_eq!(q.heard(0), 5 * PERIOD as u64 + 100);
        // A queue that starts while the device runs waits for what it already holds.
        let mut late = Queue::new(8 * PERIOD).unwrap();
        for _ in 0..PERIODS {
            late.mix(&mut sum, UNITY);
        }
        late.push(&vec![[1, 1]; 2 * PERIOD]);
        for (k, want) in [(1, 0), (2, 0), (3, 0), (4, 5)] {
            late.mix(&mut sum, UNITY);
            assert_eq!(late.heard(5), want, "period {k}");
        }
        // The device stopped: everything taken was heard.
        late.settle();
        assert_eq!(late.heard(0), 2 * PERIOD as u64);
    }

    #[test]
    fn a_period_is_filled_once() {
        for next in 0..PERIODS {
            let at = |frames: usize| (next * PERIOD + frames) % (PERIODS * PERIOD);
            assert_eq!(played(next, at(PERIOD + 3)), 1, "in time");
            assert_eq!(played(next, at(PERIOD - 3)), 1, "the position lags");
            assert_eq!(
                played(next, at(2 * PERIOD + 1)),
                2,
                "the interrupt was late"
            );
            assert_eq!(
                played(next, at(2)),
                0,
                "and came again: nothing new was played"
            );
        }
        // The end of the ring, before it says that it is at the start again.
        assert_eq!(played(PERIODS - 1, PERIODS * PERIOD), 1);
    }

    #[test]
    fn nothing_overflows() {
        let mut qs: Vec<Queue> = (0..64)
            .map(|_| queue(&[[i16::MIN, i16::MAX]; PERIOD]))
            .collect();
        let mut refs: Vec<&mut Queue> = qs.iter_mut().collect();
        let out = run(&mut refs, 2, u32::MAX);
        assert_eq!(out[0], [-32768, 32767]);
        assert_eq!(out[2 * PERIOD - 1], [0, 0]);
        assert_eq!(Queue::new(0).unwrap().push(&[[1, 1]]), 0);
    }
}
