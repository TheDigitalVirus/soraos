//! Boot self-test of the exception path, of `mm` and of the interrupts, until the port runs the kernel's test
//! suite: each fault is provoked on purpose, taken, checked and returned from.

use core::arch::{asm, global_asm};
use core::sync::atomic::{AtomicU64, Ordering};
use core::time::Duration;

use alloc::sync::Arc;
use alloc::vec::Vec;

use super::exceptions::TrapFrame;
use super::layout::{DIRECT_MAP_BASE, KERNEL_LOAD, KERNEL_VBASE};
use super::port::outb;
use super::{cpu, gdt, irqchip, timer};
use crate::drivers::input::{self, DeviceKind};
use crate::drivers::{ahci, block, display, entropy, nvme, pci, usb, virtio};
use crate::dtb::Trigger;
use crate::mm::addr::{PhysAddr, VirtAddr};
use crate::mm::kstack::KernelStack;
use crate::mm::{self, AddressSpace, MapFlags, PAGE_SIZE, frame, vm};
use crate::object::Error;
use crate::object::vmo::Vmo;
use crate::proc::{Process, usercopy};
use crate::time::timer::TimerAction;
use crate::time::{self, Instant};
use crate::{info, irq, percpu, sched};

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
        usercopy::copy_to_user(user.as_usize(), &0xbeef_u64.to_le_bytes()).expect("copy to user");
        assert_eq!(read_frame(pa), 0xbeef, "user mapping");
        // Any other access of the kernel to it faults (present, write).
        if usercopy::pan_enabled() {
            write_faults("user page under SMAP", user.as_usize(), 0x3);
        }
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
    // SAFETY: channel 0 raises only this interrupt. Selecting mode 0 takes the output low,
    // and it rises once when the count runs out.
    unsafe { outb(0x43, 0x30) };
    // Enabled before the count starts: an edge on a masked input is lost, and the host may
    // stall the emulator for longer than the count.
    irq::enable(pit);
    // SAFETY: as above; a count of 1 ms.
    unsafe {
        outb(0x40, 0xa9);
        outb(0x40, 0x04);
    }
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

/// The tests that run in a thread: on one CPU the kernel's test suite, as on aarch64 (its
/// timing bounds are calibrated there); on more, what only SMP can break. Then ring 3.
pub fn threads() {
    let before = mm::free_pages();
    if percpu::online_count() == 1 {
        scheduler();
        ring3();
    } else {
        smp();
        ring3();
        ring3_smp();
    }
    #[cfg(feature = "user-probe")]
    float_probe();
    // The heap may keep what it took; the user processes gave everything back.
    let after = mm::free_pages();
    assert!(after + 1024 >= before, "pages lost: {before} -> {after}");
    info!("kernel: ring3 test: ok ({} cpus)", percpu::online_count());
}

/// Runs `f` on CPU `cpu` and returns what it returns.
fn on_cpu(cpu: usize, f: impl FnOnce() -> u64 + Send + 'static) -> u64 {
    let out = Arc::new(AtomicU64::new(0));
    let o = out.clone();
    sched::spawn_on(cpu, "smp-test", move || o.store(f(), Ordering::Release))
        .expect("spawn_on")
        .join();
    out.load(Ordering::Acquire)
}

/// Reads the word at `va`, which the caller keeps mapped.
fn peek(va: usize) -> u64 {
    // SAFETY: the caller's contract.
    unsafe { (va as *const u64).read_volatile() }
}

/// A kernel page changes frames under CPU `cpu`, which has it in its TLB: it must see the new
/// one. Without the shootdown it goes on reading the old frame.
fn remap_seen_by(cpu: usize, rounds: usize) {
    let va = vm::vmap_reserve(PAGE_SIZE).expect("vmap");
    let frames = [0, 1].map(|i| {
        let pa = frame::alloc_zeroed_frame().expect("frame");
        // SAFETY: a frame this test owns, through the direct map.
        unsafe { pa.to_virt().as_mut_ptr::<u64>().write_volatile(100 + i) };
        pa
    });
    for round in 0..rounds {
        let i = round % 2;
        vm::kernel_space()
            .map(va, frames[i], PAGE_SIZE, MapFlags::RW)
            .expect("map");
        let at = va.as_usize();
        let got = on_cpu(cpu, move || peek(at));
        assert_eq!(got, 100 + i as u64, "stale TLB entry on cpu{cpu}");
        vm::kernel_space()
            .unmap(va, PAGE_SIZE, |_, _| {})
            .expect("unmap");
    }
    frames.iter().for_each(|&pa| frame::free_pages(pa, 1));
}

