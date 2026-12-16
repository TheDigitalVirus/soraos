//! Boot num PC de verdade (C11a).
//!
//! Sem `fw_cfg` do QEMU, o kernel não roda os gates: inicializa só o que um PC
//! tem (PCI, SATA, NVMe, USB; virtio se houver), monta o `/sys` a partir do
//! **ramdisk** do pendrive de boot, monta o `/data` (disco `SORADATA` se
//! existir; senão na memória), liga o teclado e abre o shell.
//!
//! O mesmo caminho roda no QEMU com o perfil "hardware" (`cargo xtask hw`:
//! interativo; `cargo xtask gates hw`: verificado pelos gates de
//! `kernel/gates-hw.txt`).

use alloc::string::String;
use alloc::vec::Vec;

use crate::drivers::{ahci, nvme, pci, virtio, xhci};
use crate::fs::{home, sysimg, vfs};
use crate::{apps, gate, input, kprintln, storage};

/// Inicializa tudo e abre o shell. `check`: roda uma sessão roteirizada,
/// emite os gates `HW *` e desliga (QEMU).
pub fn run(check: bool) -> ! {
    kprintln!(
        "SORAOS: modo hardware{}",
        if check { " (verificação)" } else { "" }
    );
    gate::pass("HW boot");
    if !check {
        // I2: animação de boot só no uso real (a verificação roteirizada não espera por ela).
        crate::splash::start(crate::splash::FRAME_NS);
    }

    // Dispositivos.
    let devices = pci::init();
    for d in &devices {
        kprintln!(
            "  pci {} {:04x}:{:04x} {}",
            d.df,
            d.info.vendor_id,
            d.info.device_id,
            pci::class_name(d.info.class, d.info.subclass)
        );
    }
    gate::mark("hw: pci");
    let v = virtio::probe(&devices);
    gate::mark("hw: virtio");
    let a = ahci::probe(&devices);
    gate::mark("hw: ahci");
    let n = nvme::probe(&devices);
    gate::mark("hw: nvme");
    let u = xhci::probe(&devices);
    gate::mark("hw: xhci");
    kprintln!(
        "discos: {} virtio, {} SATA, {} NVMe, {} USB",
        v.blk,
        a.disks,
        n.namespaces,
        u.disks
    );

    // /sys: a sysimg (do ramdisk, num PC).
    match sysimg::mount() {
        Ok((files, ram)) => {
            kprintln!(
                "/sys: {files} arquivos ({})",
                if ram {
                    "ramdisk do pendrive"
                } else {
                    "disco virtio"
                }
            );
            if ram || !check {
                gate::pass("HW sysimg");
            } else {
                gate::fail("HW sysimg", "a sysimg não veio do ramdisk");
            }
        }
        Err(e) => {
            kprintln!("/sys: {e:?}");
            gate::fail("HW sysimg", "sem sysimg (nem disco, nem ramdisk)");
            halt("sem /sys: o pendrive foi gravado com a imagem certa?");
        }
    }

    gate::mark("hw: sysimg (mount)");
    // /data: disco SORADATA, ou na memória.
    let data = vfs::mount_data().or_else(|_| vfs::mount_ram_data());
    if data.is_ok() {
        crate::settings::load();
    }
    match data {
        Ok(()) if vfs::data_in_ram() => {
            kprintln!("/data: na memória (o que for salvo some ao desligar)");
            gate::pass("HW data");
        }
        Ok(()) => {
            kprintln!("/data: disco SORADATA");
            if check {
                gate::fail("HW data", "esperado /data na memória no perfil hardware");
            } else {
                gate::pass("HW data");
            }
        }
        Err(e) => {
            kprintln!("/data: {e:?}");
            gate::fail("HW data", "não montou nem o /data na memória");
        }
    }
    if let Err(e) = home::ensure() {
        kprintln!("/data/home: {e:?}");
    }

    // Discos que os apps enxergam.
    let disks = storage::disks();
    for d in &disks {
        kprintln!("  disco {}: {} ({} MiB)", d.id, d.name, d.sectors / 2048);
    }
    if !check
        || ["resc", "conf", "usb"]
            .iter()
            .all(|n| disks.iter().any(|d| d.name == *n))
    {
        gate::pass("HW disks");
    } else {
        gate::fail(
            "HW disks",
            "esperados os discos SATA, NVMe e USB do perfil hardware",
        );
    }

    // Teclado USB (C11b). Na verificação, o xtask aperta "s" pelo monitor do
    // QEMU quando vê `KEYWAIT usb`; o relatório tem de chegar aqui.
    match xhci::keyboard_status() {
        Some(_) if check => {
            kprintln!("KEYWAIT usb");
            let deadline = crate::arch::apic::ticks() + 1000;
            let mut got = false;
            while !got && crate::arch::apic::ticks() < deadline {
                got = xhci::poll_keyboard().iter().any(|r| r[2..].contains(&0x16));
                crate::sched::sleep_ticks(1);
            }
            if got {
                gate::pass("HW usb keyboard");
            } else {
                gate::fail("HW usb keyboard", "a tecla do teclado USB não chegou");
            }
        }
        Some(_) => kprintln!("teclado USB: pronto"),
        None if check => gate::fail("HW usb keyboard", "sem teclado USB"),
        None => kprintln!("teclado USB: nenhum (teclado PS/2, se houver)"),
    }

    if let Err(e) = input::init() {
        kprintln!("teclado: {e}");
    }

    if check {
        let script = ["put hw.txt ok", "cat hw.txt", "disks", "sair"];
        let out = shell(Some(script.iter().map(|s| String::from(*s)).collect()));
        let good = out
            .as_deref()
            .is_some_and(|o| o.contains("sora> ok\n") && o.contains("resc") && o.contains("usb"));
        if good {
            gate::pass("HW shell");
        } else {
            kprintln!("hw shell: {out:?}");
            gate::fail("HW shell", "o shell não rodou a sessão no modo hardware");
        }
        gate::done();
    }

    crate::splash::wait();
    gate::mark("hw: animação de boot (espera)");
    kprintln!("SORAOS pronto: abrindo o desktop.");
    gate::mark("desktop: abrindo");
    let _ = crate::sched::spawn("perfd", perf_report);
    loop {
        // O desktop (A4b-2); se ele não abrir ou terminar, o shell.
        if desktop() {
            // O terminal fechou (× ou `sair`): o desktop segue sem ele, e o Terminal se abre de novo
            // pelo menu. Reabrir o shell aqui desfaria o fechar. O PC desliga pelo menu ou pelo botão.
            kprintln!("[desktop] o terminal fechou; o desktop segue (abra o Terminal pelo menu)");
            loop {
                crate::sched::sleep_ticks(1000);
            }
        }
        // Sem desktop (o shell do sora-wm não abriu): o shell na serial/teclado.
        shell(None);
        kprintln!("[desktop] terminou; tentando de novo (desligue pelo botão do PC)");
    }
}

