//! 4-level paging: 4 KiB pages, 48-bit addresses, NX, global kernel mappings.
//!
//! x86_64 has one translation register, CR3, for both halves: every user table carries a copy
//! of the kernel's upper-half PML4 entries. Those entries are all created before the first user
//! table (`new_kernel` and `mm::init`), so what the kernel maps later shows up everywhere. The
//! "empty" user root is therefore the kernel's own table.
//!
//! In user tables every table entry records how many present entries the table it points to
//! holds (bits 61:52, which the walker ignores), so unmapping frees a table as soon as it
//! becomes empty. PCIDs are not used yet, so a CR3 write drops every non-global entry.
//!
//! A CPU's TLB is its own: after removing or changing a mapping, `shootdown` has every other
//! CPU flush before the memory behind it is reused. It interrupts them with an NMI, not an
//! ordinary IPI: callers hold locks with interrupts masked (`kernel_space()`), and a target
//! spinning on one of those would never take a maskable interrupt.

use core::arch::asm;
use core::arch::x86_64::__cpuid;
use core::sync::atomic::{AtomicU32, AtomicU64, Ordering, fence};

use super::layout::{IOREMAP_BASE, KSTACK_BASE, VMAP_BASE};
use crate::mm::addr::{PhysAddr, VirtAddr};
use crate::mm::kpage::{self, Use};
use crate::percpu::{self, MAX_CPUS};

pub use super::super::mapping::{MapError, MapFlags};

pub const PAGE_SIZE: usize = 4096;
const ENTRIES: usize = 512;
/// What one last-level table covers.
const TABLE_SPAN: usize = ENTRIES * PAGE_SIZE;
const SIZE_2M: usize = 2 << 20;
const SIZE_1G: usize = 1 << 30;
/// First PML4 entry of the upper (kernel) half.
const KERNEL_HALF: usize = 256;
const USER_HALF_END: usize = 1 << 47;

const P: u64 = 1;
const W: u64 = 1 << 1;
const U: u64 = 1 << 2;
const PWT: u64 = 1 << 3;
const PCD: u64 = 1 << 4;
/// In a PDPT or PD entry: the entry maps a 1 GiB or 2 MiB page.
const PS: u64 = 1 << 7;
const G: u64 = 1 << 8;
const NX: u64 = 1 << 63;
const ADDR_MASK: u64 = 0x000f_ffff_ffff_f000;
const COUNT_SHIFT: u64 = 52;
const COUNT_MASK: u64 = 0x3ff << COUNT_SHIFT;

/// The page attribute table: the reset value but for entry 2 (`PCD` alone, what
/// `MapFlags::UNCACHED` sets), write-combining instead of `UC-`.
const PAT: u64 = 0x0007_0406_0001_0406;
const MSR_PAT: u32 = 0x277;
const MSR_EFER: u32 = 0xc000_0080;
const EFER_NXE: u64 = 1 << 11;
const CR0_WP: u64 = 1 << 16;
const CR4_PGE: u64 = 1 << 7;

/// Above this many pages a range operation flushes the whole TLB instead of per page.
const TLB_FLUSH_ALL_THRESHOLD: usize = 32;

/// The live kernel table (0 until `set_kernel_root`).
static KERNEL_ROOT: AtomicU64 = AtomicU64::new(0);

/// The CPUs on the kernel tables, one bit per kernel CPU index: the targets of a shootdown.
static TARGETS: AtomicU32 = AtomicU32::new(0);
const _: () = assert!(MAX_CPUS <= 32);
/// Counts shootdowns; `SEEN[cpu]` is the last one `cpu` has flushed for.
static REQUESTED: AtomicU64 = AtomicU64::new(0);
static SEEN: [AtomicU64; MAX_CPUS] = [const { AtomicU64::new(0) }; MAX_CPUS];

/// A 4-level translation table tree.
pub struct PageTable {
    root: PhysAddr,
    asid: u16,
    kernel: bool,
}

#[inline]
fn index(va: usize, level: usize) -> usize {
    (va >> (39 - 9 * level)) & (ENTRIES - 1)
}

#[inline]
fn table_ptr(pa: u64) -> *mut u64 {
    PhysAddr::new((pa & ADDR_MASK) as usize)
        .to_virt()
        .as_mut_ptr::<u64>()
}

