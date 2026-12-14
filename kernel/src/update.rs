//! Atualização do sistema.
//!
//! - [`status`] e [`install_url`] (C9b): estado do boot A/B e instalação de
//!   uma imagem baixada por `http://`, usados pela interface `sora:app/update`
//!   (capability `update`) e pelos gates `UPD net`/`UPD app`. O download não
//!   é confiável: a imagem passa pela mesma verificação de `sysimg::install`
//!   (assinatura, hashes, geração).
//!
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

use alloc::string::String;

use sora_host_common::update::{BootStatus, Installed, RAMDISK};
use spin::Mutex;

use crate::drivers::{pci, virtio};
use crate::fs::sysimg;
use crate::kprintln;
use crate::qemu::{self, ExitCode};

/// Uma instalação por vez (o download dorme: nada de girar esperando).
static INSTALLING: Mutex<()> = Mutex::new(());
/// Prazo total de um download (2 min).
const DOWNLOAD_TICKS: u64 = 12_000;

/// Estado do boot: slot, geração, se caiu para o reserva e a geração à espera.
pub fn status() -> Result<BootStatus, String> {
    let generation = sysimg::header()
        .map(|h| h.generation)
        .ok_or("a sysimg não está montada")?;
    Ok(match sysimg::boot_state() {
        Some(sysimg::Boot::Slot {
            slot, fell_back, ..
        }) => {
            let staged = sysimg::control()
                .and_then(|c| {
                    c.choose()
                        .filter(|&n| n != slot)
                        .map(|n| c.slots[n].generation)
                })
                .unwrap_or(0);
            BootStatus {
                slot: slot as u8,
                generation,
                fell_back,
                staged,
            }
        }
        _ => BootStatus {
            slot: RAMDISK,
            generation,
            fell_back: false,
            staged: 0,
        },
    })
}

/// Baixa a imagem de `url` e instala no slot inativo (vale no próximo boot).
pub fn install_url(url: &str) -> Result<Installed, String> {
    let _guard = INSTALLING
        .try_lock()
        .ok_or("outra atualização já está em andamento")?;
    if !matches!(sysimg::boot_state(), Some(sysimg::Boot::Slot { .. })) {
        return Err("o sistema não subiu de um disco A/B: não há onde instalar".into());
    }
    let img = crate::net::http_get(url, sora_sysimg::MAX_IMAGE, DOWNLOAD_TICKS)
        .map_err(|e| alloc::format!("download: {e}"))?;
    let i = sysimg::install(&img).map_err(|e| String::from(e.message()))?;
    Ok(Installed {
        slot: i.slot as u8,
        generation: i.generation,
        files: i.files as u32,
    })
}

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
