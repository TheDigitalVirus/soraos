//! Kernel page tables (P2.2): 4-level, built from tables in `.bss`, W^X and NX.
//!
//! Layout (virtual = physical for now; the higher half comes with the process address spaces):
//! - the kernel image on 4 KiB pages by section: `.text` r-x, `.rodata` r--, `.data`/`.bss`
//!   (including the stacks and these tables) rw- NX;
//! - all RAM from 1 MiB up, rw- NX, on 2 MiB pages where it aligns;
//! - the firmware framebuffer, rw- NX uncached;
//! - nothing else: page 0 and everything the firmware left reserved stay unmapped.
//!
//! The tables come from a static pool so they cannot collide with the firmware's own (live)
//! tables while we build ours, and no frame allocator is needed this early. The pool is checked,
//! not trusted: running out is a fatal message, not a silent overwrite.

use core::arch::asm;
use core::sync::atomic::{AtomicU64, AtomicUsize, Ordering::Relaxed};

use sora_platform::Platform;

use crate::cpu::{rdmsr, wrmsr};
use crate::gdt::Racy;
use crate::idt;
use crate::serial::halt;

const P: u64 = 1;
const W: u64 = 1 << 1;
const U: u64 = 1 << 2;
const PWT: u64 = 1 << 3;
const PCD: u64 = 1 << 4;
const PS: u64 = 1 << 7;
const NX: u64 = 1 << 63;
const ADDR: u64 = 0x000f_ffff_ffff_f000;

const PAGE: u64 = 4096;
const HUGE: u64 = 2 << 20;
const POOL_TABLES: usize = 64;

const TEXT: u64 = P;
const RODATA: u64 = P | NX;
const DATA: u64 = P | W | NX;
const MMIO: u64 = P | W | NX | PCD | PWT;

const MSR_EFER: u32 = 0xC000_0080;
const EFER_NXE: u64 = 1 << 11;
const CR0_WP: u64 = 1 << 16;

#[repr(C, align(4096))]
struct Table([u64; 512]);

static POOL: Racy<[Table; POOL_TABLES]> = Racy::new([const { Table([0; 512]) }; POOL_TABLES]);

unsafe extern "C" {
    static __text_start: u8;
    static __text_end: u8;
    static __rodata_start: u8;
    static __rodata_end: u8;
    static __data_start: u8;
    static __kernel_end: u8;
}

fn sym(p: *const u8) -> u64 {
    p as u64
}

/// Section bounds from the linker script (all page aligned).
struct Layout {
    text: (u64, u64),
    rodata: (u64, u64),
    data: (u64, u64),
}

fn layout() -> Layout {
    Layout {
        text: (sym(&raw const __text_start), sym(&raw const __text_end)),
        rodata: (sym(&raw const __rodata_start), sym(&raw const __rodata_end)),
        data: (sym(&raw const __data_start), sym(&raw const __kernel_end)),
    }
}

static ROOT: AtomicU64 = AtomicU64::new(0);
static USED: AtomicUsize = AtomicUsize::new(0);

/// Maps `[phys, phys + len)` (identity, rw- NX, uncached) into the live tables, for device
/// registers. Boot CPU only until the tables get a lock. Never overwrites an existing mapping.
pub fn map_mmio(phys: u64, len: u64) {
    map_live(phys, len, MMIO);
}

/// Maps `[phys, phys + len)` (identity, rw- NX, cached) into the live tables: RAM below 1 MiB the
/// boot path leaves unmapped but a driver needs (the AP trampoline page).
pub fn map_data(phys: u64, len: u64) {
    map_live(phys, len, DATA);
}

/// The physical address of the kernel's top-level table, for CPUs that join later.
pub fn root() -> u64 {
    ROOT.load(Relaxed)
}

/// Switches a secondary CPU (running on the trampoline's temporary tables) to the kernel's
/// tables, with write protection on. NX is already enabled (the trampoline sets EFER.NXE).
pub fn activate_ap() {
    // SAFETY: the kernel tables map the code, stack and data this CPU is using (they are the
    // same ones the boot CPU runs on); WP makes read-only pages binding in ring 0.
    unsafe {
        asm!("mov cr0, {}", in(reg) cr0() | CR0_WP | (1 << 5), options(nostack));
        asm!("mov cr3, {}", in(reg) root(), options(nostack));
    }
}

/// Leaf flags for a user page that holds code: present, user, read-only, executable.
pub const USER_TEXT: u64 = P | U;
/// Leaf flags for a user page that holds data or a stack: read-write, never executable.
pub const USER_DATA: u64 = P | W | U | NX;

