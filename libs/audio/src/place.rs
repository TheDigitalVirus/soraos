//! Where one is in a file.

use alloc::vec::Vec;

/// Which of the frames that a decoder makes are wanted: not the silence that the encoder added at
/// the ends, nor what comes before the place that was gone to.
pub(crate) struct Cut {
    /// Where the sound of the file starts and ends, among all the frames.
    start: u64,
    end: u64,
    /// The first frame that is wanted, and the next that comes.
    from: u64,
    pub at: u64,
}

impl Cut {
    /// The sound starts at `start` and is `len` long, if that is known.
    pub fn new(start: u64, len: Option<u64>) -> Cut {
        Cut {
            start,
            end: len.map_or(u64::MAX, |n| start.saturating_add(n)),
            from: start,
            at: 0,
        }
    }

    /// Frames up to the end of the sound.
    pub fn left(&self) -> u64 {
        self.end.saturating_sub(self.at)
    }

    /// Frame `to` of the sound is wanted next: which that is among all.
    pub fn go(&mut self, to: u64) -> u64 {
        self.from = self.start.saturating_add(to).min(self.end);
        self.from
    }

    /// Of `out`, the frames after the first `old` ones just came: leaves those that are wanted.
    pub fn trim(&mut self, out: &mut Vec<[f32; 2]>, old: usize) {
        let new = (out.len() - old) as u64;
        let keep = new.min(self.left());
        let skip = self.from.saturating_sub(self.at).min(keep);
        out.truncate(old + keep as usize);
        out.drain(old..old + skip as usize);
        self.at += new;
    }
}

/// Where the parts of a file are that only say how long they are themselves: every 64th that was
/// passed.
#[derive(Default)]
pub(crate) struct Index(Vec<u64>);

const EVERY: u64 = 64;

impl Index {
    /// Part `n` is at byte `place`.
    pub fn note(&mut self, n: u64, place: u64) {
        if n.is_multiple_of(EVERY) && n / EVERY == self.0.len() as u64 {
            self.0.push(place);
        }
    }

    /// The last known one that is not after `n`, and its place.
    pub fn before(&self, n: u64) -> (u64, u64) {
        let k = (n / EVERY).min(self.0.len().saturating_sub(1) as u64);
        (k * EVERY, self.0.get(k as usize).copied().unwrap_or(0))
    }
}