/// Medidas do boot real (sem gates): tempo até o primeiro quadro e RAM em uso com o desktop parado.
/// `cargo xtask perf` lê estas linhas (`[perf] ...`, `PERF done`).
fn perf_report() {
    const MIB: u64 = 1024 * 1024;
    for _ in 0..3000 {
        crate::gui::poll_compositor();
        if crate::gui::first_frame_ns().is_some() {
            break;
        }
        crate::sched::sleep_ticks(2);
    }
    match crate::gui::first_frame_ns() {
        Some(ns) => {
            gate::mark("primeiro quadro");
            kprintln!("[perf] primeiro quadro do desktop: {} ms", ns / 1_000_000);
            gate::report();
        }
        None => kprintln!("[perf] primeiro quadro do desktop: não apareceu"),
    }
    crate::sched::sleep_ticks(500);
    let s = crate::sysinfo::stats();
    let used = (s.mem_total - s.mem_free) / 1024;
    kprintln!(
        "[perf] RAM em uso, desktop parado: {} KiB ({} MiB) de {} MiB; heap do kernel {} KiB; apps {} KiB",
        used,
        used / 1024,
        s.mem_total / MIB,
        s.mem_kernel / 1024,
        s.mem_apps / 1024
    );
    kprintln!("PERF done");
}

/// Abre o desktop (o shell do `sora-wm` com um terminal no teclado) e espera o terminal terminar; `false` se
/// o terminal nem abriu.
fn desktop() -> bool {
    crate::gui::start();
    let opts = apps::Opts {
        term_input: None, // teclado
        ..apps::Opts::default()
    };
    match apps::load("/sys/apps/shell").and_then(|(m, w)| apps::spawn_opts(m, w, u64::MAX / 4, opts)) {
        Ok(job) => {
            let done = apps::wait(job, 1 << 40);
            kprintln!("[desktop] {:?}", done.map(|f| f.result.map(|r| r.status)));
            true
        }
        Err(e) => {
            kprintln!("[desktop] não abriu: {e}");
            false
        }
    }
}

fn shell(script: Option<Vec<String>>) -> Option<String> {
    let started = apps::load("/sys/apps/shell").and_then(|(m, w)| {
        let opts = apps::Opts {
            term_input: script,
            ..apps::Opts::default()
        };
        apps::spawn_opts(m, w, u64::MAX / 4, opts)
    });
    match started {
        Ok(job) => apps::wait(job, 1 << 40).map(|f| f.term_output),
        Err(e) => {
            kprintln!("[shell] não abriu: {e}");
            crate::sched::sleep_ticks(500);
            None
        }
    }
}

fn halt(why: &str) -> ! {
    crate::splash::wait();
    kprintln!("SORAOS parado: {why}");
    gate::done();
}
