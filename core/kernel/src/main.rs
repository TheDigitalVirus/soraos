//! SORAOS Core — kernel.
//!
//! Fase C0: boot via bootloader 0.11 (UEFI e BIOS), serial e gates.
//! Baseado em `bootloader/examples/basic` (MIT/Apache-2.0, rust-osdev).

#![no_std]
#![no_main]

mod gate;
mod qemu;
mod serial;

use bootloader_api::config::{BootloaderConfig, Mapping};
use bootloader_api::{BootInfo, entry_point};

/// Configuração pedida ao bootloader: memória física mapeada num offset
/// dinâmico (necessário para o gerenciador de memória da fase C1).
pub static BOOTLOADER_CONFIG: BootloaderConfig = {
    let mut config = BootloaderConfig::new_default();
    config.mappings.physical_memory = Some(Mapping::Dynamic);
    config
};

entry_point!(kernel_main, config = &BOOTLOADER_CONFIG);

fn kernel_main(boot_info: &'static mut BootInfo) -> ! {
    serial::init();
    kprintln!("SORAOS Core v{}", env!("CARGO_PKG_VERSION"));
    gate::pass("BOOT entry");
    gate::pass("SERIAL hello");

    // Informações básicas do boot — base para a fase C1 (memória).
    let usable: u64 = boot_info
        .memory_regions
        .iter()
        .filter(|r| r.kind == bootloader_api::info::MemoryRegionKind::Usable)
        .map(|r| r.end - r.start)
        .sum();
    kprintln!(
        "memória utilizável: {} MiB em {} regiões",
        usable / (1024 * 1024),
        boot_info.memory_regions.len()
    );
    if usable > 0 {
        gate::pass("BOOT memory-map");
    } else {
        gate::fail("BOOT memory-map", "nenhuma região utilizável");
    }

    if boot_info.physical_memory_offset.into_option().is_some() {
        gate::pass("BOOT phys-offset");
    } else {
        gate::fail("BOOT phys-offset", "bootloader não mapeou a memória física");
    }

    match boot_info.framebuffer.as_ref() {
        Some(fb) => {
            let info = fb.info();
            kprintln!(
                "framebuffer: {}x{} {:?}",
                info.width,
                info.height,
                info.pixel_format
            );
        }
        None => kprintln!("framebuffer: ausente"),
    }

    gate::done();
}

#[panic_handler]
fn panic(info: &core::panic::PanicInfo) -> ! {
    kprintln!("PANIC: {info}");
    qemu::exit(qemu::ExitCode::Failed);
}
