//! Parameter sets: what a whole video (SPS) and some of its pictures (PPS) have in common.

use alloc::vec::Vec;

use crate::bits::Bits;
use crate::{Error, Result};

/// Largest picture, in macroblocks (4096 × 2304, the most of level 5.2).
const MAX_MBS: u32 = 36_864;

/// The order of the coefficients of a block of 4 × 4, and of 8 × 8, as positions in rows.
pub const ZIGZAG4: [u8; 16] = [0, 1, 4, 8, 5, 2, 3, 6, 9, 12, 13, 10, 7, 11, 14, 15];
pub const ZIGZAG8: [u8; 64] = [
    0, 1, 8, 16, 9, 2, 3, 10, 17, 24, 32, 25, 18, 11, 4, 5, 12, 19, 26, 33, 40, 48, 41, 34, 27, 20,
    13, 6, 7, 14, 21, 28, 35, 42, 49, 56, 57, 50, 43, 36, 29, 22, 15, 23, 30, 37, 44, 51, 58, 59,
    52, 45, 38, 31, 39, 46, 53, 60, 61, 54, 47, 55, 62, 63,
];

/// How much each coefficient of a transform counts: 16 for all, unless a video says otherwise.
/// In rows; for blocks of 4 × 4 (intra Y, Cb, Cr, inter Y, Cb, Cr) and of 8 × 8 (intra, inter).
#[derive(Clone, PartialEq, Eq)]
pub struct Weights {
    pub four: [[u8; 16]; 6],
    pub eight: [[u8; 64]; 2],
}

const FLAT: Weights = Weights {
    four: [[16; 16]; 6],
    eight: [[16; 64]; 2],
};

/// The standard's own lists (tables 7-3 and 7-4), in zigzag order: intra, inter.
const DEFAULT4: [[u8; 16]; 2] = [
    [
        6, 13, 13, 20, 20, 20, 28, 28, 28, 28, 32, 32, 32, 37, 37, 42,
    ],
    [
        10, 14, 14, 20, 20, 20, 24, 24, 24, 24, 27, 27, 27, 30, 30, 34,
    ],
];
const DEFAULT8: [[u8; 64]; 2] = [
    [
        6, 10, 10, 13, 11, 13, 16, 16, 16, 16, 18, 18, 18, 18, 18, 23, 23, 23, 23, 23, 23, 25, 25,
        25, 25, 25, 25, 25, 27, 27, 27, 27, 27, 27, 27, 27, 29, 29, 29, 29, 29, 29, 29, 31, 31, 31,
        31, 31, 31, 33, 33, 33, 33, 33, 36, 36, 36, 36, 38, 38, 38, 40, 40, 42,
    ],
    [
        9, 13, 13, 15, 13, 15, 17, 17, 17, 17, 19, 19, 19, 19, 19, 21, 21, 21, 21, 21, 21, 22, 22,
        22, 22, 22, 22, 22, 24, 24, 24, 24, 24, 24, 24, 24, 25, 25, 25, 25, 25, 25, 25, 27, 27, 27,
        27, 27, 27, 28, 28, 28, 28, 28, 30, 30, 30, 30, 32, 32, 32, 33, 33, 35,
    ],
];

/// One list as a parameter set has it, in zigzag order.
#[derive(Clone, Copy)]
enum List {
    /// That of the kind before, or of the other parameter set.
    Absent,
    Default,
    Own([u8; 64]),
}

type Lists = [List; 8];

fn list(b: &mut Bits, n: usize) -> List {
    let mut out = [0u8; 64];
    let (mut last, mut next) = (8i32, 8i32);
    for (j, v) in out[..n].iter_mut().enumerate() {
        if next != 0 {
            next = (last.wrapping_add(b.se())).rem_euclid(256);
            if j == 0 && next == 0 {
                return List::Default;
            }
        }
        if next != 0 {
            last = next;
        }
        *v = last as u8;
    }
    List::Own(out)
}

