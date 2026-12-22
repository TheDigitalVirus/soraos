//! The aarch64 half of the boot CPU's Rust entry: everything that reads the device tree before
//! [`crate::start`] takes over.

use crate::arch::cpu;
use crate::mm::layout::DIRECT_MAP_BASE;
use crate::{bootargs, console, dtb, info, percpu, platform, time};

/// Rust entry point on the boot CPU, MMU on (boot page tables), IRQs masked.
#[unsafe(no_mangle)]
extern "C" fn kmain(dtb_pa: usize, kernel_pa: usize, entry_ticks: u64, entry_el: u64) -> ! {
    time::early_init(entry_ticks);
    percpu::init_slot(0, cpu::hw_id());

    // SAFETY: the boot page tables map the 1 GiB block holding the DTB through the direct map;
    // the blob is reserved from the frame allocator and never modified.
    let fdt = unsafe { dtb::init((DIRECT_MAP_BASE + dtb_pa) as *const u8) };
    console::early_init(fdt.as_ref().ok().copied());
    let fdt = fdt.unwrap_or_else(|e| panic!("invalid device tree at {dtb_pa:#x}: {e:?}"));
    let platform = platform::init(fdt);
    bootargs::init(platform.cmdline());
    if bootargs::has("debug") {
        console::set_max_level(console::Level::Debug);
    }
    info!(
        "vibeOS: entered at EL{}, kernel at {:#x}, DTB at {:#x}, bootargs \"{}\"",
        entry_el,
        kernel_pa,
        dtb_pa,
        bootargs::get()
    );
    // The virtual counter starts near 0 when QEMU starts the VM (TCG and HVF), so raw values
    // are times since power-on; the UEFI loader records when it started.
    if let Some(t) = fdt
        .chosen()
        .and_then(|c| c.prop_u64("vibeos,loader-ticks"))
        .filter(|&t| t <= entry_ticks)
    {
        let ms = |ticks: u64| ticks * 1000 / time::frequency().max(1);
        info!(
            "boot: UEFI firmware {} ms, loader {} ms (kernel entered {} ms after power-on)",
            ms(t),
            ms(entry_ticks - t),
            ms(entry_ticks)
        );
    }

    crate::start(platform, fdt, kernel_pa)
}
