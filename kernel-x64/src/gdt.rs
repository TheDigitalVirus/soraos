//! Per-CPU GDT and TSS: flat 64-bit kernel segments and a TSS with the IST stack the double-fault
//! handler runs on. Each CPU also gets its own kernel stack and a `GS` base pointing at its
//! [`PerCpu`] block, so `index()` is one load. User segments come with the syscall work.

use core::arch::asm;
use core::cell::UnsafeCell;

use crate::cpu::wrmsr;

pub const KERNEL_CS: u16 = 0x08;
pub const KERNEL_DS: u16 = 0x10;
pub const TSS_SEL: u16 = 0x18;
/// IST slot (1-based in the IDT) of the double-fault stack.
pub const IST_DOUBLE_FAULT: u8 = 1;
/// CPUs the kernel has per-CPU state for; more are left parked.
pub const MAX_CPUS: usize = 8;

const MSR_GS_BASE: u32 = 0xc000_0101;

/// A cell for the boot CPU's tables. Each CPU only writes its own entry of per-CPU arrays; the
/// shared ones (IDT, page tables) are built before other CPUs start.
pub struct Racy<T>(UnsafeCell<T>);

// SAFETY: see above; callers uphold the single-writer discipline.
unsafe impl<T> Sync for Racy<T> {}

impl<T> Racy<T> {
    pub const fn new(v: T) -> Self {
        Racy(UnsafeCell::new(v))
    }
    pub fn get(&self) -> *mut T {
        self.0.get()
    }
}

#[repr(C, packed)]
struct Tss {
    _r0: u32,
    rsp: [u64; 3],
    _r1: u64,
    ist: [u64; 7],
    _r2: u64,
    _r3: u16,
    iomap_base: u16,
}

impl Tss {
    const ZERO: Tss = Tss {
        _r0: 0,
        rsp: [0; 3],
        _r1: 0,
        ist: [0; 7],
        _r2: 0,
        _r3: 0,
        iomap_base: core::mem::size_of::<Tss>() as u16,
    };
}

#[repr(C, align(16))]
pub struct Stack<const N: usize>(pub [u8; N]);

pub const IST_STACK_SIZE: usize = 16 * 1024;
/// Kernel stack of each secondary CPU (the boot CPU keeps the linker-provided one).
pub const AP_STACK_SIZE: usize = 64 * 1024;

/// One CPU's descriptor tables and double-fault stack. `index` sits at offset 0: `GS:0`.
#[repr(C, align(64))]
pub struct PerCpu {
    index: u64,
    kernel_stack_top: u64,
    gdt: [u64; 5],
    tss: Tss,
    ist: Stack<IST_STACK_SIZE>,
}

static CPUS: Racy<[PerCpu; MAX_CPUS]> = Racy::new(
    [const {
        PerCpu {
            index: 0,
            kernel_stack_top: 0,
            gdt: [0; 5],
            tss: Tss::ZERO,
            ist: Stack([0; IST_STACK_SIZE]),
        }
    }; MAX_CPUS],
);

static AP_STACKS: Racy<[Stack<AP_STACK_SIZE>; MAX_CPUS]> =
    Racy::new([const { Stack([0; AP_STACK_SIZE]) }; MAX_CPUS]);

unsafe extern "C" {
    static __stack_top: u8;
}

/// Top of CPU `index`'s kernel stack.
pub fn stack_top(index: usize) -> u64 {
    if index == 0 {
        (&raw const __stack_top) as u64
    } else {
        let base = AP_STACKS.get() as u64;
        base + (index as u64 + 1) * AP_STACK_SIZE as u64
    }
}

/// Index of the CPU running this code (0 is the boot CPU). Valid after `init_cpu`.
pub fn index() -> usize {
    let v: u64;
    // SAFETY: GS:0 is the `index` field of this CPU's `PerCpu`, set by `init_cpu`.
    unsafe { asm!("mov {}, gs:[0]", out(reg) v, options(nostack, preserves_flags, readonly)) };
    v as usize
}

fn this() -> &'static PerCpu {
    // SAFETY: `CPUS[index()]` is initialised by `init_cpu` before anything calls this.
    unsafe { &(*CPUS.get())[index()] }
}

/// Address range `[start, end)` of this CPU's double-fault stack.
pub fn ist_stack_range() -> (usize, usize) {
    let start = this().ist.0.as_ptr() as usize;
    (start, start + IST_STACK_SIZE)
}

/// This CPU's kernel stack top.
pub fn kernel_stack_top() -> usize {
    this().kernel_stack_top as usize
}

#[repr(C, packed)]
struct Pointer {
    limit: u16,
    base: u64,
}

/// Builds and loads this CPU's GDT and TSS, reloads the segment registers and points `GS` at its
/// per-CPU block. Runs once on each CPU, interrupts off.
pub fn init_cpu(index: usize) {
    assert!(index < MAX_CPUS);
    // SAFETY: this CPU is the only user of `CPUS[index]`; the statics live forever. Fields of the
    // packed TSS are assigned, never referenced.
    unsafe {
        let cpu = &mut (*CPUS.get())[index];
        cpu.index = index as u64;
        cpu.kernel_stack_top = stack_top(index);
        let ist_top = cpu.ist.0.as_ptr() as u64 + IST_STACK_SIZE as u64;
        let tss = &raw mut cpu.tss as u64;
        cpu.tss.rsp[0] = cpu.kernel_stack_top;
        cpu.tss.ist[(IST_DOUBLE_FAULT - 1) as usize] = ist_top;
        let limit = (core::mem::size_of::<Tss>() - 1) as u64;
        let g = &mut cpu.gdt;
        g[0] = 0;
        g[1] = 0x00af_9a00_0000_ffff; // 64-bit code, DPL 0
        g[2] = 0x00cf_9200_0000_ffff; // data, DPL 0
        g[3] = (limit & 0xffff)
            | ((tss & 0xff_ffff) << 16)
            | (0x89u64 << 40) // present, available 64-bit TSS
            | (((limit >> 16) & 0xf) << 48)
            | (((tss >> 24) & 0xff) << 56);
        g[4] = tss >> 32;
        let p = Pointer {
            limit: (core::mem::size_of::<[u64; 5]>() - 1) as u16,
            base: g.as_ptr() as u64,
        };
        asm!("lgdt [{p}]", p = in(reg) &p, options(readonly, nostack));
        // Far return to reload CS, then the data segments.
        asm!(
            "push {cs}",
            "lea {tmp}, [rip + 2f]",
            "push {tmp}",
            "retfq",
            "2:",
            "mov ds, {ds:x}",
            "mov es, {ds:x}",
            "mov ss, {ds:x}",
            "xor {zero:e}, {zero:e}",
            "mov fs, {zero:x}",
            "mov gs, {zero:x}",
            cs = in(reg) KERNEL_CS as u64,
            ds = in(reg) KERNEL_DS as u64,
            tmp = out(reg) _,
            zero = out(reg) _,
        );
        asm!("ltr {s:x}", s = in(reg) TSS_SEL, options(nomem, nostack));
        // Loading a null selector may or may not clear the base: set it last.
        wrmsr(MSR_GS_BASE, cpu as *const PerCpu as u64);
    }
}
