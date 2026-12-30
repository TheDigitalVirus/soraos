//! SORAOS kernel.
//!
//! Boot path (boot CPU): `arch` entry (asm, then Rust: clock, per-CPU, machine description,
//! early console) -> [`start`]: memory, interrupts, timer, PSCI, scheduler; then the `init` thread runs the ordered late-init
//! stages in [`init::LATE_INIT`] (SMP, drivers, processes...).

#![no_std]
#![no_main]
// Much of the kernel is API surface for subsystems that are not written yet (processes,
// drivers); unused items are expected until they land.
#![allow(dead_code)]

extern crate alloc;

mod arch;
mod bootargs;
mod console;
mod drivers;
mod dtb;
mod fs;
mod init;
mod irq;
mod mm;
mod net;
mod object;
mod panic;
mod percpu;
mod platform;
mod proc;
mod random;
mod sched;
mod smp;
mod splash;
mod sync;
mod syscall;
mod test;
mod time;

use arch::{cpu, power};

/// The architecture-neutral half of the boot CPU's bring-up. The entry point of each
/// architecture (`arch`) calls it with the MMU on (boot page tables), IRQs masked, the early
/// console up and the [`platform`] built.
fn start(
    platform: &'static platform::Platform,
    firmware: &'static arch::Firmware,
    kernel_pa: usize,
) -> ! {
    mm::init(platform, firmware, kernel_pa);
    proc::usercopy::init();
    if cpu::enable_data_independent_timing(bootargs::has("nodit")) {
        info!(
            "cpu: data-independent timing ({}) on for the kernel and user threads",
            cpu::TIMING_CONTROL_NAME
        );
    }
    irq::init(firmware);
    time::timer::init(firmware);
    if !power::init(firmware) {
        warn!("no PSCI node: power off / SMP unavailable");
    }
    info!(
        "cpu0: {} {:#x}, timer {} Hz, PSCI via {}",
        cpu::MODEL_ID_NAME,
        cpu::model_id(),
        time::frequency(),
        power::method_name()
    );

    run_scheduler(init::init_thread_main)
}

/// Turns the boot CPU's flow into its idle thread and runs `first` as the first thread.
fn run_scheduler(first: fn()) -> ! {
    let boot_cpu = percpu::get(0);
    sched::init_cpu(boot_cpu, None);
    percpu::mark_online(boot_cpu);
    sched::start();
    sched::spawn("init", first).expect("cannot spawn init thread");
    info!(
        "sched: scheduler running ({} us after kernel entry)",
        time::now_ns() / 1000
    );
    sched::idle_loop()
}
