//! H.264 in MP4: the decoder configuration (`avcC`, ISO/IEC 14496-15 §5.3.3) and the NAL units of
//! a sample, each of which has its length before it.

use alloc::vec::Vec;

use crate::Error;
use crate::boxes::Cursor;

/// An `avcC` record.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AvcConfig {
    pub profile: u8,
    pub compatibility: u8,
    pub level: u8,
    /// Bytes of the length before each NAL unit in a sample (1, 2 or 4).
    pub nal_length_size: u8,
    pub sps: Vec<Vec<u8>>,
    pub pps: Vec<Vec<u8>>,
    /// Coded size from the sample entry (pixels).
    pub width: u16,
    pub height: u16,
}

impl AvcConfig {
    pub fn parse(avcc: &[u8]) -> Result<AvcConfig, Error> {
        let mut c = Cursor::new(avcc, "avcC");
        if c.u8()? != 1 {
            return Err(Error::Malformed("avcC version"));
        }
        let profile = c.u8()?;
        let compatibility = c.u8()?;
        let level = c.u8()?;
        let nal_length_size = (c.u8()? & 3) + 1;
        if nal_length_size == 3 {
            return Err(Error::Malformed("NAL length size"));
        }
        let mut sps = Vec::new();
        for _ in 0..(c.u8()? & 0x1f) {
            let n = c.u16()? as usize;
            sps.push(c.take(n)?.to_vec());
        }
        let mut pps = Vec::new();
        for _ in 0..c.u8()? {
            let n = c.u16()? as usize;
            pps.push(c.take(n)?.to_vec());
        }
        if sps.is_empty() || pps.is_empty() {
            return Err(Error::Malformed("avcC without SPS or PPS"));
        }
        Ok(AvcConfig {
            profile,
            compatibility,
            level,
            nal_length_size,
            sps,
            pps,
            width: 0,
            height: 0,
        })
    }

    /// The NAL units of `sample`, each of which has its length before it. One that goes past the
    /// end of the sample is an error, and the last.
    pub fn units<'a>(&self, sample: &'a [u8]) -> impl Iterator<Item = Result<&'a [u8], Error>> {
        let (n, mut rest) = (self.nal_length_size as usize, sample);
        core::iter::from_fn(move || {
            if rest.is_empty() {
                return None;
            }
            let unit = rest.split_at_checked(n).and_then(|(len, after)| {
                let len = len.iter().fold(0usize, |a, &b| a << 8 | b as usize);
                after.split_at_checked(len)
            });
            let Some((unit, after)) = unit else {
                rest = &[];
                return Some(Err(Error::Malformed("NAL unit runs past the sample")));
            };
            rest = after;
            Some(Ok(unit))
        })
    }

    /// A name for logs: "High 4.1", "Main 3.0"...
    pub fn profile_name(&self) -> &'static str {
        match self.profile {
            66 => "Baseline",
            77 => "Main",
            88 => "Extended",
            100 => "High",
            110 => "High 10",
            122 => "High 4:2:2",
            244 => "High 4:4:4",
            _ => "unknown profile",
        }
    }
}
