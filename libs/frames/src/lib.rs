//! Physical frame allocator: one bit per 4 KiB frame in a bitmap the caller provides (a set bit
//! is a free frame). Starts with every frame in use; the boot path adds the usable ranges and
//! then reserves what the machine and the kernel image occupy.
//!
//! It detects a frame freed twice, a free of a frame outside the bitmap and unaligned frees. It
//! cannot tell a reserved frame from an allocated one, so the kernel must only free what it
//! allocated.

#![no_std]

pub const FRAME: u64 = 4096;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FreeError {
    Unaligned,
    /// Beyond what the bitmap tracks.
    OutOfRange,
    /// The frame is already free.
    NotAllocated,
}

pub struct Frames<'a> {
    bits: &'a mut [u64],
    free: usize,
    /// Word where the next search starts (next-fit keeps allocation cheap).
    hint: usize,
}

impl<'a> Frames<'a> {
    /// All frames start in use. The bitmap is cleared here, so any contents are fine.
    pub fn new(bits: &'a mut [u64]) -> Self {
        bits.fill(0);
        Frames {
            bits,
            free: 0,
            hint: 0,
        }
    }

    /// Frames the bitmap tracks; physical addresses from `capacity() * FRAME` up are ignored.
    pub fn capacity(&self) -> u64 {
        self.bits.len() as u64 * 64
    }

    pub fn free_frames(&self) -> usize {
        self.free
    }

    pub fn is_free(&self, phys: u64) -> bool {
        let f = phys / FRAME;
        f < self.capacity() && self.bits[(f / 64) as usize] & (1 << (f % 64)) != 0
    }

    /// Marks `[start, end)` free, rounding inward to whole frames and clipping to the bitmap.
    /// Returns how many frames changed from used to free.
    pub fn add_free(&mut self, start: u64, end: u64) -> usize {
        let first = start.div_ceil(FRAME);
        let last = (end / FRAME).min(self.capacity());
        self.set_range(first, last, true)
    }

    /// Marks `[start, end)` in use, rounding outward to whole frames. Returns how many frames
    /// changed from free to used.
    pub fn reserve(&mut self, start: u64, end: u64) -> usize {
        let first = start / FRAME;
        let last = end.div_ceil(FRAME).min(self.capacity());
        self.set_range(first, last, false)
    }

    fn set_range(&mut self, first: u64, last: u64, free: bool) -> usize {
        let mut changed = 0;
        let mut f = first;
        while f < last {
            let (w, b) = ((f / 64) as usize, f % 64);
            // Whole word at once when aligned and the range covers it.
            if b == 0 && last - f >= 64 {
                let old = self.bits[w];
                self.bits[w] = if free { !0 } else { 0 };
                changed += if free {
                    (!old).count_ones()
                } else {
                    old.count_ones()
                } as usize;
                f += 64;
                continue;
            }
            let mask = 1u64 << b;
            let was_free = self.bits[w] & mask != 0;
            if was_free != free {
                self.bits[w] ^= mask;
                changed += 1;
            }
            f += 1;
        }
        if free {
            self.free += changed;
        } else {
            self.free -= changed;
        }
        changed
    }

    /// One frame; its physical address.
    pub fn alloc(&mut self) -> Option<u64> {
        let n = self.bits.len();
        for k in 0..n {
            let w = (self.hint + k) % n;
            let word = self.bits[w];
            if word != 0 {
                let b = word.trailing_zeros() as u64;
                self.bits[w] = word & (word - 1);
                self.free -= 1;
                self.hint = w;
                return Some((w as u64 * 64 + b) * FRAME);
            }
        }
        None
    }

    /// `count` consecutive frames; the physical address of the first. Lowest address wins.
    pub fn alloc_contiguous(&mut self, count: usize) -> Option<u64> {
        if count == 0 || count > self.free {
            return None;
        }
        let cap = self.capacity();
        let (mut run_start, mut run) = (0u64, 0usize);
        let mut f = 0u64;
        while f < cap {
            let w = (f / 64) as usize;
            // Skip fully used words quickly.
            if f.is_multiple_of(64) && self.bits[w] == 0 {
                run = 0;
                f += 64;
                continue;
            }
            if self.bits[w] & (1 << (f % 64)) != 0 {
                if run == 0 {
                    run_start = f;
                }
                run += 1;
                if run == count {
                    self.set_range(run_start, run_start + count as u64, false);
                    return Some(run_start * FRAME);
                }
            } else {
                run = 0;
            }
            f += 1;
        }
        None
    }