fn lists(b: &mut Bits, count: usize) -> Lists {
    let mut out = [List::Absent; 8];
    for (i, l) in out[..count].iter_mut().enumerate() {
        if b.flag() {
            *l = list(b, if i < 6 { 16 } else { 64 });
        }
    }
    out
}

/// The weights of `lists`; the first of a kind that is absent is that of `before`, if there is
/// one, or the standard's.
fn weights(lists: &Lists, before: Option<&Weights>) -> Weights {
    let mut w = FLAT;
    for i in 0..6 {
        let first = i % 3 == 0;
        w.four[i] = match (&lists[i], before) {
            (List::Own(l), _) => {
                let mut rows = [0; 16];
                ZIGZAG4
                    .iter()
                    .zip(l)
                    .for_each(|(&at, &v)| rows[at as usize] = v);
                rows
            }
            (List::Absent, Some(b)) if first => b.four[i],
            (List::Absent, _) if !first => w.four[i - 1],
            _ => {
                let mut rows = [0; 16];
                let l = &DEFAULT4[i / 3];
                ZIGZAG4
                    .iter()
                    .zip(l)
                    .for_each(|(&at, &v)| rows[at as usize] = v);
                rows
            }
        };
    }
    for i in 0..2 {
        w.eight[i] = match (&lists[6 + i], before) {
            (List::Absent, Some(b)) => b.eight[i],
            (own, _) => {
                let l = match own {
                    List::Own(l) => l,
                    _ => &DEFAULT8[i],
                };
                let mut rows = [0; 64];
                ZIGZAG8
                    .iter()
                    .zip(l)
                    .for_each(|(&at, &v)| rows[at as usize] = v);
                rows
            }
        };
    }
    w
}

/// How the order in which the pictures are shown is told.
#[derive(Clone, PartialEq, Eq)]
pub enum Order {
    /// By the lowest bits of a counter, so many.
    Low(u32),
    /// By a cycle: `(always zero, for others, top to bottom, offsets)`.
    Cycle(bool, i32, i32, Vec<i32>),
    /// The same as they are in.
    Same,
}

/// How the colours are to be read.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Colours {
    /// Of BT.601 (as most small videos) or BT.709.
    pub bt709: bool,
    /// From 0 to 255, not from 16 to 235.
    pub full: bool,
}

#[derive(Clone)]
pub struct Sps {
    pub id: u32,
    /// In macroblocks.
    pub width: u32,
    pub height: u32,
    /// What is not to be shown: columns at the left and right, rows at the top and bottom.
    pub crop: [u32; 4],
    pub frame_num_bits: u32,
    pub order: Order,
    /// Pictures that others may refer to, at once.
    pub refs: usize,
    /// Every picture is one in time; if not, only those that are can be read.
    pub frames_only: bool,
    pub mixed: bool,
    pub direct_8x8: bool,
    weights: Option<Weights>,
    pub colours: Colours,
    /// How many pictures may come before one that is shown before them, if it says.
    pub reorder: Option<u32>,
}

