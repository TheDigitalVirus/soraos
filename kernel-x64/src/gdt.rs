//! GDT and TSS: flat 64-bit kernel segments and one TSS with the IST stack the double-fault
//! handler runs on. User segments come with the syscall work.

use core::arch::asm;
use core::cell::UnsafeCell;

pub const KERNEL_CS: u16 = 0x08;
pub const KERNEL_DS: u16 = 0x10;
pub const TSS_SEL: u16 = 0x18;
/// IST slot (1-based in the IDT) of the double-fault stack.
pub const IST_DOUBLE_FAULT: u8 = 1;

/// A cell for the boot CPU's tables. Nothing here runs on more than one CPU yet; when SMP
/// arrives each CPU gets its own copy (per-CPU GDT and TSS).
pub struct Racy<T>(UnsafeCell<T>);

// SAFETY: only the boot CPU touches these, before interrupts exist.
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

#[repr(C, align(16))]
pub struct Stack<const N: usize>(pub [u8; N]);

pub const IST_STACK_SIZE: usize = 16 * 1024;
pub static IST_STACK: Racy<Stack<IST_STACK_SIZE>> = Racy::new(Stack([0; IST_STACK_SIZE]));

static TSS: Racy<Tss> = Racy::new(Tss {
    _r0: 0,
    rsp: [0; 3],
    _r1: 0,
    ist: [0; 7],
    _r2: 0,
    _r3: 0,
    iomap_base: core::mem::size_of::<Tss>() as u16,
});
static GDT: Racy<[u64; 5]> = Racy::new([0; 5]);

#[repr(C, packed)]
struct Pointer {
    limit: u16,
    base: u64,
}

/// Address range `[start, end)` of the double-fault stack.
pub fn ist_stack_range() -> (usize, usize) {
    let start = IST_STACK.get() as usize;
    (start, start + IST_STACK_SIZE)
}

/// Builds and loads the GDT and TSS, reloads the segment registers.
pub fn init(kernel_stack_top: usize) {
    let tss = TSS.get() as u64;
    let (_, ist_top) = ist_stack_range();
    // SAFETY: boot CPU, interrupts off; the statics are ours and live forever. Fields of the
    // packed TSS are assigned, never referenced.
    unsafe {
        (*TSS.get()).rsp[0] = kernel_stack_top as u64;
        (*TSS.get()).ist[(IST_DOUBLE_FAULT - 1) as usize] = ist_top as u64;
        let limit = (core::mem::size_of::<Tss>() - 1) as u64;
        let g = &mut *GDT.get();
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
            base: GDT.get() as u64,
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
    }
}