/// Maps `[va, va + len)` (user addresses, below the kernel's identity map) to the frames at
/// `[pa, ...)` with `flags` (`USER_TEXT` or `USER_DATA`). Boot CPU only. Never overwrites.
pub fn map_user(va: u64, pa: u64, len: u64, flags: u64) {
    if va >= 1 << 47 || va + len > 1 << 47 {
        fatal("a user mapping outside the lower half");
    }
    let mut b = Builder {
        used: USED.load(Relaxed),
        root: ROOT.load(Relaxed) as *mut Table,
        inter: P | W | U,
    };
    if b.root.is_null() {
        fatal("map_user before init");
    }
    b.map(va, pa, len, flags, false);
    USED.store(b.used, Relaxed);
    for off in (0..len).step_by(PAGE as usize) {
        match translate(b.root as u64, va + off) {
            Some(m) if m.phys == pa + off && m.user => {}
            _ => fatal("a user range could not be mapped"),
        }
    }
}

/// Whether every page of `[va, va + len)` is mapped and reachable from ring 3 (`write`: also
/// writable). What a syscall checks before touching a pointer from user space.
pub fn user_range_ok(va: u64, len: u64, write: bool) -> bool {
    let Some(end) = va.checked_add(len) else {
        return false;
    };
    if end > 1 << 47 {
        return false;
    }
    let mut page = va & !(PAGE - 1);
    while page < end.max(va + 1) {
        match translate(ROOT.load(Relaxed), page) {
            Some(m) if m.user && (!write || m.write) => {}
            _ => return false,
        }
        page += PAGE;
    }
    true
}

fn map_live(phys: u64, len: u64, flags: u64) {
    let start = phys & !(PAGE - 1);
    let end = (phys + len).next_multiple_of(PAGE);
    let mut b = Builder {
        used: USED.load(Relaxed),
        root: ROOT.load(Relaxed) as *mut Table,
        inter: P | W,
    };
    if b.root.is_null() {
        fatal("map_mmio before init");
    }
    b.map(start, start, end - start, flags, false);
    USED.store(b.used, Relaxed);
    // A fresh mapping replaces a not-present entry, which no TLB holds; check it all the same.
    match translate(b.root as u64, start) {
        Some(m) if m.phys == start => {}
        _ => fatal("an MMIO range could not be mapped"),
    }
}

/// The kernel image, `[start, end)`: every section, page aligned.
pub fn kernel_image() -> (u64, u64) {
    let l = layout();
    (l.text.0, l.data.1)
}

fn fatal(msg: &str) -> ! {
    say!("kernel: paging: {}", msg);
    halt()
}

struct Builder {
    used: usize,
    root: *mut Table,
    /// Flags of the intermediate entries this builder creates: `U` for a user mapping.
    inter: u64,
}

impl Builder {
    fn new() -> Self {
        let mut b = Builder {
            used: 0,
            root: core::ptr::null_mut(),
            inter: P | W,
        };
        b.root = b.alloc();
        b
    }

    fn alloc(&mut self) -> *mut Table {
        if self.used == POOL_TABLES {
            fatal("page table pool exhausted");
        }
        // SAFETY: `used` indexes inside the pool; each table is handed out once (the pool is
        // zeroed `.bss`, and `init` runs once on the boot CPU).
        let t = unsafe { (POOL.get() as *mut Table).add(self.used) };
        self.used += 1;
        t
    }

    /// The table below entry `i` of `table`, created when absent.
    fn child(&mut self, table: *mut Table, i: usize) -> *mut Table {
        // SAFETY: `table` is a pool table and `i < 512`.
        let e = unsafe { &mut (*table).0[i] };
        if *e & P == 0 {
            let t = self.alloc();
            // Intermediate entries stay permissive; the leaf carries the real permissions.
            *e = (t as u64) | self.inter;
            return t;
        }
        // A user mapping below an existing kernel-only table would never be reachable.
        if self.inter & U != 0 && *e & U == 0 {
            fatal("a user mapping would share a kernel-only table");
        }
        if *e & PS != 0 {
            fatal("unexpected large page on the way down");
        }
        (*e & ADDR) as *mut Table
    }

