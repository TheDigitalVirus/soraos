//! A process's user address space: page table + the list of VMO mappings ("regions").
//!
//! * Pages of anonymous VMOs are mapped lazily by [`Vm::fault`] (translation fault -> commit
//!   the VMO page -> map it with the region's protection). Physical VMOs are mapped eagerly.
//! * Ranges picked by the kernel are the lowest free ones from `MMAP_BASE` up (first fit), with
//!   an unmapped [`GUARD`] after (and therefore before) every mapping, so stacks get guard
//!   pages and buffer overruns between mappings fault. Reusing addresses also keeps page
//!   tables compact (tables are freed as soon as unmapping empties them).
//! * W^X: a region is never writable and executable at once.
//!
//! The page table owns no frames: VMOs do. Regions hold `Arc<Vmo>`, so a VMO's pages live
//! while any mapping or handle does.

use alloc::collections::BTreeMap;
use alloc::sync::Arc;

use sora_abi::{limits, vm as prot};

use crate::arch::mmu::{MapError, MapFlags, PAGE_SIZE};
use crate::mm::layout::USER_END;
use crate::mm::{AddressSpace, VirtAddr};
use crate::object::vmo::Vmo;
use crate::object::{Error, KResult};
use crate::sync::SpinLock;

/// Where kernel-chosen mappings start (ELF images live below).
pub const MMAP_BASE: usize = 0x10_0000_0000;
/// What the ABI allows, short of where the architecture's user half ends (x86_64 leaves out
/// its last page: a `syscall` there would return to a non-canonical address).
pub const MMAP_END: usize = if limits::USER_END < USER_END {
    limits::USER_END
} else {
    USER_END
};
/// Unmapped gap kept around kernel-placed mappings.
pub const GUARD: usize = 16 * PAGE_SIZE;
/// Most pages, and most regions, [`Vm::unmap`] takes out under one hold of the lock (interrupts
/// are masked meanwhile). Under TCG a page costs about 0.5 us, and a region about 12 us (its own
/// TLB invalidation): a step stays under 0.3 ms.
pub const UNMAP_STEP_PAGES: usize = 512;
const UNMAP_STEP_REGIONS: usize = 8;

struct Region {
    len: usize,
    vmo: Arc<Vmo>,
    /// Byte offset into the VMO of the region start.
    offset: usize,
    prot: u32,
    /// Protection the mapping handle's rights allow (`vm_protect` upper bound).
    max_prot: u32,
    stack: bool,
    /// Pages of this region currently mapped in the page table.
    resident: usize,
    /// Which mapping made it ([`Inner::maps`] then); the pieces of a split keep it.
    born: u64,
}

impl Region {
    fn new(
        vmo: Arc<Vmo>,
        len: usize,
        offset: usize,
        prot: u32,
        max_prot: u32,
        stack: bool,
    ) -> Self {
        vmo.mapping_added();
        Self {
            len,
            vmo,
            offset,
            prot,
            max_prot,
            stack,
            resident: 0,
            born: 0,
        }
    }
}

/// Every region counts as one user mapping of its VMO (private vs shared memory).
impl Clone for Region {
    fn clone(&self) -> Self {
        self.vmo.mapping_added();
        Self {
            len: self.len,
            vmo: self.vmo.clone(),
            offset: self.offset,
            prot: self.prot,
            max_prot: self.max_prot,
            stack: self.stack,
            resident: self.resident,
            born: self.born,
        }
    }
}

impl Drop for Region {
    fn drop(&mut self) {
        self.vmo.mapping_removed();
    }
}

/// Resident memory of an address space, by kind (bytes).
#[derive(Clone, Copy, Debug, Default)]
pub struct MemStats {
    /// Pages of anonymous memory mapped by this process only.
    pub private: u64,
    /// Pages also mapped elsewhere: shared memory (window buffers), physical VMOs (files of
    /// the system image, the framebuffer).
    pub shared: u64,
    /// `private` plus this process's share of the shared anonymous pages (each split evenly
    /// between its mappings); physical VMOs (not allocated for processes) are left out.
    pub proportional: u64,
}

