//! Boot self-test of the exception path, until the port runs the kernel's test suite: each
//! fault is provoked on purpose, taken, checked and returned from.

use core::arch::asm;
use core::sync::atomic::{AtomicU64, Ordering};

use super::exceptions::TrapFrame;
use super::gdt;
use crate::info;

const NONE: u64 = u64::MAX;
/// The vector being provoked.
static EXPECT: AtomicU64 = AtomicU64::new(NONE);
static ERROR: AtomicU64 = AtomicU64::new(0);
static ADDRESS: AtomicU64 = AtomicU64::new(0);
/// Whether the handler's frame was on the double-fault stack.
static ON_IST: AtomicU64 = AtomicU64::new(0);

/// An address nothing maps: past the 4 GiB of the boot tables.
const UNMAPPED: u64 = 0x2_0000_0000;

/// Called by the exception handler: takes the fault being provoked. The provoking code leaves
/// where to go on in `r11` (and, for the double fault, its stack pointer in `r10`).
pub fn expected(tf: &mut TrapFrame) -> bool {
    if EXPECT
        .compare_exchange(tf.vector, NONE, Ordering::Relaxed, Ordering::Relaxed)
        .is_err()
    {
        return false;
    }
    ERROR.store(tf.error, Ordering::Relaxed);
    ADDRESS.store(tf.cr2, Ordering::Relaxed);
    match tf.vector {
        // A trap: RIP is past the instruction already.
        3 => {}
        8 => {
            let (lo, hi) = gdt::ist_stack(0);
            let frame = core::ptr::from_ref(tf) as usize;
            ON_IST.store(u64::from((lo..hi).contains(&frame)), Ordering::Relaxed);
            tf.rip = tf.r11;
            tf.rsp = tf.r10;
        }
        _ => tf.rip = tf.r11,
    }
    true
}

fn taken(name: &str) {
    assert!(
        EXPECT.load(Ordering::Relaxed) == NONE,
        "exception test {name}: not taken"
    );
    info!(
        "kernel: exception test {name}: ok (error {:#x})",
        ERROR.load(Ordering::Relaxed)
    );
}

pub fn exceptions() {
    let expect = |v: u64| EXPECT.store(v, Ordering::Relaxed);
    expect(3);
    // SAFETY: the handler returns past the trap.
    unsafe { asm!("int3") };
    taken("#BP");

    expect(6);
    // SAFETY: the handler resumes at the label in r11.
    unsafe { asm!("lea r11, [rip + 2f]", "ud2", "2:", out("r11") _) };
    taken("#UD");

    expect(14);
    // SAFETY: as above; the load faults and writes no register.
    unsafe {
        asm!("lea r11, [rip + 2f]", "mov rax, [{a}]", "2:",
            a = in(reg) UNMAPPED, out("r11") _, out("rax") _)
    };
    assert_eq!(ADDRESS.load(Ordering::Relaxed), UNMAPPED, "CR2");
    taken("#PF");

    // A push onto an unmapped stack: the page fault cannot be delivered either, so the CPU
    // raises a double fault, which runs on its IST stack. Iretq brings the stack back.
    expect(8);
    // SAFETY: the handler restores RSP from r10 and resumes at r11; nothing was written.
    unsafe {
        asm!("mov r10, rsp", "lea r11, [rip + 2f]", "mov rsp, {bad}", "push rax", "2:",
            bad = in(reg) UNMAPPED, out("r10") _, out("r11") _)
    };
    assert!(
        ON_IST.load(Ordering::Relaxed) == 1,
        "double fault not on its IST stack"
    );
    taken("#DF");
}
