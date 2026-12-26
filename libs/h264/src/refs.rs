//! The pictures kept for others to refer to, and the order in which pictures are shown.

use alloc::sync::Arc;
use alloc::vec::Vec;

use crate::params::{Order, Sps};
use crate::picture::Picture;
use crate::slice::{Header, Keep, Kind};
use crate::{Error, Result};

/// A picture kept.
#[derive(Clone)]
struct Kept {
    pic: Arc<Picture>,
    frame_num: u32,
    /// Its number among those kept for long.
    long: Option<u32>,
}

/// An entry of a list of references.
#[derive(Clone)]
pub struct Reference {
    pub pic: Arc<Picture>,
    pub long: bool,
}

#[derive(Default)]
pub struct Refs {
    kept: Vec<Kept>,
    /// Those kept for long have numbers below this.
    most_long: u32,
    /// Of the last picture that others refer to: its number; its place in the order, high part
    /// and low.
    last_num: u32,
    last_high: i32,
    last_low: i32,
    /// Of the last picture: its number, and what was added to it.
    before_num: u32,
    before_offset: i32,
}

impl Refs {
    pub fn clear(&mut self) {
        *self = Refs::default();
    }

    /// The picture kept that is shown closest to `order`.
    pub fn nearest(&self, order: i32) -> Option<Arc<Picture>> {
        let nearest = self.kept.iter().min_by_key(|k| k.pic.order.abs_diff(order));
        nearest.map(|k| k.pic.clone())
    }

    /// Where the picture of this header is in the order in which they are shown, counted from the
    /// last that started anew, and how much later its first rows are. Call it once for each,
    /// before [`Refs::keep`].
    pub fn place(&mut self, sps: &Sps, h: &Header) -> (i32, i32) {
        let max_num = 1i32 << sps.frame_num_bits;
        // What the numbers have gone round adds up to.
        let offset = match () {
            _ if h.idr => 0,
            _ if self.before_num > h.frame_num => self.before_offset.wrapping_add(max_num),
            _ => self.before_offset,
        };
        let (top, bottom);
        match &sps.order {
            Order::Low(bits) => {
                if h.idr {
                    (self.last_high, self.last_low) = (0, 0);
                }
                let (low, max) = (h.order_low as i32, 1i32 << bits);
                let high = match low.wrapping_sub(self.last_low) {
                    d if d <= -max / 2 => self.last_high.wrapping_add(max),
                    d if d > max / 2 => self.last_high.wrapping_sub(max),
                    _ => self.last_high,
                };
                top = high.wrapping_add(low);
                bottom = top.wrapping_add(h.order_delta[1]);
                if h.kept {
                    (self.last_high, self.last_low) = (high, low);
                }
            }
            Order::Cycle(_, others, to_bottom, offsets) => {
                let mut n = match offsets.is_empty() {
                    true => 0,
                    false => offset.wrapping_add(h.frame_num as i32),
                };
                if !h.kept && n > 0 {
                    n -= 1;
                }
                let mut expected = 0i32;
                if n > 0 {
                    let (len, n) = (offsets.len() as i32, n - 1);
                    let all = offsets.iter().fold(0i32, |a, o| a.wrapping_add(*o));
                    expected = all.wrapping_mul(n / len);
                    for o in &offsets[..=(n % len) as usize] {
                        expected = expected.wrapping_add(*o);
                    }
                }
                if !h.kept {
                    expected = expected.wrapping_add(*others);
                }
                top = expected.wrapping_add(h.order_delta[0]);
                bottom = top.wrapping_add(*to_bottom).wrapping_add(h.order_delta[1]);
            }
            Order::Same => {
                let n = offset.wrapping_add(h.frame_num as i32).wrapping_mul(2);
                top = if h.kept { n } else { n.wrapping_sub(1) };
                bottom = top;
            }
        }
        (self.before_num, self.before_offset) = (h.frame_num, offset);
        let order = top.min(bottom);
        (order, top.wrapping_sub(order))
    }