/// Threads and timers on every CPU, and TLB shootdowns, also from two CPUs at once.
fn smp() {
    let n = percpu::online_count();
    for cpu in 0..n {
        let got = on_cpu(cpu, || {
            sched::sleep(Duration::from_millis(2));
            percpu::id() as u64
        });
        assert_eq!(got, cpu as u64, "pinned thread");
    }
    for cpu in 1..n {
        remap_seen_by(cpu, 20);
    }
    // Both ways at once: each waits for the other with its own interrupts masked.
    let here = sched::spawn_on(0, "shoot-0", || remap_seen_by(1, 100)).expect("spawn_on");
    let there = sched::spawn_on(1, "shoot-1", || remap_seen_by(0, 100)).expect("spawn_on");
    here.join();
    there.join();
    info!("kernel: smp test: ok ({n} cpus: pinned threads, timers, TLB shootdown)");
}

/// The kernel's own tests of the parts that are ported, run by the scheduler.
fn scheduler() {
    const GROUPS: &[&str] = &[
        "object::",
        "proc::",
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
        // Reads the device tree to know what is reserved.
        "test::mm::reserved_memory_never_free",
    ];
    let ran = crate::test::run_groups(GROUPS, SKIP);
    assert!(ran > 0, "no kernel tests selected");
    info!("kernel: scheduler test: ok ({ran} kernel tests)");
}

// ---- drivers ---------------------------------------------------------------------------------

/// The virtio devices the gate gives QEMU (all on PCI) are there, interrupt through MSI-X and
/// answer; then the kernel's driver, network and random tests.
pub fn drivers() {
    let mut functions = 0;
    for d in pci::devices() {
        if virtio::pci::device_type(d).is_none() {
            continue;
        }
        assert!(d.claimed_by().is_some(), "{}: no driver", d.address);
        assert!(d.msix_enabled(), "{}: not on MSI-X", d.address);
        functions += 1;
    }
    for d in pci::devices() {
        // QEMU's AHCI has MSI, and no MSI-X.
        let (on, kind) = match d.class.0 {
            nvme::CLASS => (d.msix_enabled(), "MSI-X"),
            usb::xhci::CLASS => (d.msix_enabled(), "MSI-X"),
            ahci::CLASS => (d.msi_enabled(), "MSI"),
            _ => continue,
        };
        assert!(d.claimed_by().is_some(), "{}: no driver", d.address);
        assert!(on, "{}: not on {kind}", d.address);
    }
    for disk in [
        "vda", "vdb", "nvme0n1", "nvme1n1", "sda", "sdb", "usb0", "usb1",
    ] {
        assert!(block::find(disk).is_some(), "no {disk}");
    }
    assert!(entropy::available(), "no virtio-rng");
    assert!(
        display::get().is_some_and(|d| d.name() == "virtio-gpu"),
        "no virtio-gpu display"
    );
    for kind in [DeviceKind::Keyboard, DeviceKind::Tablet] {
        assert!(
            input::devices().iter().any(|d| d.kind == kind),
            "no {kind:?}"
        );
    }
    // q35 has an i8042, with both devices.
    for (kind, name) in [
        (DeviceKind::Keyboard, "PS/2 keyboard"),
        (DeviceKind::Mouse, "PS/2 wheel mouse"),
    ] {
        let found = input::devices()
            .iter()
            .any(|d| d.kind == kind && d.name == name);
        assert!(found, "no {name}");
    }
    for name in ["QEMU USB Keyboard", "QEMU USB Mouse"] {
        let found = input::devices().iter().any(|d| d.name == name);
        assert!(found, "no {name}");
    }
    // A DHCP lease takes the driver, both queues, their interrupts and the stack.
    let net = crate::net::get().expect("network initialised");
    assert!(net.device().is_some(), "no network device");
    let deadline = Instant::now() + Duration::from_secs(20);
    while net.configured_at() == 0 {
        assert!(Instant::now() < deadline, "no DHCP lease");
        sched::sleep(Duration::from_millis(10));
    }
    let groups = ["drivers::", "net::", "random::", "arch::x86_64::input::"];
    let ran = crate::test::run_groups(&groups, &[]);
    assert!(ran > 0, "no driver tests selected");
    info!("kernel: driver test: ok ({functions} virtio functions on msi-x, {ran} kernel tests)");
}