impl Sps {
    pub fn read(data: &[u8]) -> Result<Sps> {
        const ODD: Error = Error::Damaged("the size or the kind of a video");
        let mut b = Bits::new(data);
        let profile = b.u(8);
        b.u(16); // what it keeps to, and its level
        let id = b.ue();
        let mut weights_ = None;
        if matches!(
            profile,
            100 | 110 | 122 | 244 | 44 | 83 | 86 | 118 | 128 | 138 | 139 | 134 | 135
        ) {
            if b.ue() != 1 {
                return Err(Error::Unsupported("colours that are not 4:2:0"));
            }
            if b.ue() != 0 || b.ue() != 0 {
                return Err(Error::Unsupported("more than 8 bits per sample"));
            }
            if b.flag() {
                return Err(Error::Unsupported("a video without loss"));
            }
            if b.flag() {
                weights_ = Some(weights(&lists(&mut b, 8), None));
            }
        }
        let frame_num_bits = b.ue().saturating_add(4);
        let order = match b.ue() {
            0 => Order::Low(b.ue().saturating_add(4)),
            1 => {
                let (zero, other, bottom) = (b.flag(), b.se(), b.se());
                let n = b.ue();
                if n > 255 {
                    return Err(ODD);
                }
                Order::Cycle(zero, other, bottom, (0..n).map(|_| b.se()).collect())
            }
            2 => Order::Same,
            _ => return Err(ODD),
        };
        let refs = b.ue();
        b.flag(); // numbers may be left out: that is looked for anyway
        let width = b.ue().saturating_add(1);
        let mut height = b.ue().saturating_add(1);
        let frames_only = b.flag();
        if !frames_only {
            height = height.saturating_mul(2);
        }
        let mixed = !frames_only && b.flag();
        let direct_8x8 = b.flag();
        let mut crop = [0; 4];
        if b.flag() {
            // Counted in two samples, or in four rows where there are fields.
            let rows = if frames_only { 2 } else { 4 };
            crop = [2, 2, rows, rows].map(|unit| b.ue().saturating_mul(unit));
        }
        let ok = frame_num_bits <= 16
            && !matches!(order, Order::Low(n) if n > 16)
            && refs <= 16
            && id < 32
            && width.checked_mul(height).is_some_and(|n| n <= MAX_MBS)
            && width <= 1024
            && height <= 1024
            && crop[0].saturating_add(crop[1]) < 16 * width
            && crop[2].saturating_add(crop[3]) < 16 * height;
        if !ok {
            return Err(ODD);
        }
        let small = width * 16 < 1280 && height * 16 <= 576;
        let mut sps = Sps {
            id,
            width,
            height,
            crop,
            frame_num_bits,
            order,
            refs: refs as usize,
            frames_only,
            mixed,
            direct_8x8,
            weights: weights_,
            colours: Colours {
                bt709: !small,
                full: false,
            },
            reorder: None,
        };
        b.check()?;
        if b.flag() {
            sps.read_more(&mut b);
        }
        Ok(sps)
    }

    /// What is only of use to show it (VUI): if it is cut short, it says less.
    fn read_more(&mut self, b: &mut Bits) {
        if b.flag() && b.u(8) == 255 {
            b.u(32); // the shape of a sample
        }
        if b.flag() {
            b.flag(); // overscan
        }
        if b.flag() {
            b.u(3);
            let full = b.flag();
            let mut matrix = 2;
            if b.flag() {
                b.u(16);
                matrix = b.u(8);
            }
            if b.check().is_ok() {
                self.colours.full = full;
                match matrix {
                    1 => self.colours.bt709 = true,
                    4..=7 => self.colours.bt709 = false,
                    _ => {}
                }
            }
        }
        if b.flag() {
            b.ue();
            b.ue();
        }
        if b.flag() {
            b.u(32);
            b.u(32);
            b.flag();
        }
        let mut delays = false;
        for _ in 0..2 {
            if b.flag() {
                delays = true;
                let n = b.ue().min(31);
                b.u(8);
                for _ in 0..=n {
                    b.ue();
                    b.ue();
                    b.flag();
                }
                b.u(20);
            }
        }
        if delays {
            b.flag();
        }
        b.flag();
        if b.flag() {
            b.flag();
            for _ in 0..4 {
                b.ue();
            }
            let reorder = b.ue();
            b.ue();
            if b.check().is_ok() && reorder <= 16 {
                self.reorder = Some(reorder);
            }
        }
    }
}

#[derive(Clone)]
pub struct Pps {
    pub id: u32,
    pub sps: u32,
    pub cabac: bool,
    /// There is a number for the second field of a picture too.
    pub bottom_order: bool,
    /// Entries of each list of references, unless a slice says otherwise.
    pub refs: [u32; 2],
    pub weighted: bool,
    /// 0: no; 1: as the slices say; 2: by how far the pictures are.
    pub weighted_two: u32,
    pub qp: i32,
    pub chroma_qp: [i32; 2],
    pub deblocking: bool,
    /// Intra prediction does not use what came from other pictures.
    pub constrained: bool,
    pub redundant: bool,
    pub transform_8x8: bool,
    lists: Option<Lists>,
}