struct Inner {
    aspace: Option<AddressSpace>,
    regions: BTreeMap<usize, Region>,
    next: usize,
    resident: usize,
    /// Mappings made so far.
    maps: u64,
}

pub struct Vm {
    inner: SpinLock<Inner>,
    user_root: u64,
}

/// Why a user fault could not be resolved.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FaultKind {
    /// No mapping at the address.
    Unmapped,
    /// In the guard gap right below a stack.
    StackOverflow,
    /// The mapping does not allow this access.
    Protection,
    /// Committing the page failed.
    OutOfMemory,
}

impl FaultKind {
    pub fn describe(self) -> &'static str {
        match self {
            FaultKind::Unmapped => "access to unmapped memory",
            FaultKind::StackOverflow => "stack overflow",
            FaultKind::Protection => "protection violation",
            FaultKind::OutOfMemory => "out of memory",
        }
    }
}

fn page_flags(p: u32, vmo: &Vmo) -> MapFlags {
    let mut f = MapFlags::READ | MapFlags::USER;
    if p & prot::WRITE != 0 {
        f = f | MapFlags::WRITE;
    }
    if p & prot::EXEC != 0 {
        f = f | MapFlags::EXEC;
    }
    let extra = vmo.map_flags();
    if extra.contains(MapFlags::UNCACHED) {
        f = f | MapFlags::UNCACHED;
    }
    if extra.contains(MapFlags::DEVICE) {
        f = f | MapFlags::DEVICE;
    }
    f
}

/// Page-table pages of user mappings come out of the pool committed user pages come from, so
/// they keep the kernel's reserve too (without this, many sparse mappings eat all RAM in page
/// tables and the kernel heap then fails).
fn tables_allowed() -> bool {
    crate::mm::frame::stats().free_pages >= crate::object::vmo::RESERVE_PAGES
}

fn check_prot(p: u32) -> KResult<()> {
    if p & !(prot::READ | prot::WRITE | prot::EXEC) != 0 {
        return Err(Error::INVALID);
    }
    if p & prot::WRITE != 0 && p & prot::EXEC != 0 {
        return Err(Error::ACCESS);
    }
    Ok(())
}

impl Inner {
    fn aspace(&mut self) -> KResult<&mut AddressSpace> {
        self.aspace.as_mut().ok_or(Error::BAD_STATE)
    }

    /// Region containing `addr`: (start, region).
    fn find(&self, addr: usize) -> Option<(usize, &Region)> {
        let (&s, r) = self.regions.range(..=addr).next_back()?;
        (addr < s + r.len).then_some((s, r))
    }

    /// Does any region intersect `[lo, hi)`?
    fn overlaps(&self, lo: usize, hi: usize) -> bool {
        match self.regions.range(..hi).next_back() {
            Some((&s, r)) => s + r.len > lo,
            None => false,
        }
    }

    fn pick(&mut self, len: usize) -> KResult<usize> {
        let mut addr = MMAP_BASE;
        let mut wrapped = false;
        loop {
            let end = addr.checked_add(len + GUARD).ok_or(Error::NO_MEMORY)?;
            if end > MMAP_END {
                if wrapped {
                    return Err(Error::NO_MEMORY);
                }
                wrapped = true;
                addr = MMAP_BASE;
                continue;
            }
            // First region ending after our lower guard; skip past it if it intersects.
            match self.regions.range(..end).next_back() {
                Some((&s, r)) if s + r.len + GUARD > addr => {
                    addr = s + r.len + GUARD;
                }
                _ => {
                    self.next = end;
                    return Ok(addr);
                }
            }
        }
    }