// ---- ring 3 ---------------------------------------------------------------------------------

// The user programs: position-independent, copied into each test process. `r9` numbers the step,
// and is the exit code if it fails; a fault program that does not fault exits with 99.
global_asm!(
    r#"
.section .rodata
.balign 16
.global ring3_start
ring3_start:

// System calls: results, bad pointers, a lazy page written by the kernel, preserved registers.
.global ring3_syscalls
ring3_syscalls:
    mov rbx, 0x1111
    mov rbp, 0x2222
    mov r12, 0x3333
    mov r13, 0x4444
    mov r14, 0x5555
    mov r15, 0x6666
    mov r9d, 1                  /* nop */
    xor eax, eax
    syscall
    test rax, rax
    jnz 8f
    mov r9d, 2                  /* clock_get */
    mov eax, 2
    syscall
    test rax, rax
    jle 8f
    mov r9d, 3                  /* unknown number */
    mov eax, 9999
    syscall
    cmp rax, -{nosys}
    jne 8f
    mov r9d, 4                  /* debug_write */
    lea rdi, [rip + 90f]
    mov esi, 18
    mov eax, 1
    syscall
    cmp rax, 18
    jne 8f
    mov r9d, 5                  /* a kernel pointer */
    mov rdi, 0xffffffff80000000
    mov esi, 8
    mov eax, 1
    syscall
    cmp rax, -{fault}
    jne 8f
    mov r9d, 6                  /* an unmapped pointer */
    mov edi, 0x30000000
    mov esi, 8
    mov eax, 1
    syscall
    cmp rax, -{fault}
    jne 8f
    mov r9d, 7                  /* channel_create writes to a page not committed yet */
    mov edi, {data}
    mov eax, 30
    syscall
    test rax, rax
    jnz 8f
    mov r9d, 8
    mov edi, dword ptr [{data}]
    mov eax, 3
    syscall
    test rax, rax
    jnz 8f
    mov r9d, 9
    mov edi, dword ptr [{data} + 4]
    mov eax, 3
    syscall
    test rax, rax
    jnz 8f
    mov r9d, 10                 /* and cannot write into read-only text */
    lea rdi, [rip + ring3_start]
    mov eax, 30
    syscall
    cmp rax, -{fault}
    jne 8f
    mov r9d, 11                 /* futex_wait on another value: a user load */
    mov edi, {data} + 8
    mov esi, 1
    xor edx, edx
    mov eax, 40
    syscall
    cmp rax, -{should_wait}
    jne 8f
    mov r9d, 12                 /* every register but rax, rcx, r11 came back */
    cmp rdi, {data} + 8
    jne 8f
    cmp rsi, 1
    jne 8f
    mov eax, 15                 /* yield */
    syscall
    cmp rbx, 0x1111
    jne 8f
    cmp rbp, 0x2222
    jne 8f
    cmp r12, 0x3333
    jne 8f
    cmp r13, 0x4444
    jne 8f
    cmp r14, 0x5555
    jne 8f
    cmp r15, 0x6666
    jne 8f
    mov r9d, 42                 /* success */
8:  mov rdi, r9
    mov eax, 11                 /* process_exit */
    syscall
    ud2
90: .ascii "ring3: hello      " /* 18 bytes, the last a space */

// The FPU state is the thread's: rdi stays in xmm0 and xmm15 across yields to another thread.
.global ring3_fpu
ring3_fpu:
    movq xmm0, rdi
    movq xmm15, rdi
    mov r8d, 200
1:  mov r9d, 1
    mov eax, 15
    syscall
    movq rax, xmm0
    cmp rax, rdi
    jne 8b
    mov r9d, 2
    movq rax, xmm15
    cmp rax, rdi
    jne 8b
    dec r8d
    jnz 1b
    mov r9d, 0
    jmp 8b

// Never enters the kernel on its own: interrupts and the kill do it.
.global ring3_spin
ring3_spin:
    inc qword ptr [{data}]
    jmp ring3_spin

// System calls back to back, for NMIs to land in the entry and the exit.
.global ring3_storm
ring3_storm:
    xor eax, eax
    syscall
    inc qword ptr [{data}]
    jmp ring3_storm

// Reads a page until the kernel unmaps it under its feet.
.global ring3_read
ring3_read:
    mov rax, qword ptr [{data}]
    inc qword ptr [{data} + 8]
    jmp ring3_read

.global ring3_kread
ring3_kread:
    mov rax, 0xffffffff80000000
    mov al, [rax]
    jmp 9f
.global ring3_wtext
ring3_wtext:
    lea rax, [rip + ring3_start]
    mov byte ptr [rax], 0
    jmp 9f
.global ring3_xstack
ring3_xstack:
    mov word ptr [rsp - 16], 0x0b0f     /* ud2, were it executable */
    lea rax, [rsp - 16]
    jmp rax
.global ring3_cli
ring3_cli:
    cli
    jmp 9f
.global ring3_hlt
ring3_hlt:
    hlt
    jmp 9f
.global ring3_int3
ring3_int3:
    int3
    jmp 9f
.global ring3_rdtsc
ring3_rdtsc:
    rdtsc
    jmp 9f
.global ring3_swapgs
ring3_swapgs:
    swapgs
    jmp 9f
.global ring3_wrgsbase
ring3_wrgsbase:
    xor eax, eax
    .byte 0xf3, 0x48, 0x0f, 0xae, 0xd8  /* wrgsbase rax */
    jmp 9f
.global ring3_ud2
ring3_ud2:
    ud2
9:  mov r9d, 99
    jmp 8b
.global ring3_end
ring3_end:
.text
"#,
    data = const DATA,
    nosys = const sora_abi::err::NOSYS,
    fault = const sora_abi::err::FAULT,
    should_wait = const sora_abi::err::SHOULD_WAIT,
);

