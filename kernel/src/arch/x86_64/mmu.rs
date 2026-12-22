//! 4-level paging (not ported yet; `kernel-x64/src/paging.rs` is the reference).

use crate::mm::addr::{PhysAddr, VirtAddr};

pub use super::super::mapping::{MapError, MapFlags};

pub const PAGE_SIZE: usize = 4096;

pub struct PageTable {
    root: PhysAddr,
    asid: u16,
}

impl PageTable {
    pub fn new_kernel() -> Result<Self, MapError> {
        missing!("kernel page table")
    }

    pub fn new_user(_asid: u16) -> Result<Self, MapError> {
        missing!("user page table")
    }

    pub fn root(&self) -> PhysAddr {
        self.root
    }

    pub fn asid(&self) -> u16 {
        self.asid
    }

    pub fn hw_root(&self) -> u64 {
        self.root.as_usize() as u64 | u64::from(self.asid)
    }

    pub fn map(
        &mut self,
        _va: VirtAddr,
        _pa: PhysAddr,
        _len: usize,
        _flags: MapFlags,
    ) -> Result<(), MapError> {
        missing!("page mapping")
    }

    pub fn map_huge(
        &mut self,
        _va: VirtAddr,
        _pa: PhysAddr,
        _len: usize,
        _flags: MapFlags,
    ) -> Result<(), MapError> {
        missing!("huge page mapping")
    }

    pub fn unmap(
        &mut self,
        _va: VirtAddr,
        _len: usize,
        _f: impl FnMut(VirtAddr, PhysAddr),
    ) -> Result<(), MapError> {
        missing!("page unmapping")
    }

    pub fn protect(
        &mut self,
        _va: VirtAddr,
        _len: usize,
        _flags: MapFlags,
    ) -> Result<(), MapError> {
        missing!("page protection")
    }

    pub fn count_mapped(&self, _va: VirtAddr, _len: usize) -> usize {
        missing!("page walk")
    }

    pub fn translate(&self, _va: VirtAddr) -> Option<(PhysAddr, MapFlags)> {
        missing!("address translation")
    }
}

pub fn asid_bits() -> u32 {
    missing!("PCID")
}

pub fn flush_tlb_asid(_asid: u16) {
    missing!("TLB flush by PCID")
}

pub fn set_user_root(_root: u64) {
    missing!("user address space switch")
}

pub fn user_root() -> u64 {
    missing!("user address space")
}

/// # Safety
/// `root` must be a complete kernel address space that maps the running code and stack.
pub unsafe fn set_kernel_root(_root: u64) {
    missing!("kernel address space switch")
}
