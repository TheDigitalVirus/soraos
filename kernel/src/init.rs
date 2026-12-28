//! Boot sequence hook points.
//!
//! `kmain` (main.rs) does the fixed early bring-up on the boot CPU: console, device tree,
//! memory, interrupts, timer, PSCI, scheduler. Everything after that runs on the `init` kernel
//! thread, in the order of [`LATE_INIT`] — add your subsystem there (one line, no other edits
//! to the boot path needed). Stages run in thread context: they may sleep, spawn threads,
//! register IRQs and allocate.

use crate::time::Instant;
use crate::{bootargs, info, test};

pub struct InitStage {
    pub name: &'static str,
    pub run: fn(),
}

/// Ordered late-init stages.
pub static LATE_INIT: &[InitStage] = &[
    InitStage {
        name: "smp",
        run: crate::smp::init,
    },
    InitStage {
        name: "pci",
        run: crate::drivers::pci::init,
    },
    InitStage {
        name: "virtio",
        run: crate::drivers::virtio::init,
    },
    // Early, so that the boot animation covers the probing of the disks and of USB: the
    // virtio-gpu is registered by now, and a firmware framebuffer needs no driver.
    InitStage {
        name: "display",
        run: crate::drivers::display::init,
    },
    InitStage {
        name: "splash",
        run: crate::splash::start,
    },
    InitStage {
        name: "nvme",
        run: crate::drivers::nvme::init,
    },
    InitStage {
        name: "ahci",
        run: crate::drivers::ahci::init,
    },
    // Before `input`: taking a USB controller from the firmware ends its emulation of a PS/2
    // keyboard.
    InitStage {
        name: "usb",
        run: crate::drivers::usb::init,
    },
    InitStage {
        name: "input",
        run: crate::arch::input::init,
    },
    InitStage {
        name: "partitions",
        run: crate::drivers::partition::init,
    },
    InitStage {
        name: "rtc",
        run: crate::drivers::rtc::init,
    },
    InitStage {
        name: "r8168",
        run: crate::drivers::r8168::init,
    },
    InitStage {
        name: "net",
        run: crate::net::init,
    },
    // Only starts a thread, and only on a machine with a PCI sound controller.
    InitStage {
        name: "audio",
        run: crate::drivers::audio::init,
    },
    InitStage {
        name: "proc",
        run: crate::proc::init,
    },
    // After `proc`, which mounts the system image: the chip's firmware is a file of it.
    InitStage {
        name: "mt7601u",
        run: crate::drivers::usb::start_wifi,
    },
];

/// Runs the stages of [`LATE_INIT`] in order, but for those named in `skip`.
pub fn run_stages(skip: &[&str]) {
    for stage in LATE_INIT.iter().filter(|s| !skip.contains(&s.name)) {
        let t = Instant::now();
        (stage.run)();
        crate::debug!(
            "init: stage '{}' done in {} us",
            stage.name,
            t.elapsed().as_micros()
        );
    }
}

/// Body of the `init` kernel thread.
pub fn init_thread_main() {
    finish_boot(&[]);
}

/// The rest of the boot, from the first thread: the stages but those already `done`, then the
/// kernel tests if asked for, then user space.
pub fn finish_boot(done: &[&str]) {
    run_stages(done);
    info!(
        "init: boot complete at {} ms",
        Instant::now().as_nanos() / 1_000_000
    );
    if bootargs::has("test") {
        test::run_all();
    }
    crate::proc::start_init();
}
