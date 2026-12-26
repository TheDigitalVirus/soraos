//! Sound of any rate at another: each new frame is a weighted sum of the ones around its place,
//! with a windowed sinc as the weights (what stays below the lower of the two rates' limits).

use alloc::vec::Vec;

use crate::math;

/// Frames of each side that count, at the lower of the two rates.
const REACH: usize = 24;
/// Places between two frames for which there are weights; between those they are mixed.
const PLACES: usize = 256;
/// Weights at once: a file of more than this many times the rate is made of fewer frames.
const MOST: f64 = 16.0;

pub struct Resampler {
    /// Frames of the source for one of the result, whole and as a fraction of 2 to the power
    /// of 32.
    step: u64,
    /// Weights of each place, `taps` of them.
    weights: Vec<f32>,
    taps: usize,
    /// Frames of the source that still count, and where in them the next result is.
    kept: Vec<[f32; 2]>,
    at: u64,
}

impl Resampler {
    pub fn new(from: u32, to: u32) -> Resampler {
        let (from, to) = (from.max(1) as u64, to.max(1) as u64);
        let (step, slower) = (
            (from << 32) / to,
            (from as f64 / to as f64).clamp(1.0, MOST),
        );
        let half = if from == to {
            1
        } else {
            math::ceil(REACH as f64 * slower) as usize
        };
        let taps = 2 * half;
        let mut weights = Vec::with_capacity((PLACES + 1) * taps);
        for place in 0..=PLACES {
            let start = weights.len();
            let mut sum = 0.0;
            for i in 0..taps {
                // How far frame `i` is from the place, which is after frame `half - 1`.
                let x = i as f64 - (half - 1) as f64 - place as f64 / PLACES as f64;
                let w = weight(x / slower, half as f64 / slower);
                weights.push(w as f32);
                sum += w;
            }
            weights[start..].iter_mut().for_each(|w| *w /= sum as f32);
        }
        let mut r = Resampler {
            step,
            weights,
            taps,
            kept: Vec::new(),
            at: 0,
        };
        r.clear();
        r
    }

    /// Forgets the frames before the next ones.
    pub fn clear(&mut self) {
        self.kept.clear();
        self.kept.resize(self.taps / 2 - 1, [0.0; 2]);
        self.at = 0;
    }

    /// Appends what the frames of `from`, after those before them, make.
    pub fn push(&mut self, from: &[[f32; 2]], out: &mut Vec<[f32; 2]>) {
        self.kept.extend_from_slice(from);
        loop {
            let first = (self.at >> 32) as usize;
            let Some(frames) = self.kept.get(first..first + self.taps) else {
                break;
            };
            let part = self.at as u32;
            let (place, mix) = (
                part as usize >> 24,
                (part << 8) as f32 * (1.0 / 4_294_967_296.0),
            );
            let (a, b) = self.weights[place * self.taps..][..2 * self.taps].split_at(self.taps);
            let mut sum = [0.0f32; 2];
            for (f, (a, b)) in frames.iter().zip(a.iter().zip(b)) {
                let w = a + (b - a) * mix;
                sum[0] += f[0] * w;
                sum[1] += f[1] * w;
            }
            out.push(sum);
            self.at += self.step;
        }
        let done = ((self.at >> 32) as usize).min(self.kept.len());
        self.kept.drain(..done);
        self.at -= (done as u64) << 32;
    }

    /// The end: appends what is left.
    pub fn finish(&mut self, out: &mut Vec<[f32; 2]>) {
        let silence = [[0.0; 2]; 64];
        let mut left = self.taps / 2;
        while left > 0 {
            let n = left.min(silence.len());
            self.push(&silence[..n], out);
            left -= n;
        }
        self.clear();
    }
}

/// A sinc that ends at `reach`, under the window of Kaiser and Bessel.
fn weight(x: f64, reach: f64) -> f64 {
    const SHARP: f64 = 8.0;
    /// Where it lets half of a tone pass, of the limit.
    const LIMIT: f64 = 0.94;
    let y = x / reach;
    if y.abs() >= 1.0 {
        return 0.0;
    }
    let window = math::bessel_i0(SHARP * math::sqrt(1.0 - y * y)) / math::bessel_i0(SHARP);
    let a = math::PI * LIMIT * x;
    let sinc = if a.abs() < 1e-9 {
        1.0
    } else {
        math::sin(a) / a
    };
    sinc * window
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::f64::consts::PI;

    fn tone(rate: u32, hz: f64, n: usize) -> Vec<[f32; 2]> {
        let at = |i: usize| 0.5 * (2.0 * PI * hz * i as f64 / rate as f64).sin();
        (0..n).map(|i| [at(i) as f32, -at(i) as f32]).collect()
    }

    /// In pieces of any size, the end included.
    fn resample(from: u32, to: u32, sound: &[[f32; 2]]) -> Vec<[f32; 2]> {
        let mut r = Resampler::new(from, to);
        let mut out = Vec::new();
        let mut rest = sound;
        for n in (1..).map(|k| k * 37 % 1200) {
            let (now, later) = rest.split_at(rest.len().min(n));
            r.push(now, &mut out);
            rest = later;
            if rest.is_empty() {
                break;
            }
        }
        r.finish(&mut out);
        out
    }

    /// The loudest difference, away from the ends.
    fn off(a: &[[f32; 2]], b: &[[f32; 2]]) -> f32 {
        let n = a.len().min(b.len());
        let pairs = a[..n].iter().zip(b).skip(200).take(n - 400);
        pairs
            .flat_map(|(a, b)| [a[0] - b[0], a[1] - b[1]])
            .fold(0.0, |m, d| m.max(d.abs()))
    }

    #[test]
    fn tones_stay_as_they_are() {
        for from in [
            8000, 11025, 16000, 22050, 32000, 44100, 47999, 48000, 88200, 96000, 192_000,
        ] {
            let n = from as usize / 5;
            for hz in [100.0, 997.0, 3000.0, 0.4 * from.min(48000) as f64] {
                let got = resample(from, 48000, &tone(from, hz, n));
                let want = tone(48000, hz, got.len());
                assert!((9600..=9601).contains(&got.len()), "{from}: {}", got.len());
                assert!(
                    off(&got, &want) < 2e-4,
                    "{from}, {hz} Hz: off by {}",
                    off(&got, &want)
                );
            }
        }
    }

    #[test]
    fn the_same_rate_changes_nothing() {
        let sound = tone(48000, 997.0, 3000);
        assert_eq!(resample(48000, 48000, &sound), sound);
    }

    #[test]
    fn what_cannot_be_heard_does_not_come_back_as_something_else() {
        for (from, hz) in [
            (96000, 26_000.0),
            (96000, 40_000.0),
            (192_000, 30_000.0),
            (192_000, 90_000.0),
        ] {
            let got = resample(from, 48000, &tone(from, hz, 20_000));
            let loudest = got[200..got.len() - 200]
                .iter()
                .flatten()
                .fold(0.0f32, |m, v| m.max(v.abs()));
            assert!(loudest < 1e-3, "{from}, {hz} Hz: {loudest}");
        }
    }

    #[test]
    fn odd_rates() {
        for (from, to) in [(0, 48000), (1, 48000), (u32::MAX, 48000), (48000, 0)] {
            let mut out = Vec::new();
            let mut r = Resampler::new(from, to);
            r.push(&[[0.5; 2]; 3], &mut out);
            assert!(out.iter().flatten().all(|v| v.is_finite()));
        }
    }
}
