//! The four bytes at the start of a frame, and the table that the first one may have.

/// Kilobits per second, halved: MPEG 2 and 1, layers III, II and I.
const RATES: [[[u8; 15]; 3]; 2] = [
    [
        [0, 4, 8, 12, 16, 20, 24, 28, 32, 40, 48, 56, 64, 72, 80],
        [0, 4, 8, 12, 16, 20, 24, 28, 32, 40, 48, 56, 64, 72, 80],
        [0, 16, 24, 28, 32, 40, 48, 56, 64, 72, 80, 88, 96, 112, 128],
    ],
    [
        [0, 16, 20, 24, 28, 32, 40, 48, 56, 64, 80, 96, 112, 128, 160],
        [
            0, 16, 24, 28, 32, 40, 48, 56, 64, 80, 96, 112, 128, 160, 192,
        ],
        [
            0, 16, 32, 48, 64, 80, 96, 112, 128, 144, 160, 176, 192, 208, 224,
        ],
    ],
];

#[derive(Clone, Copy, Debug)]
pub struct Header {
    /// MPEG 1, not 2 or 2.5.
    pub one: bool,
    pub layer: u8,
    /// Whether a checksum comes next.
    pub checked: bool,
    /// Kilobits per second.
    pub kbps: u32,
    /// Hertz, and which of the three rates of its version it is.
    pub rate: u32,
    pub rate_index: usize,
    /// Which of the tables of bands is for it.
    pub bands: usize,
    pub channels: usize,
    /// 0 to 3, and in the second of these ("joint") how the channels are joined: in layer III,
    /// whether they are the middle and the side, and whether some bands have only a direction.
    pub mode: u8,
    pub middle_side: bool,
    pub direction: bool,
    /// In layers I and II from which band on: 4, 8, 12 or 16.
    pub joint_from: usize,
    /// Bytes, the header included, and frames of sound.
    pub len: usize,
    pub samples: usize,
}

impl Header {
    /// The header at the start of `b`, if there is one. Frames of a length that only the next one
    /// tells ("free format") are not known.
    pub fn read(b: &[u8]) -> Option<Header> {
        let &[a, b, c, d, ..] = b else { return None };
        if a != 0xff || b & 0xf0 != 0xf0 && b & 0xfe != 0xe2 {
            return None;
        }
        let (layer, rate_index, kbps) =
            (4 - (b >> 1 & 3), (c >> 2 & 3) as usize, (c >> 4) as usize);
        if layer == 4 || rate_index == 3 || kbps == 15 || kbps == 0 {
            return None;
        }
        let (one, newer) = (b & 8 != 0, b & 16 != 0);
        let kbps = 2 * RATES[one as usize][3 - layer as usize][kbps] as u32;
        let rate = [44100, 48000, 32000][rate_index] >> (!one as u32 + !newer as u32);
        let samples = match layer {
            1 => 384,
            3 if !one => 576,
            _ => 1152,
        };
        let (padding, unit) = ((c >> 1 & 1) as usize, if layer == 1 { 4 } else { 1 });
        let len = samples * kbps as usize * 125 / rate as usize;
        let index = rate_index + 3 * (one as usize + newer as usize);
        let joint = d >> 6 == 1;
        Some(Header {
            one,
            layer,
            checked: b & 1 == 0,
            kbps,
            rate,
            rate_index,
            bands: index.saturating_sub(1),
            channels: if d >> 6 == 3 { 1 } else { 2 },
            mode: d >> 6,
            middle_side: joint && d & 0x20 != 0,
            direction: joint && d & 0x10 != 0,
            joint_from: 4 * (d >> 4 & 3) as usize + 4,
            len: len / unit * unit + padding * unit,
            samples,
        })
    }

    /// Whether they may be of one file.
    pub fn is_like(&self, other: &Header) -> bool {
        (self.one, self.layer, self.rate, self.channels)
            == (other.one, other.layer, other.rate, other.channels)
    }

    /// Bytes of the side information of layer III.
    pub fn side(&self) -> usize {
        match (self.one, self.channels) {
            (true, 2) => 32,
            (true, _) | (_, 2) => 17,
            _ => 9,
        }
    }
}

/// What an encoder says of the whole file, in a frame without sound at its start.
pub struct Table {
    /// Frames after this one.
    pub frames: Option<u32>,
    /// Frames of silence that it added at the start and at the end.
    pub padding: Option<(u32, u32)>,
}

impl Table {
    pub fn read(b: &[u8], h: &Header) -> Option<Table> {
        if h.layer != 3 {
            return None;
        }
        let four = |at: usize| {
            b.get(at..at + 4)
                .map(|b| u32::from_be_bytes([b[0], b[1], b[2], b[3]]))
        };
        // Fraunhofer's is always in the same place.
        if b.get(36..40) == Some(b"VBRI") {
            return Some(Table {
                frames: four(36 + 14),
                padding: None,
            });
        }
        let at = 4 + h.side() + if h.checked { 2 } else { 0 };
        if !matches!(b.get(at..at + 4)?, b"Xing" | b"Info") {
            return None;
        }
        // Which of these there are: frames, bytes, a table, a quality; then what LAME adds.
        let flags = four(at + 4)?;
        let has = |bit: u32| flags >> bit & 1 == 1;
        let more = at
            + 8
            + [(0, 4), (1, 4), (2, 100), (3, 4)]
                .iter()
                .filter(|f| has(f.0))
                .map(|f| f.1)
                .sum::<usize>();
        let padding = b
            .get(more..more + 24)
            .filter(|b| b[0].is_ascii_alphabetic())
            .map(|b| {
                let n = (b[21] as u32) << 16 | (b[22] as u32) << 8 | b[23] as u32;
                (n >> 12, n & 0xfff)
            });
        Some(Table {
            frames: has(0).then(|| four(at + 8)).flatten(),
            padding,
        })
    }
}