    /// The numbers between that of the last picture and `h`'s belong to pictures that were left
    /// out, or lost: the last one stands for them.
    pub fn fill(&mut self, sps: &Sps, h: &Header) {
        if h.idr || h.frame_num == self.last_num {
            return;
        }
        let max = 1u32 << sps.frame_num_bits;
        let mut num = (self.last_num + 1) % max;
        let last = self.kept.iter().filter(|k| k.long.is_none());
        let Some(last) = last.max_by_key(|k| k.pic.order).map(|k| k.pic.clone()) else {
            return;
        };
        // More than are kept at once push out all the others anyway.
        let missing = (h.frame_num + max - num) % max;
        let most = sps.refs.max(1) as u32;
        if missing > most {
            num = (h.frame_num + max - most) % max;
        }
        while num != h.frame_num {
            self.slide(sps, num);
            self.kept.push(Kept {
                pic: last.clone(),
                frame_num: num,
                long: None,
            });
            self.last_num = num;
            num = (num + 1) % max;
        }
    }

    /// Makes room for one more: the oldest goes. `num`: the number of the picture that comes.
    fn slide(&mut self, sps: &Sps, num: u32) {
        while self.kept.len() >= sps.refs.max(1) {
            let short = self
                .kept
                .iter()
                .enumerate()
                .filter(|(_, k)| k.long.is_none());
            let oldest = short.min_by_key(|(_, k)| wrap(sps, k.frame_num, num));
            match oldest.map(|(i, _)| i) {
                Some(i) => self.kept.remove(i),
                None => return,
            };
        }
    }

    /// Keeps a picture that was decoded, if others refer to it, and does what its header says with
    /// the others. `later`: as [`Refs::place`] gave it.
    pub fn keep(&mut self, sps: &Sps, h: &Header, pic: &Arc<Picture>, later: i32) -> Result<()> {
        if !h.kept {
            return Ok(());
        }
        let mut this = Kept {
            pic: pic.clone(),
            frame_num: h.frame_num,
            long: None,
        };
        self.last_num = h.frame_num;
        if h.idr {
            self.kept.clear();
            self.most_long = 0;
            if h.idr_long {
                (this.long, self.most_long) = (Some(0), 1);
            }
            self.kept.push(this);
            return Ok(());
        }
        let Some(todo) = &h.keep else {
            self.slide(sps, h.frame_num);
            self.kept.push(this);
            return Ok(());
        };
        let number = |k: &Kept| wrap(sps, k.frame_num, h.frame_num);
        for t in todo {
            match *t {
                Keep::Forget(n) => {
                    let n = h.frame_num as i32 - n as i32;
                    self.kept.retain(|k| k.long.is_some() || number(k) != n);
                }
                Keep::ForgetLong(n) => self.kept.retain(|k| k.long != Some(n)),
                Keep::Long(n, long) => {
                    let n = h.frame_num as i32 - n as i32;
                    let which = |k: &Kept| k.long.is_none() && number(k) == n;
                    if long < self.most_long && self.kept.iter().any(which) {
                        self.kept.retain(|k| k.long != Some(long));
                        for k in self.kept.iter_mut().filter(|k| which(k)) {
                            k.long = Some(long);
                        }
                    }
                }
                Keep::Most(n) => {
                    self.most_long = n;
                    self.kept.retain(|k| k.long.is_none_or(|l| l < n));
                }
                Keep::ForgetAll => {
                    self.kept.clear();
                    self.most_long = 0;
                    this.frame_num = 0;
                    (self.last_num, self.last_high) = (0, 0);
                    // From here on it is at the start of the order.
                    self.last_low = later;
                    (self.before_num, self.before_offset) = (0, 0);
                }
                Keep::ThisLong(n) => {
                    if n >= self.most_long {
                        return Err(Error::Damaged("the pictures to keep"));
                    }
                    self.kept.retain(|k| k.long != Some(n));
                    this.long = Some(n);
                }
            }
        }
        // A stream that is right leaves room; one that is not must not keep more and more.
        self.slide(sps, h.frame_num);
        if self.kept.len() < sps.refs.max(1) {
            self.kept.push(this);
        }
        Ok(())
    }

