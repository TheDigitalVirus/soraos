//! Per-CPU GDT and TSS: flat 64-bit segments, and a TSS with the stack for entries from ring 3
//! (`rsp0`) and two IST stacks, for the double fault and the NMI. The order is fixed by `syscall`/`sysret`: kernel code and data, then user
//! data *before* user code (`sysret` derives SS and CS from one STAR field).

use core::arch::asm;
use core::cell::UnsafeCell;
use core::mem::size_of;

use crate::percpu::MAX_CPUS;

pub const KERNEL_CS: u16 = 0x08;
const KERNEL_DS: u16 = 0x10;
/// Ring 3 selectors (RPL 3).
pub const USER_DS: u16 = 0x18 | 3;
pub const USER_CS: u16 = 0x20 | 3;
const TSS_SEL: u16 = 0x28;
/// IST slot (1-based, as the IDT names it) of the double-fault stack.
pub const IST_DOUBLE_FAULT: u8 = 1;
/// IST slot of the NMI stack. An NMI may arrive where RSP is not the kernel's (`syscall` entry
/// and exit), so it needs a stack of its own.
pub const IST_NMI: u8 = 2;
const IST_STACK_SIZE: usize = 16 * 1024;
const NMI_STACK_SIZE: usize = 8 * 1024;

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
struct Tables {
    gdt: [u64; 7],
    tss: Tss,
    ist: [u8; IST_STACK_SIZE],
    nmi: [u8; NMI_STACK_SIZE],
}

struct PerCpuTables(UnsafeCell<[Tables; MAX_CPUS]>);

// SAFETY: each CPU touches only its own entry.
unsafe impl Sync for PerCpuTables {}

static TABLES: PerCpuTables = PerCpuTables(UnsafeCell::new(
    [const {
        Tables {
            gdt: [0; 7],
            tss: Tss {
                _r0: 0,
                rsp: [0; 3],
                _r1: 0,
                ist: [0; 7],
                _r2: 0,
                _r3: 0,
                iomap_base: size_of::<Tss>() as u16,
            },
            ist: [0; IST_STACK_SIZE],
            nmi: [0; NMI_STACK_SIZE],
        }
    }; MAX_CPUS],
));

#[repr(C, packed)]
struct Pointer {
    limit: u16,
    base: u64,
}

/// `[start, end)` of CPU `index`'s double-fault stack.
#[cfg(feature = "selftest")]
pub fn ist_stack(index: usize) -> (usize, usize) {
    // SAFETY: only the address is taken.
    let start = unsafe { (&raw const (*TABLES.0.get())[index].ist) as usize };
    (start, start + IST_STACK_SIZE)
}

/// The CPU whose NMI stack holds `addr`: the NMI handler learns where it is without the GS base.
pub fn cpu_of_nmi_stack(addr: usize) -> usize {
    (addr - TABLES.0.get() as usize) / size_of::<Tables>()
}

/// The stack CPU `index` takes entries from ring 3 on.
///
/// # Safety
/// The caller runs on CPU `index` with interrupts off, and `top` is the top of the running
/// thread's kernel stack.
pub unsafe fn set_rsp0(index: usize, top: u64) {
    // SAFETY: only this CPU writes its TSS; the field is packed, so it is not referenced.
    unsafe {
        let t = &raw mut (*TABLES.0.get())[index].tss.rsp;
        t.write_unaligned([top, 0, 0]);
    }
}

/// Builds and loads CPU `index`'s GDT and TSS and reloads the segment registers. Once per CPU,
/// interrupts off. It clears the GS base: set the per-CPU pointer afterwards.
pub fn init_cpu(index: usize) {
    // SAFETY: this CPU is the only user of `TABLES[index]`, which lives forever. Fields of the
    // packed TSS are assigned, never referenced. The new descriptors are flat, so reloading the
    // segment registers changes nothing the running code depends on.
    unsafe {
        let t = &mut (*TABLES.0.get())[index];
        t.tss.ist[usize::from(IST_DOUBLE_FAULT) - 1] =
            t.ist.as_ptr() as u64 + IST_STACK_SIZE as u64;
        t.tss.ist[usize::from(IST_NMI) - 1] = t.nmi.as_ptr() as u64 + NMI_STACK_SIZE as u64;
        let tss = (&raw const t.tss) as u64;
        let limit = (size_of::<Tss>() - 1) as u64;
        t.gdt = [
            0,
            0x00af_9a00_0000_ffff, // 64-bit code, DPL 0
            0x00cf_9200_0000_ffff, // data, DPL 0
            0x00cf_f200_0000_ffff, // data, DPL 3
            0x00af_fa00_0000_ffff, // 64-bit code, DPL 3
            (limit & 0xffff)
                | ((tss & 0xff_ffff) << 16)
                | (0x89u64 << 40) // present, available 64-bit TSS
                | (((limit >> 16) & 0xf) << 48)
                | (((tss >> 24) & 0xff) << 56),
            tss >> 32,
        ];
        let p = Pointer {
            limit: (size_of::<[u64; 7]>() - 1) as u16,
            base: t.gdt.as_ptr() as u64,
        };
        asm!("lgdt [{p}]", p = in(reg) &p, options(readonly, nostack));
        // A far return reloads CS; then the data segments.
        asm!(
            "push {cs}",
            "lea {tmp}, [rip + 2f]",
            "push {tmp}",
            "retfq",
            "2:",
            "mov ds, {ds:x}",
            "mov es, {ds:x}",
            "mov ss, {ds:x}",
            "mov fs, {zero:x}",
            "mov gs, {zero:x}",
            cs = in(reg) u64::from(KERNEL_CS),
            ds = in(reg) u64::from(KERNEL_DS),
            zero = in(reg) 0u64,
            tmp = out(reg) _,
        );
        asm!("ltr {s:x}", s = in(reg) TSS_SEL, options(nostack));
    }
}