    /// Maps `[va, va + len)` to `[pa, ...)` with leaf flags `fl`. Never overwrites an existing
    /// mapping (the more specific mapping goes first). `huge` allows 2 MiB pages.
    fn map(&mut self, mut va: u64, mut pa: u64, len: u64, fl: u64, huge: bool) {
        if !va.is_multiple_of(PAGE) || !pa.is_multiple_of(PAGE) || !len.is_multiple_of(PAGE) {
            fatal("unaligned mapping");
        }
        let end = va + len;
        while va < end {
            let l4 = ((va >> 39) & 511) as usize;
            let l3 = ((va >> 30) & 511) as usize;
            let l2 = ((va >> 21) & 511) as usize;
            let l1 = ((va >> 12) & 511) as usize;
            let pdpt = self.child(self.root, l4);
            let pd = self.child(pdpt, l3);
            // SAFETY: `pd` is a pool table and `l2 < 512`.
            let e = unsafe { &mut (*pd).0[l2] };
            if huge
                && va.is_multiple_of(HUGE)
                && pa.is_multiple_of(HUGE)
                && end - va >= HUGE
                && *e & P == 0
            {
                *e = pa | fl | PS;
                va += HUGE;
                pa += HUGE;
                continue;
            }
            if *e & PS != 0 {
                // Already covered by a large page: skip to its end.
                let step = (HUGE - va % HUGE).min(end - va);
                va += step;
                pa += step;
                continue;
            }
            let pt = self.child(pd, l2);
            // SAFETY: `pt` is a pool table and `l1 < 512`.
            let leaf = unsafe { &mut (*pt).0[l1] };
            if *leaf & P == 0 {
                *leaf = pa | fl;
            }
            va += PAGE;
            pa += PAGE;
        }
    }
}

/// What a walk of the tables says about one address.
#[derive(Clone, Copy, Debug)]
pub struct Mapping {
    pub phys: u64,
    pub write: bool,
    pub exec: bool,
    /// Reachable from ring 3 (the U bit is set at every level).
    pub user: bool,
}

/// Software walk of the tables rooted at `root` (identity-mapped, so tables are read in place).
pub fn translate(root: u64, va: u64) -> Option<Mapping> {
    let mut table = root as *const u64;
    let (mut write, mut nx, mut user) = (true, false, true);
    for level in (0..4u32).rev() {
        let idx = ((va >> (12 + 9 * level)) & 511) as usize;
        // SAFETY: `table` is a page-table page: 512 entries, identity-mapped.
        let e = unsafe { table.add(idx).read_volatile() };
        if e & P == 0 {
            return None;
        }
        write &= e & W != 0;
        nx |= e & NX != 0;
        user &= e & U != 0;
        if level == 0 || (level < 3 && e & PS != 0) {
            let size = 1u64 << (12 + 9 * level);
            return Some(Mapping {
                phys: (e & ADDR & !(size - 1)) | (va & (size - 1)),
                write,
                exec: !nx,
                user,
            });
        }
        table = (e & ADDR) as *const u64;
    }
    None
}

fn cr0() -> u64 {
    let v: u64;
    // SAFETY: reading CR0 has no side effects.
    unsafe { asm!("mov {}, cr0", out(reg) v, options(nomem, nostack, preserves_flags)) };
    v
}

fn rsp() -> u64 {
    let v: u64;
    // SAFETY: reading RSP has no side effects.
    unsafe { asm!("mov {}, rsp", out(reg) v, options(nomem, nostack, preserves_flags)) };
    v
}

/// Builds the kernel's page tables, checks them in software, then switches to them.
pub fn init(platform: &Platform, bootinfo: u64) {
    // NX must exist before an entry carries the bit, or the walk would see a reserved bit.
    // cpuid leaf 0x8000_0001 exists on every x86_64 CPU that reached long mode.
    let nx_ok = core::arch::x86_64::__cpuid(0x8000_0001).edx & (1 << 20) != 0;
    if !nx_ok {
        fatal("this CPU has no NX bit");
    }
    wrmsr(MSR_EFER, rdmsr(MSR_EFER) | EFER_NXE);
    let lay = layout();

    let mut b = Builder::new();
    // The kernel image first, on 4 KiB pages: the RAM pass below must not cover it with a
    // writable 2 MiB page.
    for (r, fl) in [(lay.text, TEXT), (lay.rodata, RODATA), (lay.data, DATA)] {
        b.map(r.0, r.0, r.1 - r.0, fl, false);
    }
    for r in platform.ram.iter() {
        // Page 0 and the legacy first MiB stay unmapped (null dereferences fault).
        let start = r.base.max(1 << 20).next_multiple_of(PAGE);
        let end = r.end() & !(PAGE - 1);
        if end > start {
            b.map(start, start, end - start, DATA, true);
        }
    }
    if let Some(fb) = &platform.framebuffer {
        let start = fb.range.base & !(PAGE - 1);
        let end = fb.range.end().next_multiple_of(PAGE);
        b.map(start, start, end - start, MMIO, true);
    }

    let root = b.root as u64;
    // Check before switching: a hole here would be a triple fault with no message.
    let mut checks: [(&str, u64, bool, bool); 5] = [
        ("kernel entry", init as *const () as u64, false, true),
        ("kernel stack", rsp(), true, false),
        ("BootInfo", bootinfo, true, false),
        (".rodata", lay.rodata.0, false, false),
        (".data", lay.data.0, true, false),
    ];
    for (name, va, write, exec) in checks.iter_mut() {
        match translate(root, *va) {
            Some(m) if m.phys == *va && m.write == *write && m.exec == *exec => {}
            other => {
                say!("kernel: paging: {} at {:#x} maps to {:?}", name, va, other);
                halt()
            }
        }
    }
    if translate(root, 0).is_some() {
        fatal("page 0 is mapped");
    }

    // SAFETY: every address the kernel is using (code, stack, BootInfo, tables) was just checked
    // to be identity-mapped with the right permissions; WP makes read-only pages binding in ring 0.
    unsafe {
        asm!("mov cr0, {}", in(reg) cr0() | CR0_WP, options(nostack));
        asm!("mov cr3, {}", in(reg) root, options(nostack));
    }
    ROOT.store(root, Relaxed);
    USED.store(b.used, Relaxed);
    say!(
        "kernel: paging on: cr3 {:#x}, {} of {} tables, nx+wp, text r-x rodata r-- data rw-nx",
        root,
        b.used,
        POOL_TABLES
    );
}