    /// Maps every committed page of `r` (at `start`) now; returns how many it mapped, also on
    /// error (the caller adds them to the region's resident count).
    fn map_pages_now(&mut self, start: usize, r: &Region) -> (usize, KResult<()>) {
        if r.prot == 0 {
            return (0, Ok(()));
        }
        let flags = page_flags(r.prot, &r.vmo);
        let pages = r.len / PAGE_SIZE;
        let first = r.offset / PAGE_SIZE;
        let vmo = r.vmo.clone();
        let mut mapped = 0;
        for i in 0..pages {
            let Some(pa) = vmo.page_if_committed(first + i) else {
                continue;
            };
            if !tables_allowed() {
                self.resident += mapped;
                return (mapped, Err(Error::NO_MEMORY));
            }
            let Some(a) = self.aspace.as_mut() else {
                self.resident += mapped;
                return (mapped, Err(Error::BAD_STATE));
            };
            match a.map(VirtAddr::new(start + i * PAGE_SIZE), pa, PAGE_SIZE, flags) {
                Ok(()) => mapped += 1,
                Err(MapError::AlreadyMapped) => {}
                Err(_) => {
                    self.resident += mapped;
                    return (mapped, Err(Error::NO_MEMORY));
                }
            }
        }
        self.resident += mapped;
        (mapped, Ok(()))
    }

    /// Removes page-table entries in `[s, e)`; returns how many pages were mapped there.
    fn unmap_pages(&mut self, s: usize, e: usize) -> usize {
        let mut n = 0;
        if let Some(a) = self.aspace.as_mut() {
            let _ = a.unmap(VirtAddr::new(s), e - s, |_, _| n += 1);
        }
        self.resident -= n;
        n
    }

    /// Takes out what is mapped from `at` up to `end`, up to [`UNMAP_STEP_PAGES`] pages and
    /// [`UNMAP_STEP_REGIONS`] regions (moved to `removed`); returns where it stopped. Mappings
    /// made since `before` ([`Inner::maps`] then) stay.
    fn unmap_step(
        &mut self,
        mut at: usize,
        end: usize,
        before: u64,
        removed: &mut alloc::vec::Vec<Region>,
    ) -> usize {
        let mut pages = UNMAP_STEP_PAGES;
        for _ in 0..UNMAP_STEP_REGIONS {
            if self.find(at).is_none() {
                // Over the hole, to the next region.
                match self.regions.range(at..end).next() {
                    Some((&s, _)) => at = s,
                    None => return end,
                }
            }
            let Some((s, r)) = self.find(at) else {
                return end;
            };
            if r.born >= before {
                at = end.min(s + r.len);
                if at == end {
                    break;
                }
                continue;
            }
            let stop = end.min(s + r.len).min(at + pages * PAGE_SIZE);
            self.split_at(at);
            self.split_at(stop);
            removed.push(self.regions.remove(&at).expect("region"));
            self.unmap_pages(at, stop);
            pages -= (stop - at) / PAGE_SIZE;
            at = stop;
            if at == end || pages == 0 {
                break;
            }
        }
        at
    }

    /// Splits the region containing `at` (if any) so a region boundary falls on `at`.
    fn split_at(&mut self, at: usize) {
        let Some((s, r)) = self.find(at) else { return };
        if s == at {
            return;
        }
        let mut tail = r.clone();
        let head_len = at - s;
        let head_resident = self
            .aspace
            .as_ref()
            .map_or(0, |a| a.count_mapped(VirtAddr::new(s), head_len));
        tail.len -= head_len;
        tail.offset += head_len;
        tail.resident -= head_resident.min(tail.resident);
        let head = self.regions.get_mut(&s).expect("region");
        head.len = head_len;
        head.resident = head_resident;
        self.regions.insert(at, tail);
    }
}

impl Vm {
    pub fn new() -> KResult<Self> {
        let aspace = AddressSpace::new().map_err(|_| Error::NO_MEMORY)?;
        let user_root = aspace.user_root();
        Ok(Self {
            inner: SpinLock::new(Inner {
                aspace: Some(aspace),
                regions: BTreeMap::new(),
                next: MMAP_BASE,
                resident: 0,
                maps: 0,
            }),
            user_root,
        })
    }

