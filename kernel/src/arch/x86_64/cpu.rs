//! CPU registers and instructions.

use core::arch::asm;
use core::arch::x86_64::__cpuid;
use core::mem::offset_of;
use core::sync::atomic::{AtomicU64, Ordering};

/// RFLAGS.IF.
const IF: u64 = 1 << 9;

/// What `syscall` keeps per CPU (part of `percpu::PerCpu`, reached through the GS base).
#[repr(C)]
pub struct PerCpuArch {
    /// Top of the running user thread's kernel stack.
    pub kernel_rsp: AtomicU64,
    /// The user's RSP while the entry switches stacks.
    pub user_rsp: AtomicU64,
    /// The block's own address, so [`percpu_ptr`] is one `gs:` load.
    block: AtomicU64,
}

impl PerCpuArch {
    pub const fn new() -> Self {
        Self {
            kernel_rsp: AtomicU64::new(0),
            user_rsp: AtomicU64::new(0),
            block: AtomicU64::new(0),
        }
    }
}

/// What the generic layer calls the data-independent timing control in its log.
pub const DIT_NAME: &str = "DOITM";

/// Not supported yet: always `false`.
pub fn enable_dit(_off: bool) -> bool {
    false
}

pub fn enable_dit_secondary() {}

fn rflags() -> u64 {
    let v: u64;
    // SAFETY: reads the flags through the stack.
    unsafe { asm!("pushfq", "pop {0}", out(reg) v, options(preserves_flags)) };
    v
}

/// Masks IRQs and returns the previous RFLAGS.
#[inline(always)]
pub fn irq_save() -> u64 {
    let f = rflags();
    irq_disable();
    f
}

#[inline(always)]
pub fn irq_restore(saved: u64) {
    if saved & IF != 0 {
        irq_enable();
    }
}

pub fn irq_state_masked(saved: u64) -> bool {
    saved & IF == 0
}

pub fn irqs_enabled() -> bool {
    rflags() & IF != 0
}

#[inline(always)]
pub fn irq_enable() {
    // SAFETY: the kernel runs in ring 0.
    unsafe { asm!("sti", options(nostack)) };
}

#[inline(always)]
pub fn irq_disable() {
    // SAFETY: the kernel runs in ring 0.
    unsafe { asm!("cli", options(nostack)) };
}

/// Waits for an interrupt; may return spuriously. With IRQs masked, `hlt` alone would not
/// wake (unlike `wfi`): they open for the wait, so the interrupt is taken here, and close again.
pub fn wfi() {
    if irqs_enabled() {
        // SAFETY: ring 0.
        unsafe { asm!("hlt", options(nomem, nostack, preserves_flags)) };
    } else {
        // SAFETY: ring 0; `sti` takes effect after `hlt` starts, so nothing slips in between.
        // The handler runs on this stack, so no `nostack`.
        unsafe { asm!("sti", "hlt", "cli") };
    }
}

pub fn halt() -> ! {
    loop {
        // SAFETY: ring 0; stops until an NMI or reset.
        unsafe { asm!("cli", "hlt", options(nomem, nostack)) };
    }
}

/// Initial APIC id of this CPU.
pub fn hardware_random() -> Option<u64> {
    if __cpuid(1).ecx & (1 << 30) == 0 {
        return None;
    }
    // The generator may be momentarily empty: the maker's advice is ten tries.
    for _ in 0..10 {
        let (value, ok): (u64, u8);
        // SAFETY: RDRAND exists (CPUID above); it writes only its operand and the flags.
        unsafe {
            asm!("rdrand {v}", "setc {ok}", v = out(reg) value, ok = out(reg_byte) ok, options(nomem, nostack))
        };
        if ok != 0 {
            return Some(value);
        }
    }
    None
}

pub fn hw_id() -> u64 {
    u64::from(__cpuid(1).ebx >> 24)
}

pub fn normalize_hw_id(id: u64) -> u64 {
    id
}

const IA32_GS_BASE: u32 = 0xc000_0101;

/// Where `PerCpuArch::block` sits in a per-CPU block, for the `gs:` load.
const BLOCK_OFFSET: usize = offset_of!(crate::percpu::PerCpu, arch) + offset_of!(PerCpuArch, block);

/// The per-CPU block, read through the GS segment (`gs:[block]`), never by `rdmsr`.
///
/// VirtualBox on a Windows host with Hyper-V (its NEM engine) once answered `rdmsr
/// IA32_GS_BASE` with 0 right after the PS/2 mouse's interrupt, while the segment base
/// itself was still right (its power-off dump showed it; the panic handler's own read a
/// moment later got it back): the kernel then faulted at address 8 in the IRQ path. A load
/// through the segment does not leave the guest and costs a few cycles where `rdmsr` is a
/// VM exit on every hypervisor, on a path taken by every lock and interrupt.
#[inline(always)]
pub fn percpu_ptr() -> usize {
    let block: usize;
    // SAFETY: in the kernel the GS base is this CPU's block (`set_percpu_ptr`; the entries
    // `swapgs` before any Rust code runs), whose `block` word holds its own address.
    unsafe {
        asm!("mov {0}, gs:[{off}]", out(reg) block, off = const BLOCK_OFFSET,
            options(nostack, readonly, preserves_flags))
    };
    block
}

