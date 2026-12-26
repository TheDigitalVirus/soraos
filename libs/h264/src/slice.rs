//! The header of a slice: a run of macroblocks of one picture, all predicted the same way.

use alloc::vec::Vec;

use crate::bits::Bits;
use crate::params::{Order, Pps, Sps};
use crate::{Error, Result};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// Each block from one other picture, or from its own.
    P,
    /// Or from two.
    B,
    /// From its own only.
    I,
}

/// A change of a list of references: `(what it is, number)`.
pub type Move = (u32, u32);

/// What to do with the pictures kept to refer to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Keep {
    /// Forgets the one so many pictures before.
    Forget(u32),
    /// And of those kept for long.
    ForgetLong(u32),
    /// Keeps one for long: how many pictures before, and its number there.
    Long(u32, u32),
    /// Keeps so many for long at most.
    Most(u32),
    /// Forgets all.
    ForgetAll,
    /// Keeps this one for long.
    ThisLong(u32),
}

/// How a predicted block counts: `(weight, offset)` of Y, Cb and Cr.
pub type Weight = [(i32, i32); 3];

#[derive(Clone)]
pub struct Header {
    pub first: u32,
    pub kind: Kind,
    pub pps: u32,
    pub frame_num: u32,
    /// The picture is the first that does not need any before it.
    pub idr: bool,
    pub idr_id: u32,
    /// Others refer to it.
    pub kept: bool,
    pub order_low: u32,
    pub order_delta: [i32; 2],
    pub redundant: bool,
    pub spatial: bool,
    pub refs: [usize; 2],
    pub moves: [Vec<Move>; 2],
    /// Explicit weights: powers of two of Y and of the colours, and those of each list.
    pub weights: Option<([u32; 2], [Vec<Weight>; 2])>,
    /// Of a picture that starts anew: whether it is kept for long.
    pub idr_long: bool,
    /// None: as many as there may be are kept, the oldest goes.
    pub keep: Option<Vec<Keep>>,
    pub cabac_init: usize,
    pub qp: i32,
    /// 0: every edge; 1: none; 2: not those between slices.
    pub deblock: u32,
    pub offsets: [i32; 2],
}

/// The parameter sets a header needs: found by the number it has.
pub trait Sets {
    fn sets(&self, pps: u32) -> Result<(&Sps, &Pps)>;
}