    /// TTBR0 value of this address space.
    pub fn user_root(&self) -> u64 {
        self.user_root
    }

    pub fn resident_pages(&self) -> usize {
        self.inner.lock().resident
    }

    /// Resident memory split into private and shared, from the per-region counters (no
    /// page-table walk). An anonymous VMO is private if all its mappings are regions of this
    /// address space (a split mapping is several regions).
    pub fn mem_stats(&self) -> MemStats {
        let g = self.inner.lock();
        let mut m = MemStats::default();
        // (VMO, resident pages, regions here) of the anonymous VMOs mapped more than once.
        let mut multi: alloc::vec::Vec<(*const Vmo, usize, usize, usize)> = alloc::vec::Vec::new();
        for r in g.regions.values() {
            let bytes = (r.resident * PAGE_SIZE) as u64;
            if r.vmo.is_physical() {
                m.shared += bytes;
                continue;
            }
            let n = r.vmo.mappings();
            if n <= 1 {
                m.private += bytes;
                m.proportional += bytes;
            } else if multi.try_reserve(1).is_ok() {
                multi.push((Arc::as_ptr(&r.vmo), r.resident, 1, n));
            } else {
                m.shared += bytes;
            }
        }
        multi.sort_unstable_by_key(|e| e.0);
        let mut i = 0;
        while i < multi.len() {
            let (vmo, mut pages, mut here, n) = multi[i];
            let mut j = i + 1;
            while j < multi.len() && multi[j].0 == vmo {
                pages += multi[j].1;
                here += multi[j].2;
                j += 1;
            }
            let bytes = (pages * PAGE_SIZE) as u64;
            if here >= n {
                m.private += bytes;
                m.proportional += bytes;
            } else {
                m.shared += bytes;
                // Our pages, weighted by the share of the mappings that are ours.
                m.proportional += bytes * here as u64 / n as u64;
            }
            i = j;
        }
        m
    }

    /// Is there a mapping at `addr` (its page resident or not)?
    #[cfg(feature = "selftest")]
    pub fn mapped_at(&self, addr: usize) -> bool {
        self.inner.lock().find(addr).is_some()
    }

    pub fn region_count(&self) -> usize {
        self.inner.lock().regions.len()
    }

    /// Physical address and page attributes currently mapped at `addr` (diagnostics, tests).
    pub fn translate(&self, addr: usize) -> Option<(crate::mm::PhysAddr, MapFlags)> {
        let mut inner = self.inner.lock();
        inner.aspace().ok()?.translate(VirtAddr::new(addr))
    }

    /// Maps `len` bytes of `vmo` from `offset`. `fixed`: exact address, else kernel-picked.
    /// Returns the address.
    #[allow(clippy::too_many_arguments)]
    pub fn map(
        &self,
        vmo: Arc<Vmo>,
        offset: usize,
        len: usize,
        p: u32,
        max_prot: u32,
        fixed: Option<usize>,
        stack: bool,
    ) -> KResult<usize> {
        check_prot(p)?;
        if p & !max_prot != 0 {
            return Err(Error::ACCESS);
        }
        if len == 0 || !offset.is_multiple_of(PAGE_SIZE) {
            return Err(Error::INVALID);
        }
        let len = len
            .checked_next_multiple_of(PAGE_SIZE)
            .ok_or(Error::INVALID)?;
        let vmo_end = offset.checked_add(len).ok_or(Error::OUT_OF_RANGE)?;
        if vmo_end > vmo.size() {
            return Err(Error::OUT_OF_RANGE);
        }
        let mut g = self.inner.lock();
        if g.aspace.is_none() {
            return Err(Error::BAD_STATE);
        }
        if g.regions.len() >= limits::MAPPINGS_PER_PROCESS {
            return Err(Error::LIMIT);
        }
        let start = match fixed {
            Some(a) => {
                let end = a.checked_add(len).ok_or(Error::INVALID)?;
                if !a.is_multiple_of(PAGE_SIZE) || a < limits::USER_MIN || end > MMAP_END {
                    return Err(Error::INVALID);
                }
                if g.overlaps(a, end) {
                    return Err(Error::ALREADY_EXISTS);
                }
                a
            }
            None => g.pick(len)?,
        };
        let mut r = Region::new(vmo, len, offset, p, max_prot, stack);
        if r.vmo.is_physical() {
            let (n, res) = g.map_pages_now(start, &r);
            if let Err(e) = res {
                g.unmap_pages(start, start + len);
                return Err(e);
            }
            r.resident = n;
        }
        r.born = g.maps;
        g.maps += 1;
        g.regions.insert(start, r);
        Ok(start)
    }