    pub fn free(&mut self, phys: u64) -> Result<(), FreeError> {
        if !phys.is_multiple_of(FRAME) {
            return Err(FreeError::Unaligned);
        }
        let f = phys / FRAME;
        if f >= self.capacity() {
            return Err(FreeError::OutOfRange);
        }
        let (w, mask) = ((f / 64) as usize, 1u64 << (f % 64));
        if self.bits[w] & mask != 0 {
            return Err(FreeError::NotAllocated);
        }
        self.bits[w] |= mask;
        self.free += 1;
        self.hint = self.hint.min(w);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    extern crate std;
    use std::vec;
    use std::vec::Vec;

    use super::*;

    fn fresh(words: usize) -> Vec<u64> {
        vec![!0; words] // garbage: `new` must clear it
    }

    #[test]
    fn starts_empty_and_fills_by_range() {
        let mut bits = fresh(4); // 256 frames = 1 MiB
        let mut f = Frames::new(&mut bits);
        assert_eq!((f.free_frames(), f.alloc()), (0, None));
        // unaligned edges round inward: [0x1800, 0x5800) holds frames 2,3,4 only
        assert_eq!(f.add_free(0x1800, 0x5800), 3);
        assert_eq!(f.free_frames(), 3);
        assert!(!f.is_free(0x1000) && f.is_free(0x2000) && f.is_free(0x4000) && !f.is_free(0x5000));
        // adding again changes nothing
        assert_eq!(f.add_free(0x1800, 0x5800), 0);
        assert_eq!(f.free_frames(), 3);
    }

    #[test]
    fn reserve_rounds_outward() {
        let mut bits = fresh(4);
        let mut f = Frames::new(&mut bits);
        f.add_free(0, 0x10_0000);
        assert_eq!(f.free_frames(), 256);
        // [0x1800, 0x2800) touches frames 1 and 2
        assert_eq!(f.reserve(0x1800, 0x2800), 2);
        assert!(f.is_free(0) && !f.is_free(0x1000) && !f.is_free(0x2000) && f.is_free(0x3000));
        assert_eq!(f.free_frames(), 254);
        assert_eq!(f.reserve(0x1800, 0x2800), 0);
    }

    #[test]
    fn ranges_beyond_the_bitmap_are_ignored() {
        let mut bits = fresh(1); // 64 frames = 256 KiB
        let mut f = Frames::new(&mut bits);
        assert_eq!(f.add_free(0, 0x100_0000), 64);
        assert_eq!(f.reserve(0x3_0000, 0x100_0000), 16);
        assert_eq!(f.free_frames(), 48);
        assert!(!f.is_free(0x100_0000));
        assert_eq!(f.free(0x100_0000), Err(FreeError::OutOfRange));
    }

    #[test]
    fn alloc_is_unique_and_exhausts() {
        let mut bits = fresh(2);
        let mut f = Frames::new(&mut bits);
        f.add_free(0x1000, 0x2_0000); // frames 1..32
        let mut got = Vec::new();
        while let Some(p) = f.alloc() {
            got.push(p);
        }
        assert_eq!(got.len(), 31);
        assert_eq!(f.free_frames(), 0);
        got.sort();
        got.dedup();
        assert_eq!(got.len(), 31);
        assert!(
            got.iter()
                .all(|&p| (0x1000..0x2_0000).contains(&p) && p % FRAME == 0)
        );
    }

    #[test]
    fn free_detects_misuse_and_reuses() {
        let mut bits = fresh(1);
        let mut f = Frames::new(&mut bits);
        f.add_free(0x1000, 0x4000);
        let a = f.alloc().unwrap();
        assert_eq!(f.free(a + 8), Err(FreeError::Unaligned));
        assert_eq!(f.free(a), Ok(()));
        assert_eq!(f.free(a), Err(FreeError::NotAllocated));
        assert_eq!(f.free_frames(), 3);
        // the freed frame is handed out again
        let again: Vec<u64> = (0..3).map(|_| f.alloc().unwrap()).collect();
        assert!(again.contains(&a));
        assert_eq!(f.alloc(), None);
    }

    #[test]
    fn whole_word_fast_path_matches_the_slow_one() {
        let mut bits = fresh(8); // 512 frames
        let mut f = Frames::new(&mut bits);
        assert_eq!(f.add_free(0, 512 * FRAME), 512);
        assert_eq!(f.reserve(10 * FRAME, 400 * FRAME), 390);
        assert_eq!(f.free_frames(), 122);
        assert_eq!(f.add_free(100 * FRAME, 300 * FRAME), 200);
        assert_eq!(f.free_frames(), 322);
        let count = (0..512).filter(|&i| f.is_free(i * FRAME)).count();
        assert_eq!(count, 322);
    }

    #[test]
    fn contiguous_runs() {
        let mut bits = fresh(4);
        let mut f = Frames::new(&mut bits);
        f.add_free(0x1000, 0x10_0000);
        // punch holes so the first long run is not at the start
        f.reserve(0x4000, 0x5000);
        f.reserve(0x8000, 0x9000);
        assert_eq!(f.alloc_contiguous(2), Some(0x1000));
        assert_eq!(f.alloc_contiguous(3), Some(0x5000));
        assert_eq!(f.alloc_contiguous(100), Some(0x9000));
        let before = f.free_frames();
        assert_eq!(f.alloc_contiguous(0), None);
        assert_eq!(f.alloc_contiguous(1000), None);
        assert_eq!(f.free_frames(), before);
        for i in 0..100 {
            f.free(0x9000 + i * FRAME).unwrap();
        }
        assert_eq!(f.free_frames(), before + 100);
    }

    #[test]
    fn contiguous_run_across_words() {
        let mut bits = fresh(4);
        let mut f = Frames::new(&mut bits);
        f.add_free(60 * FRAME, 70 * FRAME); // straddles the word boundary at 64
        assert_eq!(f.alloc_contiguous(10), Some(60 * FRAME));
        assert_eq!(f.free_frames(), 0);
    }
}