#[inline]
fn read_entry(table: u64, idx: usize) -> u64 {
    // SAFETY: `table` is a live translation table page reachable through the direct map and
    // `idx < 512`.
    unsafe { table_ptr(table).add(idx).read_volatile() }
}

#[inline]
fn write_entry(table: u64, idx: usize, val: u64) {
    // SAFETY: as in `read_entry`; single aligned 64-bit store, atomic for the table walker.
    unsafe { table_ptr(table).add(idx).write_volatile(val) }
}

/// Adds `delta` to the live-entry count stored in `parent[idx]`; returns the new count. Only
/// ignored bits change: no TLB maintenance.
#[inline]
fn adjust_count(parent: u64, idx: usize, delta: i64) -> u64 {
    let d = read_entry(parent, idx);
    let c = (((d & COUNT_MASK) >> COUNT_SHIFT) as i64 + delta) as u64;
    debug_assert!(c <= ENTRIES as u64, "page-table entry count out of range");
    write_entry(
        parent,
        idx,
        (d & !COUNT_MASK) | ((c << COUNT_SHIFT) & COUNT_MASK),
    );
    c
}

impl PageTable {
    /// The kernel's table: global mappings, with the windows' top-level entries in place so
    /// that user tables made later see everything mapped in them.
    pub fn new_kernel() -> Result<Self, MapError> {
        let root = kpage::alloc_zeroed(Use::PageTable).ok_or(MapError::NoMemory)?;
        let mut pt = Self {
            root,
            asid: 0,
            kernel: true,
        };
        for window in [IOREMAP_BASE, KSTACK_BASE, VMAP_BASE] {
            pt.walk_create(window, 1)?;
        }
        Ok(pt)
    }

    /// A user table: the kernel half is the live kernel table's, the user half empty.
    pub fn new_user(asid: u16) -> Result<Self, MapError> {
        let kernel = KERNEL_ROOT.load(Ordering::Relaxed);
        assert!(kernel != 0, "user table before the kernel table");
        let root = kpage::alloc_zeroed(Use::PageTable).ok_or(MapError::NoMemory)?;
        for i in KERNEL_HALF..ENTRIES {
            write_entry(root.as_usize() as u64, i, read_entry(kernel, i));
        }
        Ok(Self {
            root,
            asid,
            kernel: false,
        })
    }

    pub fn root(&self) -> PhysAddr {
        self.root
    }

    pub fn asid(&self) -> u16 {
        self.asid
    }

    /// CR3 value for this table (no PCID yet: the ASID stays out).
    pub fn hw_root(&self) -> u64 {
        self.root.as_usize() as u64
    }

    fn leaf_attrs(&self, flags: MapFlags) -> u64 {
        let mut d = P;
        if flags.contains(MapFlags::WRITE) {
            d |= W;
        }
        if flags.contains(MapFlags::DEVICE) {
            d |= PCD | PWT;
        } else if flags.contains(MapFlags::UNCACHED) {
            d |= PCD;
        }
        if !flags.contains(MapFlags::EXEC) || flags.contains(MapFlags::DEVICE) {
            d |= NX;
        }
        if self.kernel {
            d |= G;
        } else if flags.contains(MapFlags::USER) {
            d |= U;
        }
        d
    }

    fn decode_flags(entry: u64) -> MapFlags {
        let mut f = MapFlags::READ;
        if entry & W != 0 {
            f = f | MapFlags::WRITE;
        }
        if entry & U != 0 {
            f = f | MapFlags::USER;
        }
        if entry & NX == 0 {
            f = f | MapFlags::EXEC;
        }
        if entry & (PCD | PWT) == PCD | PWT {
            f = f | MapFlags::DEVICE;
        } else if entry & PCD != 0 {
            f = f | MapFlags::UNCACHED;
        }
        f
    }