impl Header {
    /// Reads the header of a slice of a NAL unit of this kind, and how important it is.
    pub fn read(b: &mut Bits, unit: u8, importance: u8, sets: &dyn Sets) -> Result<Header> {
        const ODD: Error = Error::Damaged("the header of a slice");
        let idr = unit == 5;
        let first = b.ue();
        let kind = match b.ue() % 5 {
            0 => Kind::P,
            1 => Kind::B,
            2 => Kind::I,
            _ => return Err(Error::Unsupported("slices that switch streams")),
        };
        let pps_id = b.ue();
        let (sps, pps) = sets.sets(pps_id)?;
        let frame_num = b.u(sps.frame_num_bits);
        if !sps.frames_only && b.flag() {
            return Err(Error::Unsupported("pictures in two fields"));
        }
        if sps.mixed {
            return Err(Error::Unsupported("macroblocks in two fields"));
        }
        let idr_id = if idr { b.ue() } else { 0 };
        let (mut order_low, mut order_delta) = (0, [0; 2]);
        match &sps.order {
            Order::Low(bits) => {
                order_low = b.u(*bits);
                if pps.bottom_order {
                    order_delta[1] = b.se();
                }
            }
            Order::Cycle(false, ..) => {
                order_delta[0] = b.se();
                if pps.bottom_order {
                    order_delta[1] = b.se();
                }
            }
            _ => {}
        }
        let redundant = pps.redundant && b.ue() > 0;
        let spatial = kind == Kind::B && b.flag();
        let mut refs = match kind {
            Kind::I => [0, 0],
            Kind::P => [pps.refs[0], 0],
            Kind::B => pps.refs,
        };
        if kind != Kind::I && b.flag() {
            refs[0] = b.ue().saturating_add(1);
            if kind == Kind::B {
                refs[1] = b.ue().saturating_add(1);
            }
        }
        if refs.iter().any(|r| *r > 32) {
            return Err(ODD);
        }
        let refs = refs.map(|r| r as usize);
        let mut moves = [Vec::new(), Vec::new()];
        for (m, _) in moves.iter_mut().zip(refs).filter(|(_, n)| *n > 0) {
            if !b.flag() {
                continue;
            }
            loop {
                let what = b.ue();
                match what {
                    0..=2 if m.len() < 66 => m.push((what, b.ue())),
                    3 => break,
                    _ => return Err(ODD),
                }
            }
        }
        let weights = match kind {
            Kind::P if pps.weighted => Some(weights(b, &refs)?),
            Kind::B if pps.weighted_two == 1 => Some(weights(b, &refs)?),
            _ => None,
        };
        let (mut idr_long, mut keep) = (false, None);
        if importance != 0 {
            if idr {
                b.flag();
                idr_long = b.flag();
            } else if b.flag() {
                keep = Some(kept(b)?);
            }
        }
        let cabac_init = if pps.cabac && kind != Kind::I {
            b.ue().saturating_add(1)
        } else {
            0
        };
        let qp = pps.qp.saturating_add(b.se());
        let (mut deblock, mut offsets) = (0, [0; 2]);
        if pps.deblocking {
            deblock = b.ue();
            if deblock != 1 {
                offsets = [b.se(), b.se()];
            }
        }
        b.check()?;
        let ok = cabac_init <= 3
            && (0..=51).contains(&qp)
            && deblock <= 2
            && offsets.iter().all(|o| (-6..=6).contains(o));
        if !ok {
            return Err(ODD);
        }
        Ok(Header {
            first,
            kind,
            pps: pps_id,
            frame_num,
            idr,
            idr_id,
            kept: importance != 0,
            order_low,
            order_delta,
            redundant,
            spatial,
            refs,
            moves,
            weights,
            idr_long,
            keep,
            cabac_init: cabac_init as usize,
            qp,
            deblock,
            offsets: offsets.map(|o| 2 * o),
        })
    }
}

fn weights(b: &mut Bits, refs: &[usize; 2]) -> Result<([u32; 2], [Vec<Weight>; 2])> {
    let shifts = [b.ue(), b.ue()];
    if shifts.iter().any(|s| *s > 7) {
        return Err(Error::Damaged("the weights of a slice"));
    }
    let mut out = [Vec::new(), Vec::new()];
    for (list, &n) in out.iter_mut().zip(refs) {
        for _ in 0..n {
            let mut w = [
                (1 << shifts[0], 0),
                (1 << shifts[1], 0),
                (1 << shifts[1], 0),
            ];
            if b.flag() {
                w[0] = (b.se(), b.se());
            }
            if b.flag() {
                w[1] = (b.se(), b.se());
                w[2] = (b.se(), b.se());
            }
            if w.iter()
                .any(|(w, o)| !(-128..=128).contains(w) || !(-128..=127).contains(o))
            {
                return Err(Error::Damaged("the weights of a slice"));
            }
            list.push(w);
        }
    }
    Ok((shifts, out))
}

fn kept(b: &mut Bits) -> Result<Vec<Keep>> {
    let mut out = Vec::new();
    loop {
        out.push(match b.ue() {
            0 => return Ok(out),
            1 => Keep::Forget(b.ue().saturating_add(1)),
            2 => Keep::ForgetLong(b.ue()),
            3 => Keep::Long(b.ue().saturating_add(1), b.ue()),
            4 => Keep::Most(b.ue()),
            5 => Keep::ForgetAll,
            6 => Keep::ThisLong(b.ue()),
            _ => return Err(Error::Damaged("the pictures to keep")),
        });
        if out.len() > 66 {
            return Err(Error::Damaged("the pictures to keep"));
        }
    }
}

impl Header {
    /// Whether `next`, the header of a later slice, is of another picture (clause 7.4.1.2.4).
    pub fn starts_another(&self, next: &Header) -> bool {
        self.frame_num != next.frame_num
            || self.pps != next.pps
            || self.kept != next.kept
            || self.idr != next.idr
            || self.idr_id != next.idr_id
            || self.order_low != next.order_low
            || self.order_delta != next.order_delta
    }
}
