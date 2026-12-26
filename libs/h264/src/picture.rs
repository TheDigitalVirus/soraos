//! A decoded picture: its samples, and what later ones need to know of how it was made.

use alloc::sync::Arc;
use alloc::vec::Vec;

use crate::params::{Colours, Sps};
use crate::{Error, Result};

/// A place in another picture, in quarters of a sample.
pub type Vector = [i16; 2];

/// No picture.
pub const NONE: i32 = -1;

/// Y, then Cb and Cr of half the width and height.
#[derive(Default)]
pub struct Picture {
    pub planes: [Vec<u8>; 3],
    /// Bytes per row of Y; half of it in the others.
    pub stride: usize,
    /// All of it, in samples: whole macroblocks.
    pub width: usize,
    pub height: usize,
    /// The part to be shown: columns to leave out at the left, rows at the top, and its size.
    pub left: usize,
    pub top: usize,
    pub shown: [usize; 2],
    pub colours: Colours,
    /// Where it is in the order they are shown: first those of a group, which starts with a picture
    /// that needs no other, and within it by this number.
    pub group: u32,
    pub order: i32,
    /// One number for each picture of a video.
    pub id: i32,
    /// For each block of 4 × 4, where it came from in the pictures of each list.
    pub(crate) vectors: [Vec<Vector>; 2],
    /// For each of 8 × 8: the picture's id ([`NONE`]: it did not use one), and its place in the
    /// list then.
    pub(crate) from: [Vec<i32>; 2],
    pub(crate) index: [Vec<i8>; 2],
}

impl Picture {
    /// The samples to be shown of a plane: the rows start at the first byte of the slice, every
    /// so many bytes; and the size.
    pub fn plane(&self, i: usize) -> (&[u8], usize, [usize; 2]) {
        let half = usize::from(i > 0);
        let stride = self.stride >> half;
        let start = (self.top >> half) * stride + (self.left >> half);
        let size = self.shown.map(|n| n.div_ceil(1 + half));
        (self.planes[i].get(start..).unwrap_or(&[]), stride, size)
    }

    /// Makes it one of this kind of video, whatever it was.
    fn shape(&mut self, sps: &Sps) {
        let (w, h) = (sps.width as usize, sps.height as usize);
        let blocks = w * h;
        if (self.width, self.height) != (16 * w, 16 * h) {
            self.planes = [
                vec(256 * blocks, 0),
                vec(64 * blocks, 128),
                vec(64 * blocks, 128),
            ];
            self.vectors = [vec(16 * blocks, [0; 2]), vec(16 * blocks, [0; 2])];
            self.from = [vec(4 * blocks, NONE), vec(4 * blocks, NONE)];
            self.index = [vec(4 * blocks, -1), vec(4 * blocks, -1)];
        }
        (self.stride, self.width, self.height) = (16 * w, 16 * w, 16 * h);
        let [left, right, top, bottom] = sps.crop.map(|n| n as usize);
        (self.left, self.top) = (left, top);
        self.shown = [16 * w - left - right, 16 * h - top - bottom];
        self.colours = sps.colours;
    }
}

fn vec<T: Clone>(n: usize, v: T) -> Vec<T> {
    alloc::vec![v; n]
}

/// The pictures made so far: one that nobody has any more is used again.
#[derive(Default)]
pub struct Pool {
    all: Vec<Arc<Picture>>,
    ids: i32,
}

impl Pool {
    /// More than this many in use at once: somebody keeps them.
    const MOST: usize = 64;

    pub fn take(&mut self, sps: &Sps) -> Result<Picture> {
        self.ids = self.ids.wrapping_add(1).max(0);
        let free = self.all.iter_mut().position(|p| Arc::get_mut(p).is_some());
        let mut pic = match free {
            Some(i) => Arc::into_inner(self.all.swap_remove(i)).unwrap_or_default(),
            None if self.all.len() >= Pool::MOST => {
                return Err(Error::Unsupported("so many pictures at once"));
            }
            None => Picture::default(),
        };
        pic.shape(sps);
        pic.id = self.ids;
        Ok(pic)
    }

    /// The picture is done: others may have it, and it comes back here after them.
    pub fn share(&mut self, pic: Picture) -> Arc<Picture> {
        let pic = Arc::new(pic);
        self.all.push(pic.clone());
        pic
    }

    pub fn clear(&mut self) {
        self.all.clear();
    }
}
