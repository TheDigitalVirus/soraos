//! Typed access to memory-mapped device registers.
//!
//! All accessors compile to a single load or store (`arch::mmio`), so a hypervisor can always
//! emulate the access (HVF cannot emulate e.g. post-indexed or pair accesses to MMIO).

use crate::arch::mmio;
use crate::mm::addr::VirtAddr;

/// A mapped MMIO window. Cheap to copy; bounds-checked accessors.
#[derive(Clone, Copy, Debug)]
pub struct MmioRegion {
    base: usize,
    len: usize,
}

impl MmioRegion {
    /// # Safety
    /// `[base, base+len)` must be mapped as device memory for the lifetime of the kernel (or of
    /// every copy of the returned value).
    pub const unsafe fn from_raw(base: usize, len: usize) -> Self {
        Self { base, len }
    }

    pub fn base(&self) -> VirtAddr {
        VirtAddr::new(self.base)
    }

    pub fn len(&self) -> usize {
        self.len
    }

    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// Sub-window `[off, off+len)`.
    pub fn subregion(&self, off: usize, len: usize) -> MmioRegion {
        assert!(
            off.checked_add(len).is_some_and(|e| e <= self.len),
            "MMIO subregion out of bounds"
        );
        MmioRegion {
            base: self.base + off,
            len,
        }
    }

    #[inline(always)]
    fn addr(&self, off: usize, size: usize) -> usize {
        assert!(
            off + size <= self.len && off.is_multiple_of(size),
            "MMIO access out of bounds/misaligned"
        );
        self.base + off
    }

    #[inline]
    pub fn read8(&self, off: usize) -> u8 {
        let a = self.addr(off, 1);
        // SAFETY: `a` is aligned and inside the mapped device window (checked above).
        unsafe { mmio::read8(a) }
    }

    #[inline]
    pub fn write8(&self, off: usize, val: u8) {
        let a = self.addr(off, 1);
        // SAFETY: as in `read8`.
        unsafe { mmio::write8(a, val) }
    }

    #[inline]
    pub fn read16(&self, off: usize) -> u16 {
        let a = self.addr(off, 2);
        // SAFETY: `a` is aligned and inside the mapped device window (checked above).
        unsafe { mmio::read16(a) }
    }

    #[inline]
    pub fn write16(&self, off: usize, val: u16) {
        let a = self.addr(off, 2);
        // SAFETY: as in `read16`.
        unsafe { mmio::write16(a, val) }
    }

    #[inline]
    pub fn read32(&self, off: usize) -> u32 {
        let a = self.addr(off, 4);
        // SAFETY: `a` is aligned and inside the mapped device window (checked above).
        unsafe { mmio::read32(a) }
    }

    #[inline]
    pub fn write32(&self, off: usize, val: u32) {
        let a = self.addr(off, 4);
        // SAFETY: as in `read32`.
        unsafe { mmio::write32(a, val) }
    }

    #[inline]
    pub fn read64(&self, off: usize) -> u64 {
        let a = self.addr(off, 8);
        // SAFETY: `a` is aligned and inside the mapped device window (checked above).
        unsafe { mmio::read64(a) }
    }

    #[inline]
    pub fn write64(&self, off: usize, val: u64) {
        let a = self.addr(off, 8);
        // SAFETY: as in `read64`.
        unsafe { mmio::write64(a, val) }
    }
}