    /// Walks to the table at `level` covering `va`, allocating intermediate tables. Returns it
    /// and the entry pointing to it (parent table, index), if it is not the root.
    fn walk_create(
        &mut self,
        va: usize,
        level: usize,
    ) -> Result<(u64, Option<(u64, usize)>), MapError> {
        let mut table = self.root.as_usize() as u64;
        let mut parent = None;
        for l in 0..level {
            let idx = index(va, l);
            let e = read_entry(table, idx);
            let next = if e & P == 0 {
                // A new top-level entry in the live kernel table would be missing from the
                // user tables made before it.
                assert!(
                    l != 0 || !self.kernel || table != KERNEL_ROOT.load(Ordering::Relaxed),
                    "new kernel PML4 entry after boot ({va:#x})"
                );
                let new = kpage::alloc_zeroed(Use::PageTable).ok_or(MapError::NoMemory)?;
                let user = if self.kernel { 0 } else { U };
                write_entry(table, idx, new.as_usize() as u64 | P | W | user);
                if !self.kernel
                    && let Some((p, pi)) = parent
                {
                    adjust_count(p, pi, 1);
                }
                new.as_usize() as u64
            } else if l > 0 && e & PS != 0 {
                return Err(MapError::BlockConflict);
            } else {
                e & ADDR_MASK
            };
            parent = Some((table, idx));
            table = next;
        }
        Ok((table, parent))
    }

    /// After the leaf of `va` at `level` was cleared: drops the count of its table and frees
    /// every table on the path that became empty (unlinked now, pushed on `freed`, an
    /// intrusive list through entry 0 — page-aligned values, so never a present entry; the
    /// frames are released once the TLB no longer caches walks through them).
    fn release_path(&mut self, va: usize, level: usize, freed: &mut u64) {
        let mut tables = [0u64; 4];
        tables[0] = self.root.as_usize() as u64;
        for l in 0..level {
            tables[l + 1] = read_entry(tables[l], index(va, l)) & ADDR_MASK;
        }
        for l in (1..=level).rev() {
            let (p, pi) = (tables[l - 1], index(va, l - 1));
            // The root's entries carry no count of their own: it counts for the table below.
            if adjust_count(p, pi, -1) != 0 {
                return;
            }
            write_entry(p, pi, 0);
            write_entry(tables[l], 0, *freed);
            *freed = tables[l];
        }
    }

    /// The leaf entry for `va`: (table, index, level). On a miss, the size of the unmapped span
    /// that starts at the aligned-down `va`, so range operations skip empty subtrees.
    fn walk_or_hole(&self, va: usize) -> Result<(u64, usize, usize), usize> {
        let mut table = self.root.as_usize() as u64;
        for l in 0..4 {
            let idx = index(va, l);
            let e = read_entry(table, idx);
            if e & P == 0 {
                return Err(PAGE_SIZE << (9 * (3 - l)));
            }
            if l == 3 || (l > 0 && e & PS != 0) {
                return Ok((table, idx, l));
            }
            table = e & ADDR_MASK;
        }
        Err(PAGE_SIZE)
    }

    /// A user table changes only its own half: the upper one is shared with the kernel.
    fn check_half(&self, va: usize, len: usize) -> Result<(), MapError> {
        if !self.kernel && va.checked_add(len).is_none_or(|end| end > USER_HALF_END) {
            return Err(MapError::Misaligned);
        }
        Ok(())
    }

    fn map_one(&mut self, va: usize, pa: usize, level: usize, attrs: u64) -> Result<(), MapError> {
        let (table, parent) = self.walk_create(va, level)?;
        let idx = index(va, level);
        let e = read_entry(table, idx);
        if e & P != 0 {
            return Err(if level < 3 && e & PS == 0 {
                MapError::BlockConflict
            } else {
                MapError::AlreadyMapped
            });
        }
        let kind = if level == 3 { 0 } else { PS };
        write_entry(table, idx, (pa as u64 & ADDR_MASK) | attrs | kind);
        if !self.kernel
            && let Some((p, pi)) = parent
        {
            adjust_count(p, pi, 1);
        }
        Ok(())
    }

    /// Maps `[va, va+len)` to `[pa, pa+len)` with 4 KiB pages. Fails (and rolls back) if any
    /// page is already mapped.
    pub fn map(
        &mut self,
        va: VirtAddr,
        pa: PhysAddr,
        len: usize,
        flags: MapFlags,
    ) -> Result<(), MapError> {
        self.map_inner(va.as_usize(), pa.as_usize(), len, flags, false)
    }

    /// Like [`map`](Self::map) but uses 2 MiB pages (and 1 GiB ones where the CPU has them)
    /// where alignment allows. Those can only be unmapped/protected as a whole.
    pub fn map_huge(
        &mut self,
        va: VirtAddr,
        pa: PhysAddr,
        len: usize,
        flags: MapFlags,
    ) -> Result<(), MapError> {
        self.map_inner(va.as_usize(), pa.as_usize(), len, flags, true)
    }

