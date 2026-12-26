//! Layers I and II: 12 or 36 samples of each of 32 bands, each band with as many bits as it needs.

use super::Bits;
use super::header::Header;
use super::synth::Synth;
use super::tables::BIT_CODES;

/// Neighbouring bands that say in the same way how their samples are stored: where in
/// [`BIT_CODES`] the codes are, the bits of a code, and how many bands.
type Group = (u8, usize, usize);

/// The groups, and how many of the 32 bands there are.
fn groups(h: &Header) -> (&'static [Group], usize) {
    if h.layer == 1 {
        return (&[(76, 4, 32)], 32);
    }
    if !h.one {
        return (&[(60, 4, 4), (44, 3, 7), (44, 2, 19)], 30);
    }
    match (h.kbps / h.channels as u32, h.rate_index) {
        (..56, 2) => (&[(44, 4, 2), (44, 3, 10)], 12),
        (..56, _) => (&[(44, 4, 2), (44, 3, 10)], 8),
        (96.., 0 | 2) => (&[(0, 4, 3), (16, 4, 8), (32, 3, 12), (40, 2, 7)], 30),
        _ => (&[(0, 4, 3), (16, 4, 8), (32, 3, 12), (40, 2, 7)], 27),
    }
}

/// A scale factor: what a step is worth, by how many steps there are.
fn scale(code: u8, factor: u32) -> f32 {
    /// Of 2 to the power of -20, less a third of a power each.
    const THIRDS: [f32; 3] = [9.536_743e-7, 7.569_318e-7, 6.007_772e-7];
    let steps = match code {
        17 => 3,
        18 => 5,
        19 => 9,
        n => (1u32 << n) - 1,
    };
    THIRDS[factor as usize % 3] / steps as f32 * (1u32 << 21 >> (factor / 3)) as f32
}

/// Bits of three samples.
fn three(code: u8) -> usize {
    match code {
        17 => 5,
        18 => 7,
        19 => 10,
        n => 3 * n as usize,
    }
}

/// Decodes a frame; it stays silent if it has less than it says.
pub fn frame(r: &mut Bits, h: &Header, synth: &mut Synth, out: &mut [[f32; 2]]) {
    let (groups, count) = groups(h);
    // From this band on the channels have the same samples, each with its own scale.
    let joint = match h.mode {
        0 | 2 => count,
        1 => h.joint_from.min(count),
        _ => 0,
    };
    // By band and channel: how the samples are stored (0: not at all; from 17 on three in one
    // code), and the scales of the three parts of a frame.
    let mut codes = [[0u8; 2]; 32];
    let mut scales = [[[0.0f32; 3]; 2]; 32];
    let kinds = groups.iter().flat_map(|g| core::iter::repeat_n(g, g.2));
    for (band, (&(at, bits, _), codes)) in kinds.zip(&mut codes[..count]).enumerate() {
        let mut code = || BIT_CODES[at as usize + r.get(bits) as usize];
        codes[0] = code();
        codes[1] = match (h.channels, band < joint) {
            (1, _) => 0,
            (_, true) => code(),
            _ => codes[0],
        };
    }
    // Which of the scales are there; the others are those before them.
    let mut shared = [[0u32; 2]; 32];
    for (shared, codes) in shared.iter_mut().zip(&codes) {
        for (s, code) in shared.iter_mut().zip(codes) {
            *s = match (code, h.layer) {
                (0, _) => 0,
                (_, 1) => 2,
                _ => r.get(2),
            };
        }
    }
    for ((scales, codes), shared) in scales.iter_mut().zip(&codes).zip(&shared) {
        for ((scales, &code), &shared) in scales.iter_mut().zip(codes).zip(shared) {
            if code == 0 {
                continue;
            }
            let there = [true, matches!(shared, 0 | 3), matches!(shared, 0 | 1)];
            let mut last = 0.0;
            for (scale, there) in scales.iter_mut().zip(there) {
                if there {
                    last = self::scale(code, r.get(6));
                }
                *scale = last;
            }
        }
    }
    // Layer I has its samples one by one, layer II in threes.
    let each = if h.layer == 1 { 1 } else { 3 };
    let parts = h.samples / 384;
    // The right channel has none of its own where they are joined.
    codes[joint..].iter_mut().for_each(|codes| codes[1] = 0);
    let bits: usize = codes.iter().flatten().map(|c| three(*c)).sum();
    if r.at + bits * parts * 4 > r.end {
        return;
    }
    for (part, out) in (0..parts).zip(out.chunks_exact_mut(384)) {
        let mut lines = [[0.0f32; 576]; 2];
        for at in (0..12).step_by(each) {
            for (band, codes) in codes[..count].iter().enumerate() {
                for c in 0..h.channels {
                    let code = codes[c];
                    if code == 0 {
                        continue;
                    }
                    let to = &mut lines[c][18 * band + at..][..each];
                    if code < 17 {
                        let half = (1 << (code - 1)) - 1;
                        to.iter_mut()
                            .for_each(|v| *v = (r.get(code as usize) as i32 - half) as f32);
                    } else {
                        let steps = (2 << (code - 17)) + 1;
                        let mut all = r.get(three(code)) as i32;
                        for v in to {
                            *v = (all % steps - steps / 2) as f32;
                            all /= steps;
                        }
                    }
                }
            }
        }
        if h.channels == 2 {
            let [left, right] = &mut lines;
            right[18 * joint..].copy_from_slice(&left[18 * joint..]);
        }
        for (band, scales) in scales.iter().enumerate() {
            for (lines, scales) in lines.iter_mut().zip(scales) {
                lines[18 * band..][..12]
                    .iter_mut()
                    .for_each(|v| *v *= scales[part]);
            }
        }
        synth.granule(&mut lines, 12, h.channels, out);
    }
}
