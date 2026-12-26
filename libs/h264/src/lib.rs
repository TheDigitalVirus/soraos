//! H.264 video (ITU-T H.264, also AVC): pictures of 4:2:0 and 8 bits, one after the other in time,
//! of the profiles Baseline, Main and High. That is what cameras, phones and web pages make.
//!
//! Not here: interlaced video, macroblocks in groups or in any order by a map, slices whose data are
//! in three parts, more than 8 bits, other colours than 4:2:0, and video without loss. A video with
//! any of them is refused with an [`Error::Unsupported`] that names it.
//!
//! The pictures come out in the order in which they are coded. When to show each is what the file
//! says that holds the video; [`Picture::group`] and [`Picture::order`] say in which order.

#![no_std]
#![forbid(unsafe_code)]

extern crate alloc;

use alloc::boxed::Box;
use alloc::sync::Arc;
use alloc::vec::Vec;
use core::fmt;

mod bits;
mod cabac;
mod cavlc;
mod code;
mod deblock;
mod inter;
mod intra;
mod mb;
mod params;
mod picture;
mod refs;
mod slice;
mod tables;
mod transform;

use bits::Bits;
use cabac::Cabac;
use code::{Arithmetic, Variable};
use mb::{Frame, NOBODY, Slice};
use params::{Pps, Scales, Sps};
use picture::Pool;
use refs::Refs;
use slice::{Header, Keep, Sets};

pub use params::Colours;
pub use picture::Picture;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    /// The data are not right: what of them.
    Damaged(&'static str),
    /// They are, but this cannot be read here: what it is.
    Unsupported(&'static str),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        match self {
            Error::Damaged(what) => write!(f, "damaged video: {what}"),
            Error::Unsupported(what) => write!(f, "this video has {what}"),
        }
    }
}

impl core::error::Error for Error {}

pub type Result<T> = core::result::Result<T, Error>;

/// The parameter sets that came so far.
#[derive(Default)]
struct Known {
    sps: Vec<Arc<Sps>>,
    pps: Vec<(Arc<Pps>, Option<Arc<Scales>>)>,
}

impl Known {
    fn find(&self, pps: u32) -> Result<(&Arc<Sps>, &Arc<Pps>)> {
        const NONE: Error = Error::Damaged("a picture without its parameters");
        let (pps, _) = self.pps.iter().find(|p| p.0.id == pps).ok_or(NONE)?;
        let sps = self.sps.iter().find(|s| s.id == pps.sps).ok_or(NONE)?;
        Ok((sps, pps))
    }

    fn scales(&mut self, pps: &Pps, sps: &Sps) -> Arc<Scales> {
        let new = || Arc::new(Scales::new(&pps.weights(sps)));
        match self.pps.iter_mut().find(|p| p.0.id == pps.id) {
            Some((_, scales)) => scales.get_or_insert_with(new).clone(),
            None => new(),
        }
    }
}

impl Sets for Known {
    fn sets(&self, pps: u32) -> Result<(&Sps, &Pps)> {
        self.find(pps).map(|(s, p)| (&**s, &**p))
    }
}

/// The picture being decoded.
struct Current {
    h: Header,
    sps: Arc<Sps>,
    /// How much later its first rows are than itself.
    later: i32,
}

#[derive(Default)]
pub struct Decoder {
    known: Known,
    pool: Pool,
    refs: Refs,
    frame: Box<Frame>,
    current: Option<Current>,
    group: u32,
    /// The unit being read.
    data: Vec<u8>,
    trouble: Option<Error>,
}

impl Decoder {
    pub fn new() -> Decoder {
        Decoder::default()
    }

    /// The size of the video in samples, once it is known.
    pub fn size(&self) -> Option<[usize; 2]> {
        let sps = self.known.sps.first()?;
        let [left, right, top, bottom] = sps.crop;
        let size = [
            16 * sps.width - left - right,
            16 * sps.height - top - bottom,
        ];
        Some(size.map(|n| n as usize))
    }

    /// Decodes a unit, without what is before it in a file: a start code or its length. Returns the
    /// picture before, if this one starts another; [`Decoder::finish`] gives the last one. What is wrong within a
    /// picture is not an error here: it is shown as well as it can be, and [`Decoder::trouble`] says
    /// what it was.
    pub fn unit(&mut self, unit: &[u8]) -> Result<Option<Arc<Picture>>> {
        let Some((&head, body)) = unit.split_first() else {
            return Ok(None);
        };
        let (importance, kind) = (head >> 5 & 3, head & 31);
        let mut data = core::mem::take(&mut self.data);
        let done = match kind {
            1 | 5 | 7 | 8 => {
                bits::payload(body, &mut data);
                match kind {
                    7 => self.sps(&data),
                    8 => self.pps(&data),
                    _ => self.slice(kind, importance, &data),
                }
            }
            2..=4 => Err(Error::Unsupported("slices in parts")),
            _ => Ok(None),
        };
        self.data = data;
        match done {
            Err(e @ Error::Damaged(_)) if kind == 1 || kind == 5 => {
                self.trouble = Some(e);
                Ok(None)
            }
            done => done,
        }
    }

    /// What went wrong since this was last asked.
    pub fn trouble(&mut self) -> Option<Error> {
        self.trouble.take()
    }

    /// Forgets all pictures: the next one is from another place of the video.
    pub fn restart(&mut self) {
        self.current = None;
        self.refs.clear();
        self.group = self.group.wrapping_add(1);
    }