    fn map_inner(
        &mut self,
        va: usize,
        pa: usize,
        len: usize,
        flags: MapFlags,
        huge: bool,
    ) -> Result<(), MapError> {
        if (va | pa | len) & (PAGE_SIZE - 1) != 0 {
            return Err(MapError::Misaligned);
        }
        self.check_half(va, len)?;
        let attrs = self.leaf_attrs(flags);
        // CPUID 8000_0001h EDX bit 26: 1 GiB pages.
        let gib = huge && __cpuid(0x8000_0001).edx & (1 << 26) != 0;
        let mut off = 0;
        while off < len {
            let (v, p, rem) = (va + off, pa + off, len - off);
            let (level, size) = if gib && (v | p) & (SIZE_1G - 1) == 0 && rem >= SIZE_1G {
                (1, SIZE_1G)
            } else if huge && (v | p) & (SIZE_2M - 1) == 0 && rem >= SIZE_2M {
                (2, SIZE_2M)
            } else {
                (3, PAGE_SIZE)
            };
            if let Err(e) = self.map_one(v, p, level, attrs) {
                if off > 0 {
                    let _ = self.unmap(VirtAddr::new(va), off, |_, _| {});
                }
                return Err(e);
            }
            off += size;
        }
        Ok(())
    }

    /// Unmaps every mapped page in `[va, va+len)`, calling `f(va, pa)` for each removed leaf
    /// (large pages report their base). Unmapped holes are skipped. Flushes the TLB. In user
    /// tables, tables left empty are freed (after the flush).
    pub fn unmap(
        &mut self,
        va: VirtAddr,
        len: usize,
        mut f: impl FnMut(VirtAddr, PhysAddr),
    ) -> Result<(), MapError> {
        let start = va.as_usize();
        if (start | len) & (PAGE_SIZE - 1) != 0 {
            return Err(MapError::Misaligned);
        }
        self.check_half(start, len)?;
        let end = start + len;
        let npages = len / PAGE_SIZE;
        let mut v = start;
        let mut freed = 0u64;
        let mut result = Ok(());
        while v < end {
            match self.walk_or_hole(v) {
                Err(span) => v = (v & !(span - 1)).saturating_add(span),
                Ok((table, idx, level)) => {
                    let size = PAGE_SIZE << (9 * (3 - level));
                    if v & (size - 1) != 0 || v + size > end {
                        result = Err(MapError::BlockConflict);
                        break;
                    }
                    let e = read_entry(table, idx);
                    write_entry(table, idx, 0);
                    if !self.kernel {
                        self.release_path(v, level, &mut freed);
                    }
                    // INVLPG also drops the cached upper levels of the walk.
                    if npages <= TLB_FLUSH_ALL_THRESHOLD {
                        flush_page(v);
                    }
                    f(VirtAddr::new(v), PhysAddr::new((e & ADDR_MASK) as usize));
                    v += size;
                }
            }
        }
        if npages > TLB_FLUSH_ALL_THRESHOLD {
            self.flush_all();
        }
        // Before the caller, or the loop below, frees what was mapped.
        shootdown();
        while freed != 0 {
            let next = read_entry(freed, 0);
            kpage::free(PhysAddr::new(freed as usize), Use::PageTable);
            freed = next;
        }
        result
    }

    /// Changes the attributes of every mapped page in `[va, va+len)`.
    pub fn protect(&mut self, va: VirtAddr, len: usize, flags: MapFlags) -> Result<(), MapError> {
        let start = va.as_usize();
        if (start | len) & (PAGE_SIZE - 1) != 0 {
            return Err(MapError::Misaligned);
        }
        self.check_half(start, len)?;
        let end = start + len;
        let attrs = self.leaf_attrs(flags);
        let npages = len / PAGE_SIZE;
        let mut v = start;
        while v < end {
            let Ok((table, idx, level)) = self.walk_or_hole(v) else {
                return Err(MapError::NotMapped);
            };
            let size = PAGE_SIZE << (9 * (3 - level));
            if v & (size - 1) != 0 || v + size > end {
                return Err(MapError::BlockConflict);
            }
            let e = read_entry(table, idx);
            write_entry(table, idx, (e & (ADDR_MASK | PS)) | attrs);
            if npages <= TLB_FLUSH_ALL_THRESHOLD {
                flush_page(v);
            }
            v += size;
        }
        if npages > TLB_FLUSH_ALL_THRESHOLD {
            self.flush_all();
        }
        shootdown();
        Ok(())
    }