impl Pps {
    pub fn read(data: &[u8]) -> Result<Pps> {
        const ODD: Error = Error::Damaged("the parameters of a picture");
        let mut b = Bits::new(data);
        let (id, sps) = (b.ue(), b.ue());
        let (cabac, bottom_order) = (b.flag(), b.flag());
        if b.ue() != 0 {
            return Err(Error::Unsupported("macroblocks in groups"));
        }
        let refs = [b.ue().saturating_add(1), b.ue().saturating_add(1)];
        let (weighted, weighted_two) = (b.flag(), b.u(2));
        let qp = b.se().saturating_add(26);
        b.se();
        let first = b.se();
        let (deblocking, constrained, redundant) = (b.flag(), b.flag(), b.flag());
        b.check()?;
        let mut pps = Pps {
            id,
            sps,
            cabac,
            bottom_order,
            refs,
            weighted,
            weighted_two,
            qp,
            chroma_qp: [first; 2],
            deblocking,
            constrained,
            redundant,
            transform_8x8: false,
            lists: None,
        };
        if b.more() {
            pps.transform_8x8 = b.flag();
            if b.flag() {
                pps.lists = Some(lists(&mut b, if pps.transform_8x8 { 8 } else { 6 }));
            }
            pps.chroma_qp[1] = b.se();
        }
        let ok = id < 256
            && sps < 32
            && refs.iter().all(|r| *r <= 32)
            && weighted_two < 3
            && (0..=51).contains(&qp)
            && pps.chroma_qp.iter().all(|q| (-12..=12).contains(q));
        b.check()?;
        if ok { Ok(pps) } else { Err(ODD) }
    }

    pub fn weights(&self, sps: &Sps) -> Weights {
        match &self.lists {
            Some(l) => weights(l, sps.weights.as_ref()),
            None => sps.weights.clone().unwrap_or(FLAT),
        }
    }
}

/// What a coefficient is multiplied by, for each remainder of a quantizer by 6: the weight times
/// a number that depends on where it is.
#[derive(Clone)]
pub struct Scales {
    pub four: [[[i32; 16]; 6]; 6],
    pub eight: [[[i32; 64]; 6]; 2],
}

impl Scales {
    pub fn new(w: &Weights) -> Scales {
        const FOUR: [[i32; 3]; 6] = [
            [10, 16, 13],
            [11, 18, 14],
            [13, 20, 16],
            [14, 23, 18],
            [16, 25, 20],
            [18, 29, 23],
        ];
        const EIGHT: [[i32; 6]; 6] = [
            [20, 18, 32, 19, 25, 24],
            [22, 19, 35, 21, 28, 26],
            [26, 23, 42, 24, 33, 31],
            [28, 25, 45, 26, 35, 33],
            [32, 28, 51, 30, 40, 38],
            [36, 32, 58, 34, 46, 43],
        ];
        let mut s = Scales {
            four: [[[0; 16]; 6]; 6],
            eight: [[[0; 64]; 6]; 2],
        };
        for m in 0..6 {
            for at in 0..16 {
                let (x, y) = (at % 4, at / 4);
                let norm = FOUR[m][match (x % 2, y % 2) {
                    (0, 0) => 0,
                    (1, 1) => 1,
                    _ => 2,
                }];
                for l in 0..6 {
                    s.four[l][m][at] = norm * i32::from(w.four[l][at]);
                }
            }
            for at in 0..64 {
                let (x, y) = (at % 8, at / 8);
                let norm = EIGHT[m][match (x % 4, y % 4) {
                    (0, 0) => 0,
                    (1 | 3, 1 | 3) => 1,
                    (2, 2) => 2,
                    (0, 1 | 3) | (1 | 3, 0) => 3,
                    (0, 2) | (2, 0) => 4,
                    _ => 5,
                }];
                for l in 0..2 {
                    s.eight[l][m][at] = norm * i32::from(w.eight[l][at]);
                }
            }
        }
        s
    }
}
