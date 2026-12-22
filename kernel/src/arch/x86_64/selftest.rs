//! Boot self-test of the exception path, of `mm` and of the interrupts, until the port runs the kernel's test
//! suite: each fault is provoked on purpose, taken, checked and returned from.

use core::arch::asm;
use core::sync::atomic::{AtomicU64, Ordering};
use core::time::Duration;

use alloc::vec::Vec;

use super::exceptions::TrapFrame;
use super::layout::{DIRECT_MAP_BASE, KERNEL_LOAD, KERNEL_VBASE};
use super::port::outb;
use super::{cpu, gdt, irqchip, timer};
use crate::dtb::Trigger;
use crate::mm::addr::{PhysAddr, VirtAddr};
use crate::mm::kstack::KernelStack;
use crate::mm::{self, AddressSpace, MapFlags, PAGE_SIZE, frame, vm};
use crate::time::timer::TimerAction;
use crate::time::{self, Instant};
use crate::{info, irq};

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

/// Provokes a page fault with `run`, which resumes at the address it leaves in `r11`, and
/// checks its error code and address.
fn fault(what: &str, address: usize, error: u64, run: impl FnOnce()) {
    EXPECT.store(14, Ordering::Relaxed);
    run();
    assert!(EXPECT.load(Ordering::Relaxed) == NONE, "{what}: no fault");
    assert_eq!(
        ADDRESS.load(Ordering::Relaxed),
        address as u64,
        "{what}: CR2"
    );
    assert_eq!(ERROR.load(Ordering::Relaxed), error, "{what}: error code");
}

fn read_faults(what: &str, address: usize) {
    fault(what, address, 0x0, || {
        // SAFETY: the load faults; the handler resumes at the label in r11.
        unsafe {
            asm!("lea r11, [rip + 2f]", "mov al, [{a}]", "2:",
                a = in(reg) address, out("r11") _, out("rax") _)
        };
    });
}

fn write_faults(what: &str, address: usize, error: u64) {
    fault(what, address, error, || {
        // SAFETY: the store faults, so nothing is written; as above.
        unsafe {
            asm!("lea r11, [rip + 2f]", "mov byte ptr [{a}], 0", "2:",
                a = in(reg) address, out("r11") _)
        };
    });
}

fn exec_faults(what: &str, address: usize) {
    // Present (1) and instruction fetch (0x10).
    fault(what, address, 0x11, || {
        // SAFETY: the fetch faults; the handler resumes at r11, where the stack pointer from
        // before the call comes back.
        unsafe {
            asm!("mov r10, rsp", "lea r11, [rip + 2f]", "call {a}", "2:", "mov rsp, r10",
                a = in(reg) address, out("r10") _, out("r11") _)
        };
    });
}

/// A `ret` in `.data`, which must not be executable.
static mut DATA_RET: u8 = 0xc3;
static RODATA_BYTE: u8 = 0x5a;

/// The final tables, the heap and the address spaces.
pub fn memory() {
    // W^X on the image and its alias in the direct map; no identity map left.
    let text = memory as *const () as usize;
    let alias = DIRECT_MAP_BASE + KERNEL_LOAD + (text - KERNEL_VBASE);
    write_faults("text is read-only", text, 0x3);
    write_faults("text alias is read-only", alias, 0x3);
    write_faults(
        "rodata is read-only",
        core::ptr::from_ref(&RODATA_BYTE) as usize,
        0x3,
    );
    exec_faults("data is not executable", &raw const DATA_RET as usize);
    exec_faults("direct map is not executable", alias);
    read_faults("null page", 0);
    read_faults("identity map", KERNEL_LOAD);
    info!("kernel: paging test: ok");

    let before = mm::free_pages();
    {
        let v: Vec<u64> = (0..100_000).collect();
        assert_eq!(v.iter().sum::<u64>(), 100_000 * 99_999 / 2, "heap");
        let stack = KernelStack::new().expect("kernel stack");
        let top = (stack.top() - 8) as *mut u64;
        // SAFETY: inside the mapped stack, which nothing else uses.
        unsafe {
            top.write_volatile(0x1234);
            assert_eq!(top.read_volatile(), 0x1234, "kernel stack");
        }
        read_faults("stack guard", stack.bottom() - 8);
    }

    // A kernel mapping: write through it, read through the direct map, protect, unmap.
    let pa = frame::alloc_zeroed_frame().expect("frame");
    let va = vm::vmap_reserve(PAGE_SIZE).expect("vmap");
    let at = va.as_usize();
    vm::kernel_space()
        .map(va, pa, PAGE_SIZE, MapFlags::RW)
        .expect("map");
    let read_frame = |pa: PhysAddr| {
        // SAFETY: a frame this test owns, through the direct map.
        unsafe { pa.to_virt().as_ptr::<u64>().read_volatile() }
    };
    // SAFETY: just mapped read-write onto the frame.
    unsafe { va.as_mut_ptr::<u64>().write_volatile(0xfeed) };
    assert_eq!(read_frame(pa), 0xfeed, "kernel mapping");
    assert_eq!(vm::virt_to_phys(va), Some(pa), "translate");
    vm::kernel_space()
        .protect(va, PAGE_SIZE, MapFlags::READ)
        .expect("protect");
    write_faults("protected page", at, 0x3);
    vm::kernel_space()
        .unmap(va, PAGE_SIZE, |_, _| {})
        .expect("unmap");
    read_faults("unmapped page", at);

    // A device window: the local APIC's version register.
    let apic = vm::ioremap(0xfee0_0000, PAGE_SIZE).expect("ioremap");
    let version = apic.read32(0x30);
    assert!(version != 0 && version != u32::MAX, "local APIC version");

    // A user address space: its own mapping, the kernel still there, gone with it.
    {
        let user = VirtAddr::new(0x40_0000);
        let mut space = AddressSpace::new().expect("address space");
        space
            .map(user, pa, PAGE_SIZE, MapFlags::RW | MapFlags::USER)
            .expect("user map");
        let (_, flags) = space.translate(user).expect("user translate");
        assert!(flags.contains(MapFlags::USER), "user flag");
        space.activate();
        // SAFETY: mapped read-write just above; SMAP is not on yet.
        unsafe { user.as_mut_ptr::<u64>().write_volatile(0xbeef) };
        assert_eq!(read_frame(pa), 0xbeef, "user mapping");
        vm::activate_kernel_only();
        read_faults("user page outside its space", user.as_usize());
        space.unmap(user, PAGE_SIZE, |_, _| {}).expect("user unmap");
        assert_eq!(space.count_mapped(user, PAGE_SIZE), 0, "count");
    }
    frame::free_pages(pa, 1);
    // The heap may keep what it took; everything else came back.
    let after = mm::free_pages();
    assert!(after + 512 >= before, "pages lost: {before} -> {after}");
    info!("kernel: memory test: ok");
}