    /// How many pages the last-level table that covers `va` maps (`None`: no such table).
    fn table_count(&self, va: usize) -> Option<usize> {
        let mut table = self.root.as_usize() as u64;
        let mut e = 0;
        for l in 0..3 {
            e = read_entry(table, index(va, l));
            if e & P == 0 || (l > 0 && e & PS != 0) {
                return None;
            }
            table = e & ADDR_MASK;
        }
        Some(((e & COUNT_MASK) >> COUNT_SHIFT) as usize)
    }

    /// Number of 4 KiB pages mapped in `[va, va+len)`. Empty subtrees are skipped whole and, in
    /// user tables, a last-level table inside the range answers with its own count: callers hold
    /// a lock with interrupts masked, however large the range.
    pub fn count_mapped(&self, va: VirtAddr, len: usize) -> usize {
        let (mut v, end) = (va.as_usize(), va.as_usize() + len);
        let mut n = 0;
        while v < end {
            if !self.kernel
                && v & (TABLE_SPAN - 1) == 0
                && end - v >= TABLE_SPAN
                && let Some(mapped) = self.table_count(v)
            {
                n += mapped;
                v += TABLE_SPAN;
                continue;
            }
            match self.walk_or_hole(v) {
                Err(span) => v = (v & !(span - 1)).saturating_add(span),
                Ok((_, _, level)) => {
                    let size = PAGE_SIZE << (9 * (3 - level));
                    let next = (v & !(size - 1)).saturating_add(size).min(end);
                    n += (next - v) / PAGE_SIZE;
                    v = next;
                }
            }
        }
        n
    }

    /// Physical address and attributes `va` maps to.
    pub fn translate(&self, va: VirtAddr) -> Option<(PhysAddr, MapFlags)> {
        let v = va.as_usize();
        let (table, idx, level) = self.walk_or_hole(v).ok()?;
        let e = read_entry(table, idx);
        let size = PAGE_SIZE << (9 * (3 - level));
        let pa = (e & ADDR_MASK) as usize & !(size - 1);
        Some((PhysAddr::new(pa + (v & (size - 1))), Self::decode_flags(e)))
    }

    fn flush_all(&self) {
        if self.kernel {
            flush_tlb_all();
        } else {
            flush_tlb_asid(self.asid);
        }
    }

    /// Frees the table at `level` and those below entries `0..entries` of it.
    fn free_tables(table: u64, level: usize, entries: usize) {
        if level < 3 {
            for i in 0..entries {
                let e = read_entry(table, i);
                if e & P != 0 && (level == 0 || e & PS == 0) {
                    Self::free_tables(e & ADDR_MASK, level + 1, ENTRIES);
                }
            }
        }
        kpage::free(PhysAddr::new((table & ADDR_MASK) as usize), Use::PageTable);
    }
}

impl Drop for PageTable {
    /// Frees the translation tables (not the mapped frames, nor the kernel half a user table
    /// shares). The table must not be live in CR3.
    fn drop(&mut self) {
        let entries = if self.kernel { ENTRIES } else { KERNEL_HALF };
        Self::free_tables(self.root.as_usize() as u64, 0, entries);
    }
}

/// Has every other CPU flush its whole TLB, and waits until they have. The caller has already
/// changed the tables and flushed what it must locally.
fn shootdown() {
    // The tables' stores come before reading who is there: a CPU not seen here flushes after
    // them when it joins (`set_kernel_root`).
    fence(Ordering::SeqCst);
    let saved = super::cpu::irq_save();
    let me = percpu::id();
    let others = TARGETS.load(Ordering::SeqCst) & !(1 << me);
    if others != 0 {
        // This thread may have moved since the caller's local flush.
        flush_tlb_all();
        let request = REQUESTED.fetch_add(1, Ordering::SeqCst) + 1;
        let targets = || (0..MAX_CPUS).filter(move |c| others & (1 << c) != 0);
        targets().for_each(super::irqchip::send_nmi);
        let end = super::timer::counter() + super::timer::frequency();
        for c in targets() {
            while SEEN[c].load(Ordering::Acquire) < request {
                assert!(
                    super::timer::counter() < end,
                    "TLB shootdown: cpu{c} did not answer in 1 s"
                );
                core::hint::spin_loop();
            }
        }
    }
    super::cpu::irq_restore(saved);
}

