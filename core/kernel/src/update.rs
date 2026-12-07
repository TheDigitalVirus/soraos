//! Modo de teste de atualização (C9, `opt/soraos/mode` = `upd`): um boot
//! curto que só monta a `sysimg` (escolhendo o slot A/B), instala uma
//! atualização à espera e confirma o boot — e desliga. O `cargo xtask
//! update-test` encadeia vários desses boots sobre o mesmo disco para provar
//! a atualização e o rollback (gate `UPD rollback`).
//!
//! Linhas na serial (lidas pelo xtask):
//! - `UPD boot slot=<A|B> gen=<n> fallback=<0|1>`
//! - `UPD install ok slot=<A|B> gen=<n>` / `UPD install recusada: <motivo>` /
//!   `UPD install nenhuma`
//! - `UPD falha simulada` (a imagem tem `/etc/bootfail`: o boot "trava" antes
//!   de se confirmar) ou `UPD confirmado`

use crate::drivers::{pci, virtio};
use crate::fs::sysimg;
use crate::kprintln;
use crate::qemu::{self, ExitCode};

pub fn run() -> ! {
    let devices = pci::init();
    virtio::probe(&devices);
    if let Err(e) = sysimg::mount() {
        kprintln!("UPD boot erro: {}", e.message());
        qemu::exit(ExitCode::Failed);
    }
    let generation = sysimg::header().map_or(0, |h| h.generation);
    match sysimg::boot_state() {
        Some(sysimg::Boot::Slot {
            slot, fell_back, ..
        }) => kprintln!(
            "UPD boot slot={} gen={generation} fallback={}",
            sora_sysimg::boot::name(slot),
            fell_back as u8
        ),
        _ => kprintln!("UPD boot ramdisk gen={generation}"),
    }
    match sysimg::staged_update() {
        None => kprintln!("UPD install nenhuma"),
        Some(img) => match sysimg::install(&img) {
            Ok(i) => kprintln!(
                "UPD install ok slot={} gen={}",
                sora_sysimg::boot::name(i.slot),
                i.generation
            ),
            Err(e) => kprintln!("UPD install recusada: {}", e.message()),
        },
    }
    if sysimg::read("/etc/bootfail").is_ok() {
        // Como se o sistema travasse no meio do boot: não confirma.
        kprintln!("UPD falha simulada");
        qemu::exit(ExitCode::Failed);
    }
    match sysimg::mark_successful() {
        Ok(()) => kprintln!("UPD confirmado"),
        Err(e) => kprintln!("UPD confirmar falhou: {}", e.message()),
    }
    qemu::exit(ExitCode::Success);
}