static FIRED: AtomicU64 = AtomicU64::new(0);

fn count_timer(_arg: usize) {
    FIRED.fetch_add(1, Ordering::Relaxed);
}

fn count_irq(_intid: u32, _ctx: usize) {
    FIRED.fetch_add(1, Ordering::Relaxed);
}

/// Waits, interrupts on, for the `n`th interrupt counted; panics after a second.
fn wait_fired(what: &str, n: u64) {
    let end = Instant::now() + Duration::from_secs(1);
    cpu::irq_enable();
    while FIRED.load(Ordering::Relaxed) < n {
        assert!(Instant::now() < end, "{what}: no interrupt");
        core::hint::spin_loop();
    }
    cpu::irq_disable();
}

/// Timer, inter-processor, device and software-raised interrupts, through the generic layer.
pub fn interrupts() {
    const PERIOD: Duration = Duration::from_millis(5);
    const TICKS: u64 = 10;
    FIRED.store(0, Ordering::Relaxed);
    let mut min = u64::MAX;
    for n in 1..=TICKS {
        let start = time::now_ns();
        time::timer::add(Instant::now() + PERIOD, TimerAction::Call(count_timer, 0));
        wait_fired("timer", n);
        min = min.min(time::now_ns() - start);
    }
    assert!(min >= PERIOD.as_nanos() as u64, "timer early: {min} ns");
    // And asleep, as the idle loop waits.
    time::timer::add(Instant::now() + PERIOD, TimerAction::Call(count_timer, 0));
    while FIRED.load(Ordering::Relaxed) <= TICKS {
        cpu::wfi();
    }
    assert!(!cpu::irqs_enabled(), "wfi left interrupts on");
    let (hz, mode) = timer::apic_clock();
    info!(
        "kernel: timer test: ok ({TICKS} ticks of 5000 us, min {} us; tsc {} Hz, apic timer {hz} Hz, {mode})",
        min / 1000,
        timer::frequency()
    );

    // An IPI to this CPU.
    const IPI: u32 = 2;
    irq::register(IPI, count_irq, 0).expect("test IPI");
    FIRED.store(0, Ordering::Relaxed);
    irqchip::send_ipi(IPI, 0);
    wait_fired("IPI", 1);
    irq::unregister(IPI);

    // A real device line through the I/O APIC: one shot of PIT channel 0 (ISA IRQ 0).
    let pit = irqchip::isa_intid(0);
    irq::register(pit, count_irq, 0).expect("PIT interrupt");
    irq::set_trigger(pit, Trigger::Edge);
    FIRED.store(0, Ordering::Relaxed);
    // SAFETY: channel 0 raises only this interrupt. Mode 0 holds the output low until the
    // count (1 ms) runs out, so enabling the input now sees one rising edge.
    unsafe {
        outb(0x43, 0x30);
        outb(0x40, 0xa9);
        outb(0x40, 0x04);
    }
    irq::enable(pit);
    wait_fired("PIT", 1);
    irq::unregister(pit);

    // A software-raised device interrupt, on an input nothing uses.
    let spare = irqchip::num_irqs() - 1;
    irq::register(spare, count_irq, 0).expect("spare interrupt");
    FIRED.store(0, Ordering::Relaxed);
    irqchip::set_pending(spare);
    wait_fired("software raise", 1);
    irq::unregister(spare);
    info!("kernel: irq test: ok (IPI, PIT on interrupt {pit}, software raise)");
}

/// The kernel's own tests of the parts that are ported, run by the scheduler.
pub fn scheduler() {
    const GROUPS: &[&str] = &[
        "sched::",
        "test::sched::",
        "test::sync::",
        "test::time::",
        "test::irq::",
        "test::irqoff::",
        "test::mm::",
        "test::heap::",
    ];
    const SKIP: &[&str] = &[
        // Reaches user memory: `arch::usercopy` comes with user mode.
        "test::mm::page_table_user_map_unmap",
        // Reads the device tree to know what is reserved.
        "test::mm::reserved_memory_never_free",
    ];
    let ran = crate::test::run_groups(GROUPS, SKIP);
    assert!(ran > 0, "no kernel tests selected");
    info!("kernel: scheduler test: ok ({ran} kernel tests)");
}
