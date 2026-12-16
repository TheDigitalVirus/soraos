//! SORAOS Core — kernel.
//!
//! Fase atual: C5e (heap do kernel crescente, SMEP/SMAP).
//! Ordem de inicialização documentada em `docs/kernel.md`.

#![no_std]
#![no_main]
#![feature(abi_x86_interrupt)]

extern crate alloc;

mod apps;
mod compd;
mod arch;
mod drivers;
mod fs;
mod gate;
mod gui;
mod handle;
mod hw;
mod input;
mod mm;
mod net;
mod process;
mod qemu;
mod rng;
mod sched;
mod selftest;
mod serial;
mod splash;
mod settings;
mod sysinfo;
mod smp;
mod storage;
mod sync;
mod time;
mod pkg;
mod update;
mod venus;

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
        selftest::splash();
    } else {
        kprintln!("framebuffer: ausente (sem console gráfico)");
    }

    // --- CPU: GDT/TSS e IDT ------------------------------------------------
    arch::gdt::init();
    gate::pass("GDT load");
    arch::idt::init();
    let prot = arch::cpu::enable_protections();
    kprintln!("cpu: SMEP {} · SMAP {}", prot.smep, prot.smap);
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
    selftest::heap();
    // --- W^X (C10d) ----------------------------------------------------------------
    selftest::wx();

    // --- Ramdisk do bootloader (a sysimg dentro do pendrive de boot, C11a) -----
    if let Some(addr) = boot_info.ramdisk_addr.into_option() {
        // SAFETY: o bootloader mapeou o ramdisk e o marcou como reservado no
        // mapa de memória; ninguém o escreve nem o libera.
        unsafe { fs::sysimg::set_ramdisk(addr, boot_info.ramdisk_len) };
        kprintln!("ramdisk: {} KiB", boot_info.ramdisk_len / 1024);
    }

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
            arch::acpi::store(m.clone());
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

    // --- Escalonador + interrupções ligadas ---------------------------------
    sched::init();
    gate::pass("SCHED init");
    x86_64::instructions::interrupts::enable();
    // Uso real (PC ou `xtask desktop`): sem os testes de agendador/SMP, que custam ~600 ms de boot.
    let fast_boot = matches!(qemu::boot(), qemu::Boot::Hardware);
    if fast_boot {
        selftest::c2_fast();
    } else {
        selftest::c2();
    }

    // --- Outras CPUs (C10e-1) -----------------------------------------------------
    if fast_boot {
        selftest::smp_fast();
    } else {
        selftest::smp();
    }

    // --- Tempo e aleatório (fonte de wasi:clocks e wasi:random) ---------------
    let (tsc_hz, rtc) = time::init();
    let rng_source = rng::init(rtc.unwrap_or(0));

    // --- PC de verdade (ou o perfil "hardware" do xtask): sem gates (C11a) ----
    match qemu::boot() {
        qemu::Boot::Gates => {}
        qemu::Boot::Hardware => hw::run(false),
        qemu::Boot::HardwareCheck => hw::run(true),
        qemu::Boot::Update => update::run(),
        qemu::Boot::Installed => update::run_installed(),
        qemu::Boot::Venus => venus::run(),
    }

    // --- Dispositivos e armazenamento -------------------------------------
    selftest::c3();
    selftest::u5a();
    selftest::c3b();
    selftest::c9();

    // --- Apps WASM ------------------------------------------------------------
    // Rodam na pilha da kmain (256 KiB): o wasmi precisa de ~64 KiB.
    selftest::c4();

    // --- Rede -------------------------------------------------------------------
    selftest::c5();

    // --- Apps em tarefas próprias -------------------------------------------
    selftest::c5c();

    // --- Ring 3 -------------------------------------------------------------------
    selftest::c5d();

    // --- Fundação: heap crescente e proteções da CPU ---------------------------
    selftest::c5e(prot);

    // --- Gráficos e entrada (compositor + inputd) -----------------------------
    selftest::c6();

    // --- WASI básico: relógios, aleatório, exit (A1c) -------------------------
    selftest::a1c(tsc_hz, rtc, rng_source);

    // --- Terminal, arquivos e utilitários (A2a) --------------------------------
    selftest::a2a();
    selftest::u0();
    selftest::u1();
    selftest::sh();
    selftest::u2();
    selftest::u3();
    selftest::u4();
    selftest::u4c();
    selftest::i0();
    selftest::p1();

    // --- Um app inicia outro + shell (A2b) --------------------------------------
    selftest::a2b();

    // --- Teclas cruas, ANSI e editor (A2c) ----------------------------------------
    selftest::a2c();

    // --- Leitura de discos e partições (A3a) ---------------------------------------
    selftest::a3a();

    // --- Atualização pela rede: kernel e app `update` (C9b) --------------------------
    selftest::c9b();
    selftest::i6();
    // Gates `INSTALL write` e `INSTALL gui` desativados a pedido (o instalador e os apps seguem na
    // imagem); para religar, descomente aqui e as linhas `INSTALL *` em `kernel/gates.txt`.
    // selftest::install_write();
    // selftest::install_gui();
    selftest::w1();
    selftest::w1b();
    selftest::f1();
    selftest::h1();
    selftest::h1b();
    selftest::g1_shared();
    selftest::g1_display();
    selftest::g1_compd();
    selftest::g1_fences();
    selftest::conf_h1();
    selftest::g1();

    // --- Resgate: arquivos de partições FAT32 (A3b) ---------------------------------
    selftest::a3b();

    // --- Resgate: ext2/3/4 (A3c) -------------------------------------------------------
    selftest::a3c();

    // --- Resgate: NTFS (A3d) -------------------------------------------------------------
    selftest::a3d();

    // --- Mouse: cursor, clique, foco, arrasto, fechar (C6b) --------------------------
    selftest::c6b();

    // --- Canais entre apps + iniciar sem esperar (A4a) -------------------------------
    selftest::a4a();

    // --- Gerência de janelas para o desktop shell (A4b) ------------------------------
    selftest::a4b();
    selftest::desktop();
    selftest::desktop_apps();
    selftest::perf();
    selftest::settings();
    selftest::sysinfo();
    selftest::a5();
    selftest::gpu_demo();
    selftest::smp_apps();
    if !qemu::interactive() {
        selftest::g1_fallback();
    }

    // O sistema subiu inteiro: confirma o slot A/B (C9).
    if let Err(e) = fs::sysimg::mark_successful() {
        kprintln!("sysimg: não foi possível confirmar o boot: {}", e.message());
    }
    kprintln!("SORAOS Core pronto (fase C9).");
    if qemu::interactive() {
        shell_session();
    }
    gate::done();
}

/// Boot interativo (`cargo xtask qemu`): depois dos gates, o shell no teclado.
/// Quando ele termina (`sair`), o QEMU desliga.
fn shell_session() -> ! {
    kprintln!(
        "GATES DONE{} — abrindo o desktop (modo interativo)",
        if gate::any_failed() {
            " (com falhas)"
        } else {
            ""
        }
    );
    // O shell do sistema (sora-wm: barra, lançador, janelas) e um terminal aberto nele. O
    // lançador inicia os outros apps; "desligar" no menu do shell encerra o QEMU.
    gui::start();
    match apps::load("/sys/apps/shell").and_then(|(m, w)| {
        let opts = apps::Opts {
            term_input: None, // teclado
            ..apps::Opts::default()
        };
        apps::spawn_opts(m, w, u64::MAX / 4, opts)
    }) {
        Ok(_) => {}
        Err(e) => kprintln!("[shell] não abriu: {e}"),
    }
    loop {
        sched::sleep_ticks(100);
    }
}

#[panic_handler]
fn panic(info: &core::panic::PanicInfo) -> ! {
    x86_64::instructions::interrupts::disable();
    serial::panic_unlock();
    kprintln!("PANIC: {info}");
    qemu::exit(qemu::ExitCode::Failed);
}