/// Faults on purpose at every protection boundary and checks the error code and CR2.
pub fn selftest(platform: &Platform) {
    use core::arch::asm;
    let lay = layout();
    let (text, rodata, data) = (lay.text.0 + 0x10, lay.rodata.0, lay.data.0);

    // A supervisor write to a present page (P|W) is error 0x3; a fetch from NX (P|I) is 0x11;
    // touching an unmapped page is 0 for a read and 2 for a write.
    macro_rules! check {
        ($name:expr, $error:expr, $addr:expr) => {{
            if idt::LAST_ERROR.load(Relaxed) != $error || idt::LAST_CR2.load(Relaxed) != $addr {
                say!(
                    "kernel: paging test {} FAILED: error {:#x} cr2 {:#x}",
                    $name,
                    idt::LAST_ERROR.load(Relaxed),
                    idt::LAST_CR2.load(Relaxed)
                );
                halt()
            }
        }};
    }
    macro_rules! store {
        ($name:expr, $addr:expr, $error:expr) => {{
            provoke!("paging test", $name, 14, 2, {
                // SAFETY: the 2-byte store faults on purpose; the handler skips it.
                unsafe { asm!("mov [rdx], al", in("rdx") $addr, in("al") 0u8) }
            });
            check!($name, $error, $addr);
        }};
    }
    macro_rules! fetch {
        ($name:expr, $addr:expr) => {{
            provoke!("paging test", $name, 14, 0, {
                // SAFETY: the jump faults at its target (NX), before any byte there runs; the
                // handler resumes at the label, with every register as it was.
                unsafe {
                    asm!(
                        "lea {t}, [rip + 2f]",
                        "mov qword ptr [rip + {resume}], {t}",
                        "jmp {target}",
                        "2:",
                        t = out(reg) _,
                        target = in(reg) $addr,
                        resume = sym idt::RESUME,
                    )
                }
            });
            check!($name, 0x11, $addr);
            if idt::LAST_RIP.load(Relaxed) != $addr {
                say!("kernel: paging test {} FAILED: rip {:#x}", $name, idt::LAST_RIP.load(Relaxed));
                halt()
            }
        }};
    }

    store!("write .text", text, 0x3);
    store!("write .rodata", rodata, 0x3);
    fetch!("exec .data", data);
    let local = 0u8;
    fetch!("exec stack", &local as *const u8 as u64);
    provoke!("paging test", "read null page", 14, 2, {
        // SAFETY: faults on purpose (page 0 is unmapped); the handler skips the 2-byte load.
        unsafe { asm!("mov al, [rdx]", in("rdx") 0u64, out("al") _) }
    });
    check!("read null page", 0x0, 0);
    store!("write null page", 0x10u64, 0x2);

    if let Some(fb) = &platform.framebuffer {
        paint(fb);
    }
    say!("kernel: paging ok: write .text/.rodata, exec .data/stack and the null page all fault");
}

/// Night-blue fill through the uncached mapping: proves the MMIO mapping works end to end.
fn paint(fb: &sora_platform::Framebuffer) {
    // UEFI formats 0 (RGB) and 1 (BGR), 32 bits per pixel; anything else is left alone.
    let (r, g, b) = (0x0b_u32, 0x10_u32, 0x26_u32);
    let px = match fb.format {
        0 => (b << 16) | (g << 8) | r,
        1 => (r << 16) | (g << 8) | b,
        _ => return,
    };
    for y in 0..u64::from(fb.height) {
        for x in 0..u64::from(fb.width) {
            let at = fb.range.base + (y * u64::from(fb.stride) + x) * 4;
            if at + 4 > fb.range.end() {
                return;
            }
            // SAFETY: inside the framebuffer range mapped by `init`.
            unsafe { (at as *mut u32).write_volatile(px) };
        }
    }
    say!(
        "kernel: paging test framebuffer: ok ({}x{} painted)",
        fb.width,
        fb.height
    );
}