/// IA32_GS_BASE as the CPU reports it (for the self-test that compares it with [`percpu_ptr`]).
#[cfg(feature = "selftest")]
pub fn gs_base_msr() -> usize {
    let (lo, hi): (u32, u32);
    // SAFETY: reading IA32_GS_BASE has no side effects.
    unsafe {
        asm!("rdmsr", in("ecx") IA32_GS_BASE, out("eax") lo, out("edx") hi,
            options(nomem, nostack, preserves_flags))
    };
    (u64::from(lo) | (u64::from(hi) << 32)) as usize
}

/// Points [`percpu_ptr`] of this CPU at `block`.
///
/// # Safety
/// `block` is this CPU's per-CPU block; loading GS afterwards would lose it.
pub unsafe fn set_percpu_ptr(block: usize) {
    // SAFETY: the caller gives a live, 'static `PerCpu`; its `block` word is an atomic.
    let arch = unsafe { &(*(block as *const crate::percpu::PerCpu)).arch };
    arch.block.store(block as u64, Ordering::Relaxed);
    // SAFETY: writes IA32_GS_BASE, which nothing else in the kernel uses. `wrmsr` of it is
    // serializing, so the store above is seen by the first `gs:` load after it.
    unsafe {
        asm!("wrmsr", in("ecx") IA32_GS_BASE, in("eax") block as u32,
            in("edx") (block >> 32) as u32, options(nostack, preserves_flags))
    };
}

/// Full barrier for memory a device sees.
#[inline(always)]
pub fn io_barrier() {
    // SAFETY: a barrier only.
    unsafe { asm!("mfence", options(nostack, preserves_flags)) };
}

/// TLB shootdowns are completed by their IPIs; a full barrier before a thread migrates.
#[inline(always)]
pub fn dsb_ish() {
    io_barrier();
}

/// Devices snoop the caches: nothing to clean.
pub fn dcache_clean_poc(_addr: usize, _len: usize) {}

/// The instruction cache is coherent with data writes.
pub fn dcache_clean_pou(_addr: usize, _len: usize) {}

pub fn icache_invalidate_all() {}

/// Name of the value `midr` returns, for the boot log.
pub const MODEL_ID_NAME: &str = "CPUID";

/// Family, model and stepping (CPUID leaf 1, EAX).
pub fn midr() -> u64 {
    u64::from(__cpuid(1).eax)
}

/// Whether this is QEMU's TCG, what the gates' time bounds are calibrated for: the hypervisor
/// vendor leaf says `TCGTCGTCGTCG`.
#[cfg(feature = "selftest")]
pub fn is_tcg_gate_model() -> bool {
    let id = __cpuid(0x4000_0000);
    let tcg = u32::from_le_bytes(*b"TCGT");
    id.ebx == tcg
        && id.ecx == u32::from_le_bytes(*b"CGTC")
        && id.edx == u32::from_le_bytes(*b"GTCG")
}

crate::ktest!(
    fn percpu_block_read_through_gs_on_every_cpu() {
        use crate::{percpu, sched};

        fn check() {
            let saved = irq_save();
            let me = percpu::this();
            let expect = core::ptr::from_ref(percpu::get(me.id())) as usize;
            assert_eq!(percpu_ptr(), expect, "gs:[block] is not this CPU's block");
            assert_eq!(
                gs_base_msr(),
                expect,
                "IA32_GS_BASE and gs:[block] disagree"
            );
            irq_restore(saved);
        }

        // Each CPU, pinned; across interrupts and switches (the paths that `swapgs`).
        let cpus: alloc::vec::Vec<usize> = percpu::online_cpus().map(|c| c.id()).collect();
        for cpu in cpus {
            let h = sched::spawn_on(cpu, "gs-block", || {
                for _ in 0..50 {
                    check();
                    sched::yield_now();
                    sched::sleep(core::time::Duration::from_micros(200));
                }
            })
            .expect("spawn on an online CPU");
            assert_eq!(h.join(), 0);
        }

        // QEMU answers `rdmsr` truthfully, so the checks above pass with an `rdmsr` too: what
        // keeps VirtualBox's wrong answer out is that the read is one `gs:` load and nothing
        // else. Its standalone copy must be `mov rax, gs:[BLOCK_OFFSET]; ret`.
        let f: fn() -> usize = percpu_ptr;
        let off = (BLOCK_OFFSET as u32).to_le_bytes();
        let expect = [
            0x65, 0x48, 0x8b, 0x04, 0x25, off[0], off[1], off[2], off[3], 0xc3,
        ];
        // SAFETY: kernel text is mapped readable, and the function is at least as long as
        // the encoding it is compared with (else the bytes differ before reaching its end).
        let code = unsafe { core::slice::from_raw_parts(f as *const u8, expect.len()) };
        assert_eq!(code, expect, "percpu_ptr is not a single gs: load");
    }
);