    /// Unmaps `[addr, addr+len)`; partial regions are trimmed or split.
    ///
    /// Done in bounded steps with interrupts open in between, so the process's other threads may
    /// see part of the range gone. What they map meanwhile stays, wherever it is: only mappings
    /// made before the first step are taken out.
    pub fn unmap(&self, addr: usize, len: usize) -> KResult<()> {
        self.unmap_with(addr, len, || {})
    }

    /// [`unmap`](Self::unmap), calling `between` after each step but the last, the lock free (the
    /// self-tests act there as another thread would).
    pub(super) fn unmap_with(
        &self,
        addr: usize,
        len: usize,
        mut between: impl FnMut(),
    ) -> KResult<()> {
        if !addr.is_multiple_of(PAGE_SIZE) || len == 0 {
            return Err(Error::INVALID);
        }
        let len = len
            .checked_next_multiple_of(PAGE_SIZE)
            .ok_or(Error::INVALID)?;
        let end = addr.checked_add(len).ok_or(Error::INVALID)?;
        if addr < limits::USER_MIN || end > MMAP_END {
            return Err(Error::INVALID);
        }
        let mut before = None;
        let mut at = addr;
        loop {
            at = self.unmap_some(at, end, &mut before)?;
            if at >= end {
                return Ok(());
            }
            between();
        }
    }

    /// One step of [`unmap`](Self::unmap) over what is left, `[at, end)`; returns where the next
    /// one starts (`end`: done). The first, which can be refused, sets `before`.
    fn unmap_some(&self, at: usize, end: usize, before: &mut Option<u64>) -> KResult<usize> {
        let mut removed = alloc::vec::Vec::with_capacity(UNMAP_STEP_REGIONS);
        let next = {
            let mut g = self.inner.lock();
            if g.aspace.is_none() {
                return Ok(end);
            }
            // A hole strictly inside one region is the only unmap that adds a region; split
            // pieces count against the mapping limit (each region is kernel heap). The first
            // step leaves that region behind: the later ones add none.
            if before.is_none()
                && g.regions.len() >= limits::MAPPINGS_PER_PROCESS
                && g.find(at).is_some_and(|(s, r)| s < at && end < s + r.len)
            {
                return Err(Error::LIMIT);
            }
            let before = *before.get_or_insert(g.maps);
            g.unmap_step(at, end, before, &mut removed)
        };
        // VMO references dropped outside the lock (may free frames).
        drop(removed);
        Ok(next)
    }