unsafe extern "C" {
    static ring3_start: u8;
    static ring3_end: u8;
    static ring3_syscalls: u8;
    static ring3_fpu: u8;
    static ring3_spin: u8;
    static ring3_storm: u8;
    static ring3_read: u8;
    static ring3_kread: u8;
    static ring3_wtext: u8;
    static ring3_xstack: u8;
    static ring3_cli: u8;
    static ring3_hlt: u8;
    static ring3_int3: u8;
    static ring3_rdtsc: u8;
    static ring3_swapgs: u8;
    static ring3_wrgsbase: u8;
    static ring3_ud2: u8;
}

const CODE: usize = 0x40_0000;
const DATA: usize = 0x50_0000;
const STACK: usize = 0x60_0000;
const STACK_LEN: usize = 4 * PAGE_SIZE;
/// The last page a process can map: the lower half's last one is left out.
const LAST_PAGE: usize = (1 << 47) - 2 * PAGE_SIZE;

/// Where the program at `label` is in a test process.
fn user_address(label: *const u8) -> u64 {
    (CODE + (label as usize - &raw const ring3_start as usize)) as u64
}

fn map(p: &Process, at: usize, len: usize, prot: u32, contents: &[u8]) -> Arc<Vmo> {
    let vmo = Vmo::new_anon(len).expect("vmo");
    if !contents.is_empty() {
        vmo.write(0, contents).expect("vmo write");
    }
    p.vm.map(vmo.clone(), 0, len, prot, prot, Some(at), false)
        .expect("user map");
    vmo
}

/// A test process and the memory behind its data page.
struct UserProcess {
    process: Arc<Process>,
    data: Arc<Vmo>,
}

impl core::ops::Deref for UserProcess {
    type Target = Arc<Process>;

    fn deref(&self) -> &Arc<Process> {
        &self.process
    }
}

/// A process with the programs, a data page and a stack, all committed on first touch.
fn process(name: &str) -> UserProcess {
    use sora_abi::vm::{EXEC, READ, WRITE};
    let p = Process::new(
        name.as_bytes(),
        0,
        alloc::sync::Arc::new(crate::proc::Cred::ROOT),
    )
    .expect("process");
    let len = &raw const ring3_end as usize - &raw const ring3_start as usize;
    assert!(len <= PAGE_SIZE, "the programs do not fit in a page");
    // SAFETY: the assembly above, in `.rodata`.
    let code = unsafe { core::slice::from_raw_parts(&raw const ring3_start, len) };
    map(&p, CODE, PAGE_SIZE, READ | EXEC, code);
    let data = map(&p, DATA, PAGE_SIZE, READ | WRITE, &[]);
    map(&p, STACK, STACK_LEN, READ | WRITE, &[]);
    UserProcess { process: p, data }
}