/// The NMI of [`shootdown`]. Requests that arrive while it runs are served by another NMI, and
/// one merged into a pending NMI is covered because the count is read here.
pub(super) fn shootdown_nmi(cpu: usize) {
    let request = REQUESTED.load(Ordering::SeqCst);
    flush_tlb_all();
    SEEN[cpu].fetch_max(request, Ordering::Release);
}

/// Drops the translation of `va` on this CPU, global or not.
fn flush_page(va: usize) {
    // SAFETY: TLB maintenance only.
    unsafe { asm!("invlpg [{0}]", in(reg) va, options(nostack, preserves_flags)) };
}

fn cr3() -> u64 {
    let v: u64;
    // SAFETY: reading a control register.
    unsafe { asm!("mov {0}, cr3", out(reg) v, options(nomem, nostack, preserves_flags)) };
    v
}

fn cr4() -> u64 {
    let v: u64;
    // SAFETY: reading a control register.
    unsafe { asm!("mov {0}, cr4", out(reg) v, options(nomem, nostack, preserves_flags)) };
    v
}

/// # Safety
/// `v` differs from the current CR4 only in bits that are safe to change.
unsafe fn set_cr4(v: u64) {
    // SAFETY: the caller's contract.
    unsafe { asm!("mov cr4, {0}", in(reg) v, options(nostack, preserves_flags)) };
}

/// Drops every TLB entry of this CPU, global ones included.
fn flush_tlb_all() {
    let v = cr4();
    // SAFETY: toggling CR4.PGE flushes the TLB and changes nothing else.
    unsafe {
        set_cr4(v & !CR4_PGE);
        set_cr4(v);
    }
}

/// PCIDs are 12 bits.
pub fn asid_bits() -> u32 {
    12
}

/// Without PCIDs, reloading CR3 drops all the non-global entries.
pub fn flush_tlb_asid(_asid: u16) {
    // SAFETY: the same table again.
    unsafe { asm!("mov cr3, {0}", in(reg) cr3(), options(nostack, preserves_flags)) };
}

/// The user root that maps nothing: the kernel table itself.
pub fn empty_user_root(kernel_root: u64) -> Option<u64> {
    Some(kernel_root)
}

/// Switches to a user table (or back to the kernel's).
pub fn set_user_root(root: u64) {
    // SAFETY: the caller hands the root of a live table, which maps the kernel half.
    unsafe { asm!("mov cr3, {0}", in(reg) root & ADDR_MASK, options(nostack, preserves_flags)) };
}

pub fn user_root() -> u64 {
    cr3() & ADDR_MASK
}

/// Turns on NX, write protection in ring 0 and global pages, sets the PAT, and loads the kernel
/// table.
///
/// # Safety
/// `root` must be a complete kernel address space that maps the running code and stack.
pub unsafe fn set_kernel_root(root: u64) {
    KERNEL_ROOT.store(root, Ordering::Relaxed);
    // Joins the shootdown targets before the flush below, so none is missed in between.
    TARGETS.fetch_or(1 << percpu::id(), Ordering::SeqCst);
    // SAFETY: the caller guarantees the table; NXE comes first, since the table uses NX, and
    // toggling PGE after the load drops whatever global entries the old tables left.
    unsafe {
        asm!("rdmsr", "or eax, {nxe:e}", "wrmsr",
            nxe = in(reg) EFER_NXE as u32,
            in("ecx") MSR_EFER, out("eax") _, out("edx") _, options(nostack));
        asm!("mov {t}, cr0", "or {t}, {wp}", "mov cr0, {t}",
            t = out(reg) _, wp = in(reg) CR0_WP, options(nostack));
        // Before the reload and the flush below. No mapping uses the entry that changes yet:
        // the loader's and the boot tables map everything through entry 0.
        asm!("wrmsr", in("ecx") MSR_PAT, in("eax") PAT as u32, in("edx") (PAT >> 32) as u32,
            options(nostack));
        asm!("mov cr3, {0}", in(reg) root, options(nostack));
        let v = cr4();
        set_cr4(v & !CR4_PGE);
        set_cr4(v | CR4_PGE);
    }
}
