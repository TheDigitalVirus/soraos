//! SORAOS Core — kernel.
//!
//! Fase atual: C1 (núcleo: GDT/IDT, memória, heap, ACPI, APIC, PS/2, console).
//! Ordem de inicialização documentada em `docs/kernel.md`.

#![no_std]
#![no_main]
#![feature(abi_x86_interrupt)]

extern crate alloc;

mod arch;
mod drivers;
mod gate;
mod mm;
mod qemu;
mod serial;

use alloc::boxed::Box;
use alloc::vec::Vec;

use bootloader_api::config::{BootloaderConfig, Mapping};
use bootloader_api::{BootInfo, entry_point};
use x86_64::VirtAddr;

/// Configuração pedida ao bootloader.
///
/// - Memória física mapeada num offset dinâmico (usado pelo `mm`).
/// - Mapeamentos dinâmicos do bootloader restritos à metade alta, para que a
///   metade baixa fique livre para as regiões fixas do kernel (heap, MMIO).
pub static BOOTLOADER_CONFIG: BootloaderConfig = {
    let mut config = BootloaderConfig::new_default();
    config.mappings.physical_memory = Some(Mapping::Dynamic);
    config.mappings.dynamic_range_start = Some(0xFFFF_8000_0000_0000);
    config.kernel_stack_size = 256 * 1024;
    config
};

entry_point!(kernel_main, config = &BOOTLOADER_CONFIG);

fn kernel_main(boot_info: &'static mut BootInfo) -> ! {
    serial::init();
    kprintln!("SORAOS Core v{}", env!("CARGO_PKG_VERSION"));
    gate::pass("BOOT entry");
    gate::pass("SERIAL hello");

    // --- Console no framebuffer ------------------------------------------
    if let Some(fb) = boot_info.framebuffer.as_mut() {
        let info = fb.info();
        drivers::fb::init(fb.buffer_mut(), info);
        kprintln!(
            "framebuffer: {}x{} {:?}",
            info.width,
            info.height,
            info.pixel_format
        );
        gate::pass("FB console");
    } else {
        kprintln!("framebuffer: ausente (sem console gráfico)");
    }

    // --- CPU: GDT/TSS e IDT ------------------------------------------------
    arch::gdt::init();
    gate::pass("GDT load");
    arch::idt::init();
    x86_64::instructions::interrupts::int3();
    if arch::idt::breakpoints() == 1 {
        gate::pass("INT breakpoint");
    } else {
        gate::fail("INT breakpoint", "handler de #BP não foi executado");
    }

    // --- Memória -----------------------------------------------------------
    let Some(phys_offset) = boot_info.physical_memory_offset.into_option() else {
        gate::fail("BOOT phys-offset", "bootloader não mapeou a memória física");
        gate::done();
    };
    gate::pass("BOOT phys-offset");
    let phys_offset = VirtAddr::new(phys_offset);

    let stats = mm::init(phys_offset, &boot_info.memory_regions);
    kprintln!(
        "memória: {} MiB livres em {} frames (bitmap de {} KiB)",
        stats.free_frames * 4 / 1024,
        stats.free_frames,
        stats.bitmap_bytes / 1024
    );
    if stats.free_frames > 0 {
        gate::pass("BOOT memory-map");
    } else {
        gate::fail("BOOT memory-map", "nenhuma região utilizável");
    }
    match mm::frame::self_test() {
        Ok(()) => gate::pass("MM frames"),
        Err(e) => gate::fail("MM frames", e),
    }
    heap_self_test();

    // --- ACPI + APIC -------------------------------------------------------
    let madt = boot_info
        .rsdp_addr
        .into_option()
        .ok_or("bootloader não forneceu o RSDP")
        .and_then(|rsdp| arch::acpi::parse_madt(phys_offset, rsdp));
    let madt = match madt {
        Ok(m) => {
            kprintln!(
                "ACPI: LAPIC em {:#x}, {} CPU(s), {} IOAPIC(s)",
                m.local_apic_addr,
                m.cpus.len(),
                m.io_apics.len()
            );
            for cpu in &m.cpus {
                kprintln!("  CPU apic_id={} habilitada={}", cpu.apic_id, cpu.enabled);
            }
            for io in &m.io_apics {
                kprintln!(
                    "  IOAPIC id={} em {:#x}, GSI base {}",
                    io.id,
                    io.addr,
                    io.gsi_base
                );
            }
            gate::pass("ACPI madt");
            m
        }
        Err(e) => {
            gate::fail("ACPI madt", e);
            gate::done();
        }
    };

    if let Err(e) = arch::apic::init(&madt) {
        gate::fail("APIC init", e);
        gate::done();
    }
    gate::pass("APIC init");

    // --- PS/2 --------------------------------------------------------------
    match drivers::ps2::init() {
        Ok(()) => {
            arch::apic::route_isa_irq(&madt, 1, arch::idt::KEYBOARD_VECTOR);
            gate::pass("KBD ps2");
        }
        Err(e) => gate::fail("KBD ps2", e),
    }

    // --- Interrupções ligadas: timer ----------------------------------------
    x86_64::instructions::interrupts::enable();
    if arch::apic::wait_ticks(5, 2_000_000_000) {
        gate::pass("APIC timer");
    } else {
        gate::fail("APIC timer", "nenhum tick do timer LAPIC");
    }

    kprintln!("SORAOS Core pronto (fase C1).");
    gate::done();
}

fn heap_self_test() {
    let b = Box::new(0x5052_u64);
    let mut v: Vec<u64> = Vec::new();
    for i in 0..10_000 {
        v.push(i);
    }
    // 1 MiB de uma vez: força o heap a usar várias páginas.
    let big = alloc::vec![0xA5_u8; 1024 * 1024];
    let ok = *b == 0x5052
        && v.iter().sum::<u64>() == 10_000 * 9_999 / 2
        && big.iter().all(|&x| x == 0xA5);
    drop(big);
    if ok {
        gate::pass("MM heap");
    } else {
        gate::fail("MM heap", "conteúdo incorreto após alocação");
    }
}

#[panic_handler]
fn panic(info: &core::panic::PanicInfo) -> ! {
    x86_64::instructions::interrupts::disable();
    serial::panic_unlock();
    kprintln!("PANIC: {info}");
    qemu::exit(qemu::ExitCode::Failed);
}
