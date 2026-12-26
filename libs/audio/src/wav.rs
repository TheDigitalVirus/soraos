//! WAV: samples as they are, of 8 to 32 bits, floating point, or 8 bits on a logarithmic scale.

use alloc::vec::Vec;

use crate::place::Cut;
use crate::{Error, Reader, Result, Sound};

#[derive(Clone, Copy)]
enum Kind {
    /// 8 bits without a sign; more, with one.
    Whole,
    Float,
    ALaw,
    MuLaw,
}

pub(crate) struct Wav {
    kind: Kind,
    rate: u32,
    channels: usize,
    /// Bytes per sample.
    width: usize,
    frames: Option<u64>,
    /// Where the samples start.
    start: u64,
    cut: Cut,
}

/// Reads the chunks up to the samples; the reader is left there.
pub(crate) fn open(r: &mut Reader) -> Result<Wav> {
    let mut at = 12;
    let mut format = None;
    loop {
        let mut head = [0u8; 8];
        r.read_exact(at, &mut head)?;
        at += 8;
        let len = u32::from_le_bytes([head[4], head[5], head[6], head[7]]) as u64;
        match &head[..4] {
            b"fmt " => {
                let mut b = [0u8; 40];
                let n = (len as usize).min(40);
                r.read_exact(at, &mut b[..n])?;
                format = Some(self::format(&b)?);
            }
            b"data" => {
                let Some((kind, rate, channels, width)) = format else {
                    return Err(Error::Damaged("a WAV file that does not say what it has"));
                };
                r.go_to(at);
                let frames = len / (channels * width) as u64;
                // Written by something that did not know how much there would be.
                let known = !matches!(len, 0 | 0xffff_f000..);
                let frames = known.then_some(frames);
                return Ok(Wav {
                    kind,
                    rate,
                    channels,
                    width,
                    frames,
                    start: at,
                    cut: Cut::new(0, frames),
                });
            }
            _ => {}
        }
        // They start at even places.
        at += len.next_multiple_of(2);
    }
}

fn format(b: &[u8; 40]) -> Result<(Kind, u32, usize, usize)> {
    let two = |at: usize| u16::from_le_bytes([b[at], b[at + 1]]);
    // The long form has the kind at the start of a GUID.
    let kind = if two(0) == 0xfffe { two(24) } else { two(0) };
    let (channels, rate) = (
        two(2) as usize,
        u32::from_le_bytes([b[4], b[5], b[6], b[7]]),
    );
    let width = (two(14) as usize).div_ceil(8);
    let kind = match (kind, width) {
        (1, 1..=4) => Kind::Whole,
        (3, 4 | 8) => Kind::Float,
        (6, 1) => Kind::ALaw,
        (7, 1) => Kind::MuLaw,
        _ => return Err(Error::Unsupported("this kind of WAV file")),
    };
    if !(1..=8).contains(&channels) || rate == 0 {
        return Err(Error::Damaged("the description of a WAV file"));
    }
    Ok((kind, rate, channels, width))
}

impl Wav {
    pub(crate) fn sound(&self) -> Sound {
        Sound {
            format: "WAV",
            rate: self.rate,
            channels: self.channels as u8,
            frames: self.frames,
        }
    }

    pub(crate) fn seek(&mut self, r: &mut Reader, frame: u64) -> Result<()> {
        self.cut.at = self.cut.go(frame);
        let each = (self.channels * self.width) as u64;
        r.go_to(self.start.saturating_add(self.cut.at.saturating_mul(each)));
        Ok(())
    }

    pub(crate) fn next(&mut self, r: &mut Reader, out: &mut Vec<[f32; 2]>) -> Result<bool> {
        let each = self.channels * self.width;
        let frames = self.cut.left().min(4096) as usize;
        let b = r.peek(frames * each)?;
        let n = b.len() / each;
        for f in b.chunks_exact(each) {
            out.push(crate::two(self.channels, |c| {
                self.sample(&f[c * self.width..])
            }));
        }
        r.skip(n * each);
        self.cut.at += n as u64;
        Ok(n > 0)
    }

    fn sample(&self, b: &[u8]) -> f32 {
        /// Eight steps, each twice as long as the one before, of 16 values.
        fn law(v: u8, bias: i32) -> i32 {
            let (step, value) = (v >> 4 & 7, (v & 15) as i32);
            let v16 = value << 4 | 8;
            match (step, bias) {
                (0, 0) => v16,
                (_, 0) => (v16 | 0x100) << (step - 1),
                _ => ((value << 3 | 0x84) << step) - bias,
            }
        }
        match (self.kind, self.width) {
            (Kind::Whole, 1) => (b[0] as f32 - 128.0) / 128.0,
            (Kind::Whole, 2) => i16::from_le_bytes([b[0], b[1]]) as f32 / 32768.0,
            (Kind::Whole, 3) => {
                (i32::from_le_bytes([0, b[0], b[1], b[2]]) >> 8) as f32 / 8_388_608.0
            }
            (Kind::Whole, _) => {
                i32::from_le_bytes([b[0], b[1], b[2], b[3]]) as f32 / 2_147_483_648.0
            }
            (Kind::Float, 4) => f32::from_le_bytes([b[0], b[1], b[2], b[3]]),
            (Kind::Float, _) => {
                f64::from_le_bytes([b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7]]) as f32
            }
            (Kind::ALaw, _) => {
                let v = law((b[0] ^ 0x55) & 0x7f, 0);
                (if b[0] & 0x80 != 0 { v } else { -v }) as f32 / 32768.0
            }
            (Kind::MuLaw, _) => {
                let v = law(!b[0] & 0x7f, 0x84);
                (if b[0] & 0x80 != 0 { v } else { -v }) as f32 / 32768.0
            }
        }
    }
}