/// Starts a thread of a new process at `entry`.
fn start(name: &str, entry: u64, arg: u64, cpu: Option<usize>) -> UserProcess {
    let p = process(name);
    p.create_thread(entry, (STACK + STACK_LEN) as u64, arg, cpu)
        .expect("user thread");
    p
}

/// Waits for the process to end and returns its exit code.
fn exit_of(p: &Process) -> i64 {
    let end = Instant::now() + Duration::from_secs(10);
    while !p.is_terminated() {
        assert!(Instant::now() < end, "{}: still running", p.name());
        sched::sleep(Duration::from_millis(1));
    }
    p.exit_code().expect("exit code")
}

/// The word at `DATA + offset` of a test process.
fn data_of(p: &UserProcess, offset: usize) -> u64 {
    let mut word = [0; 8];
    p.data.read(offset, &mut word).expect("vmo read");
    u64::from_le_bytes(word)
}

/// Waits until the program counts at `DATA + offset`: it is running in ring 3.
fn counting(p: &UserProcess, offset: usize, past: u64) {
    let end = Instant::now() + Duration::from_secs(10);
    while data_of(p, offset) <= past {
        assert!(Instant::now() < end, "{}: not counting", p.name());
        assert!(!p.is_terminated(), "{}: died", p.name());
        sched::sleep(Duration::from_millis(1));
    }
}

/// `fpcheck`, built by xtask for `x86_64-unknown-sora` (ADR-047): a program the compiler made,
/// with hardware floating point, through the ELF loader.
#[cfg(feature = "user-probe")]
fn float_probe() {
    use crate::proc::elf;
    use sora_abi::vm::{READ, WRITE};

    static PROBE: &[u8] = include_bytes!(env!("SORA_USER_PROBE"));
    const PROBE_STACK: usize = 16 * PAGE_SIZE;

    let p = Process::new(
        b"fpcheck",
        0,
        alloc::sync::Arc::new(crate::proc::Cred::ROOT),
    )
    .expect("process");
    let read = |offset: usize, buf: &mut [u8]| {
        let part = PROBE
            .get(offset..offset + buf.len())
            .ok_or(Error::BAD_ELF)?;
        buf.copy_from_slice(part);
        Ok(())
    };
    let image = elf::Image {
        data: &read,
        size: PROBE.len(),
        vmo: None,
    };
    // Above the program, which the linker puts at the start of the user window.
    let entry = elf::load(&p.vm, &image).expect("fpcheck: load");
    map(&p, STACK, PROBE_STACK, READ | WRITE, &[]);
    p.create_thread(entry as u64, (STACK + PROBE_STACK) as u64, 0, None)
        .expect("user thread");
    assert_eq!(exit_of(&p), 0, "fpcheck");
    info!("kernel: float test: ok (fpcheck, built for x86_64-unknown-sora)");
}