    /// The lists of references of a slice of a picture at `order`: as they start, and then with the
    /// changes its header has.
    pub fn lists(&self, sps: &Sps, h: &Header, order: i32) -> Result<[Vec<Reference>; 2]> {
        let entry = |k: &&Kept| Reference {
            pic: k.pic.clone(),
            long: k.long.is_some(),
        };
        let number = |k: &Kept| wrap(sps, k.frame_num, h.frame_num);
        let mut long: Vec<&Kept> = self.kept.iter().filter(|k| k.long.is_some()).collect();
        long.sort_by_key(|k| k.long);
        let mut short: Vec<&Kept> = self.kept.iter().filter(|k| k.long.is_none()).collect();
        let mut out = [Vec::new(), Vec::new()];
        match h.kind {
            Kind::I => return Ok(out),
            Kind::P => {
                short.sort_by_key(|k| -number(k));
                out[0] = short.iter().chain(&long).map(entry).collect();
            }
            Kind::B => {
                short.sort_by_key(|k| k.pic.order);
                let split = short.partition_point(|k| k.pic.order < order);
                let (before, after) = short.split_at(split);
                let before: Vec<&Kept> = before.iter().rev().copied().collect();
                out[0] = before.iter().chain(after).chain(&long).map(entry).collect();
                out[1] = after
                    .iter()
                    .chain(&before)
                    .chain(&long)
                    .map(entry)
                    .collect();
                let same = |(a, b): (&Reference, &Reference)| Arc::ptr_eq(&a.pic, &b.pic);
                if out[1].len() > 1 && out[0].iter().zip(&out[1]).all(same) {
                    out[1].swap(0, 1);
                }
            }
        }
        for ((list, moves), &n) in out.iter_mut().zip(&h.moves).zip(&h.refs) {
            list.truncate(n);
            let max = 1i32 << sps.frame_num_bits;
            let mut num = h.frame_num as i32;
            for (at, &(what, by)) in moves.iter().enumerate() {
                let found = if what == 2 {
                    self.kept.iter().find(|k| k.long == Some(by))
                } else {
                    let by = (by as i32).wrapping_add(1);
                    num = if what == 0 {
                        num.wrapping_sub(by)
                    } else {
                        num.wrapping_add(by)
                    };
                    num = num.rem_euclid(max);
                    let n = if num > h.frame_num as i32 {
                        num - max
                    } else {
                        num
                    };
                    let mut short = self.kept.iter().filter(|k| k.long.is_none());
                    short.find(|k| number(k) == n)
                };
                // One that is not there was lost: the list stays as it is.
                let (Some(found), true) = (found, at < n) else {
                    continue;
                };
                let found = entry(&found);
                // It goes in here, and those after it move on, without it.
                let is = |r: &Reference| Arc::ptr_eq(&r.pic, &found.pic) && r.long == found.long;
                let mut rest = list.split_off(at.min(list.len()));
                rest.retain(|r| !is(r));
                list.push(found);
                list.append(&mut rest);
                list.truncate(n);
            }
            // Those that are missing: the nearest there is, or nothing can be decoded.
            if n > 0 && list.is_empty() {
                let any = self.kept.iter().max_by_key(|k| k.pic.order);
                let any = any.ok_or(Error::Damaged("a picture without the one it is made from"))?;
                list.push(entry(&any));
            }
            while let Some(last) = list.last().cloned().filter(|_| list.len() < n) {
                list.push(last);
            }
        }
        Ok(out)
    }
}

/// The number of a picture, taking those larger than that of the current one for older.
fn wrap(sps: &Sps, num: u32, current: u32) -> i32 {
    let num = num as i32;
    if num > current as i32 {
        num - (1 << sps.frame_num_bits)
    } else {
        num
    }
}