    fn sps(&mut self, data: &[u8]) -> Result<Option<Arc<Picture>>> {
        let done = self.finish();
        let sps = Arc::new(Sps::read(data)?);
        if sps.mixed {
            return Err(Error::Unsupported("rows in two fields"));
        }
        // What a picture's parameters make of these may change with them.
        for (pps, scales) in &mut self.known.pps {
            if pps.sps == sps.id {
                *scales = None;
            }
        }
        match self.known.sps.iter_mut().find(|s| s.id == sps.id) {
            Some(s) => *s = sps,
            None => self.known.sps.push(sps),
        }
        Ok(done)
    }

    fn pps(&mut self, data: &[u8]) -> Result<Option<Arc<Picture>>> {
        let done = self.finish();
        let pps = Arc::new(Pps::read(data)?);
        match self.known.pps.iter_mut().find(|p| p.0.id == pps.id) {
            Some(p) => *p = (pps, None),
            None => self.known.pps.push((pps, None)),
        }
        Ok(done)
    }

    fn slice(&mut self, kind: u8, importance: u8, data: &[u8]) -> Result<Option<Arc<Picture>>> {
        let mut bits = Bits::new(data);
        let h = Header::read(&mut bits, kind, importance, &self.known)?;
        if h.redundant {
            return Ok(None);
        }
        let (sps, pps) = self.known.find(h.pps)?;
        let (sps, pps) = (sps.clone(), pps.clone());
        let mut done = None;
        if self.current.as_ref().is_none_or(|c| c.h.starts_another(&h)) {
            done = self.finish();
            self.start(&sps, h.clone())?;
        }
        let made = self.make(&sps, &pps, &h, bits, data);
        if let Err(e) = made {
            self.trouble = Some(e);
        }
        Ok(done)
    }

    fn start(&mut self, sps: &Arc<Sps>, h: Header) -> Result<()> {
        let size = [16 * sps.width as usize, 16 * sps.height as usize];
        if h.idr {
            self.group = self.group.wrapping_add(1);
            if [self.frame.pic.width, self.frame.pic.height] != size {
                self.pool.clear();
            }
        }
        self.refs.fill(sps, &h);
        let (order, later) = self.refs.place(sps, &h);
        let mut pic = self.pool.take(sps)?;
        (pic.order, pic.group) = (order, self.group);
        self.frame.start(pic);
        self.current = Some(Current {
            h,
            sps: sps.clone(),
            later,
        });
        Ok(())
    }

    /// Makes the macroblocks of a slice.
    fn make(
        &mut self,
        sps: &Sps,
        pps: &Pps,
        h: &Header,
        mut bits: Bits,
        data: &[u8],
    ) -> Result<()> {
        let lists = self.refs.lists(sps, h, self.frame.pic.order)?;
        let size = [self.frame.pic.width, self.frame.pic.height];
        if lists
            .iter()
            .flatten()
            .any(|r| [r.pic.width, r.pic.height] != size)
        {
            return Err(Error::Damaged("a picture made from one of another size"));
        }
        let scales = self.known.scales(pps, sps);
        let frame = &mut *self.frame;
        if !pps.cabac {
            let code = Variable { bits, run: None };
            return Slice::new(code, h, sps, pps, &scales, frame, &lists).run();
        }
        bits.align();
        let contexts = cabac::contexts(h.cabac_init, h.qp);
        let end = data.len() - bits.bytes().len();
        let code = Arithmetic(Cabac::new(&data[end..], contexts));
        Slice::new(code, h, sps, pps, &scales, frame, &lists).run()
    }

    /// The last picture is over: there is no more of it.
    pub fn finish(&mut self) -> Option<Arc<Picture>> {
        let Current { h, sps, later } = self.current.take()?;
        let frame = &mut *self.frame;
        if frame.missing > 0 {
            self.trouble
                .get_or_insert(Error::Damaged("a picture that is not whole"));
            patch(frame, self.refs.nearest(frame.pic.order));
        }
        deblock::picture(frame);
        let mut pic = core::mem::take(&mut frame.pic);
        (frame.pic.width, frame.pic.height) = (pic.width, pic.height);
        if h.keep
            .as_ref()
            .is_some_and(|k| k.contains(&Keep::ForgetAll))
        {
            // This one counts as the start of what follows.
            self.group = self.group.wrapping_add(1);
            (pic.order, pic.group) = (0, self.group);
        }
        let pic = self.pool.share(pic);
        if let Err(e) = self.refs.keep(&sps, &h, &pic, later) {
            self.trouble = Some(e);
        }
        Some(pic)
    }
}

/// Where a picture has nothing, it gets what another has there.
fn patch(frame: &mut Frame, other: Option<Arc<Picture>>) {
    let width = frame.pic.width / 16;
    let missing = frame
        .info
        .iter()
        .enumerate()
        .filter(|(_, i)| i.slice == NOBODY);
    let size = [frame.pic.width, frame.pic.height];
    let other = other.filter(|o| [o.width, o.height] == size);
    for (mb, _) in missing {
        for (i, plane) in frame.pic.planes.iter_mut().enumerate() {
            let half = usize::from(i > 0);
            let (n, stride) = (16 >> half, frame.pic.stride >> half);
            let at = n * (mb / width * stride + mb % width);
            for row in 0..n {
                let at = at + row * stride..at + row * stride + n;
                match &other {
                    Some(o) => plane[at.clone()].copy_from_slice(&o.planes[i][at]),
                    None => plane[at].fill(128),
                }
            }
        }
        // Nothing that a later picture could go on from.
        let small = 2 * width;
        let at = mb / width * 2 * small + 2 * (mb % width);
        for list in 0..2 {
            for at in [at, at + small] {
                frame.pic.index[list][at..at + 2].fill(-1);
                frame.pic.from[list][at..at + 2].fill(picture::NONE);
            }
        }
    }
}