/// User threads on the generic process layer, pinned to no CPU.
fn ring3() {
    let program = |label: *const u8| user_address(label);

    let p = start("syscalls", program(&raw const ring3_syscalls), 0, None);
    assert_eq!(exit_of(&p), 42, "syscalls: failed step");

    // Two threads of the same CPU taking turns: their FPU registers must not mix.
    let a = start(
        "fpu-a",
        program(&raw const ring3_fpu),
        0x1111_2222_3333_4444,
        Some(0),
    );
    let b = start(
        "fpu-b",
        program(&raw const ring3_fpu),
        0x5555_6666_7777_8888,
        Some(0),
    );
    assert_eq!((exit_of(&a), exit_of(&b)), (0, 0), "fpu");

    // The timer preempts ring 3, and a kill reaches a thread that makes no system calls.
    let p = start("spin", program(&raw const ring3_spin), 0, Some(0));
    counting(&p, 0, 0);
    let seen = data_of(&p, 0);
    counting(&p, 0, seen);
    p.kill(sora_abi::EXIT_KILLED);
    assert_eq!(exit_of(&p), sora_abi::EXIT_KILLED, "kill");

    for (name, prog) in [
        ("kernel-read", &raw const ring3_kread),
        ("text-write", &raw const ring3_wtext),
        ("stack-exec", &raw const ring3_xstack),
        ("cli", &raw const ring3_cli),
        ("hlt", &raw const ring3_hlt),
        ("int3", &raw const ring3_int3),
        ("rdtsc", &raw const ring3_rdtsc),
        ("swapgs", &raw const ring3_swapgs),
        ("wrgsbase", &raw const ring3_wrgsbase),
        ("ud2", &raw const ring3_ud2),
    ] {
        let p = start(name, program(prog), 0, None);
        assert_eq!(exit_of(&p), sora_abi::EXIT_FAULT, "{name}: did not fault");
    }

    // An entry point that is not canonical faults in ring 3, not on the kernel's way out. And a
    // `syscall` cannot make a return address like that: the last page cannot be mapped, so the
    // one at the end of the page before returns to a canonical address (and faults there).
    let p = start("non-canonical", 1 << 47, 0, None);
    assert_eq!(exit_of(&p), sora_abi::EXIT_FAULT, "non-canonical entry");
    let p = process("last-syscall");
    let beyond = p.vm.map(
        Vmo::new_anon(PAGE_SIZE).expect("vmo"),
        0,
        PAGE_SIZE,
        sora_abi::vm::READ,
        sora_abi::vm::READ,
        Some(LAST_PAGE + PAGE_SIZE),
        false,
    );
    assert_eq!(beyond, Err(Error::INVALID), "the last page was mapped");
    let mut page = alloc::vec![0_u8; PAGE_SIZE];
    page[PAGE_SIZE - 2..].copy_from_slice(&[0x0f, 0x05]);
    map(
        &p,
        LAST_PAGE,
        PAGE_SIZE,
        sora_abi::vm::READ | sora_abi::vm::EXEC,
        &page,
    );
    p.create_thread(
        (LAST_PAGE + PAGE_SIZE - 2) as u64,
        (STACK + STACK_LEN) as u64,
        0,
        None,
    )
    .expect("user thread");
    assert_eq!(exit_of(&p), sora_abi::EXIT_FAULT, "syscall at the end");
    info!("kernel: ring3: syscalls, FPU state, preemption, kill and faults ok");
}

/// Ring 3 on every CPU, with TLB shootdowns arriving.
fn ring3_smp() {
    for cpu in 0..percpu::online_count() {
        let p = start(
            "syscalls",
            user_address(&raw const ring3_syscalls),
            0,
            Some(cpu),
        );
        assert_eq!(exit_of(&p), 42, "syscalls on cpu{cpu}: failed step");
    }

    // Kernel unmaps on this CPU, so NMIs on the other wherever it is: ring 3, the `syscall`
    // entry and exit (RSP and GS are the user's there).
    let p = start("storm", user_address(&raw const ring3_storm), 0, Some(1));
    counting(&p, 0, 0);
    let pa = frame::alloc_zeroed_frame().expect("frame");
    let va = vm::vmap_reserve(PAGE_SIZE).expect("vmap");
    for _ in 0..2000 {
        vm::kernel_space()
            .map(va, pa, PAGE_SIZE, MapFlags::RW)
            .expect("map");
        vm::kernel_space()
            .unmap(va, PAGE_SIZE, |_, _| {})
            .expect("unmap");
    }
    frame::free_pages(pa, 1);
    let seen = data_of(&p, 0);
    counting(&p, 0, seen);
    p.kill(sora_abi::EXIT_KILLED);
    assert_eq!(exit_of(&p), sora_abi::EXIT_KILLED, "storm");

    // A user page unmapped while a thread on the other CPU reads it: it must notice.
    let p = start("unmapped", user_address(&raw const ring3_read), 0, Some(1));
    counting(&p, 8, 0);
    p.vm.unmap(DATA, PAGE_SIZE).expect("unmap");
    assert_eq!(exit_of(&p), sora_abi::EXIT_FAULT, "stale user TLB entry");
    info!("kernel: ring3: every cpu, NMIs during system calls, user TLB shootdown ok");
}