    /// Changes the protection of the fully mapped range `[addr, addr+len)`.
    pub fn protect(&self, addr: usize, len: usize, p: u32) -> KResult<()> {
        check_prot(p)?;
        if !addr.is_multiple_of(PAGE_SIZE) || len == 0 {
            return Err(Error::INVALID);
        }
        let len = len
            .checked_next_multiple_of(PAGE_SIZE)
            .ok_or(Error::INVALID)?;
        let end = addr.checked_add(len).ok_or(Error::INVALID)?;
        if addr < limits::USER_MIN || end > MMAP_END {
            return Err(Error::INVALID);
        }
        let mut g = self.inner.lock();
        // Full coverage and rights check before changing anything.
        let mut cur = addr;
        while cur < end {
            let (s, r) = g.find(cur).ok_or(Error::NOT_FOUND)?;
            if p & !r.max_prot != 0 {
                return Err(Error::ACCESS);
            }
            cur = s + r.len;
        }
        let splits = [addr, end]
            .iter()
            .filter(|&&a| g.find(a).is_some_and(|(s, _)| s != a))
            .count();
        if g.regions.len() + splits > limits::MAPPINGS_PER_PROCESS {
            return Err(Error::LIMIT);
        }
        g.split_at(addr);
        g.split_at(end);
        let keys: alloc::vec::Vec<usize> = g.regions.range(addr..end).map(|(&k, _)| k).collect();
        for k in keys {
            let r = {
                let r = g.regions.get_mut(&k).expect("region");
                r.prot = p;
                r.clone()
            };
            if p == 0 {
                g.unmap_pages(k, k + r.len);
                g.regions.get_mut(&k).expect("region").resident = 0;
                continue;
            }
            let flags = page_flags(p, &r.vmo);
            let a = g.aspace()?;
            for i in 0..r.len / PAGE_SIZE {
                let va = VirtAddr::new(k + i * PAGE_SIZE);
                if a.translate(va).is_some() {
                    let _ = a.protect(va, PAGE_SIZE, flags);
                }
            }
            if r.vmo.is_physical() {
                let (n, res) = g.map_pages_now(k, &r);
                g.regions.get_mut(&k).expect("region").resident += n;
                res?;
            }
        }
        Ok(())
    }

    /// Resolves a fault at `addr` by mapping the backing VMO page, if the access is allowed.
    pub fn fault(&self, addr: usize, write: bool, exec: bool) -> Result<(), FaultKind> {
        let mut g = self.inner.lock();
        let Some((start, r)) = g.find(addr) else {
            // Guard gap below a stack?
            let above = g.regions.range(addr..).next();
            if let Some((&s, r)) = above
                && r.stack
                && s - addr <= GUARD
            {
                return Err(FaultKind::StackOverflow);
            }
            return Err(FaultKind::Unmapped);
        };
        let p = r.prot;
        if p == 0 || (write && p & prot::WRITE == 0) || (exec && p & prot::EXEC == 0) {
            return Err(FaultKind::Protection);
        }
        let page_va = addr & !(PAGE_SIZE - 1);
        let idx = (r.offset + (page_va - start)) / PAGE_SIZE;
        let vmo = r.vmo.clone();
        let flags = page_flags(p, &vmo);
        let pa = vmo.page(idx).map_err(|_| FaultKind::OutOfMemory)?;
        if !tables_allowed() {
            return Err(FaultKind::OutOfMemory);
        }
        let a = g.aspace.as_mut().ok_or(FaultKind::Unmapped)?;
        match a.map(VirtAddr::new(page_va), pa, PAGE_SIZE, flags) {
            Ok(()) => {
                g.resident += 1;
                if let Some(r) = g.regions.get_mut(&start) {
                    r.resident += 1;
                }
                Ok(())
            }
            // Another thread resolved the same fault first. If the existing entry does not
            // permit this access the fault was a real protection fault.
            Err(MapError::AlreadyMapped) => match a.translate(VirtAddr::new(page_va)) {
                Some((_, f)) if (!write || f.contains(MapFlags::WRITE)) => Ok(()),
                _ => Err(FaultKind::Protection),
            },
            Err(_) => Err(FaultKind::OutOfMemory),
        }
    }

    /// Drops every mapping and the page table (process teardown). Must not be live in any
    /// CPU's TTBR0.
    pub fn teardown(&self) {
        let (aspace, regions) = {
            let mut g = self.inner.lock();
            g.resident = 0;
            (g.aspace.take(), core::mem::take(&mut g.regions))
        };
        drop(aspace);
        drop(regions);
    }
}

impl Drop for Vm {
    fn drop(&mut self) {
        self.teardown();
    }
}
