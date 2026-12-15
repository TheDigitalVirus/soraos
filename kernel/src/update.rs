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
use alloc::vec::Vec;

use sora_host_common::update::{BootStatus, Installed, RAMDISK};
use spin::Mutex;

use crate::drivers::{pci, virtio};
use crate::fs::sysimg::{self, SYSIMG_KEYS};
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

/// Imagem em recebimento por `sora:app/update` (I6): o app baixa e entrega em partes.
struct Receiving {
    buf: Vec<u8>,
    size: usize,
}

static RECV: Mutex<Option<Receiving>> = Mutex::new(None);
/// Tamanho e SHA-256 que o último `check` conferiu no índice assinado (vale para a próxima imagem
/// com esse mesmo tamanho).
static EXPECTED: Mutex<Option<(u64, [u8; 32])>> = Mutex::new(None);

/// Confere o índice assinado do canal (`os-<canal>`): `canal geração tamanho sha256 arquivo
/// novo|atual`.
pub fn check(channel: &str, index: &[u8]) -> Result<String, String> {
    let idx = sora_pkg::verify_index_max(index, SYSIMG_KEYS, 0, sora_sysimg::MAX_IMAGE as usize).map_err(|e| alloc::format!("índice recusado: {e}"))?;
    if idx.channel != channel {
        return Err(alloc::format!("o índice é do canal {}, não de {channel}", idx.channel));
    }
    let e = idx.find("sysimg").ok_or("o índice não traz a imagem do sistema (sysimg)")?;
    if e.size == 0 || e.size > sora_sysimg::MAX_IMAGE {
        return Err("tamanho da imagem fora do limite".into());
    }
    let current = status()?;
    let newest = current.generation.max(current.staged);
    let state = if idx.generation > newest { "novo" } else { "atual" };
    *EXPECTED.lock() = Some((e.size, e.sha256));
    Ok(alloc::format!(
        "{} {} {} {} {} {state}",
        idx.channel,
        idx.generation,
        e.size,
        sora_pkg::hex(&e.sha256),
        e.file
    ))
}

/// Lista os arquivos do índice assinado do canal: `nome tamanho sha256 arquivo` por linha (I5f).
pub fn files(channel: &str, index: &[u8]) -> Result<String, String> {
    let idx = sora_pkg::verify_index_max(index, SYSIMG_KEYS, 0, sora_sysimg::MAX_IMAGE as usize).map_err(|e| alloc::format!("índice recusado: {e}"))?;
    if idx.channel != channel {
        return Err(alloc::format!("o índice é do canal {}, não de {channel}", idx.channel));
    }
    let mut out = String::new();
    for e in &idx.entries {
        out.push_str(&alloc::format!("{} {} {} {}\n", e.name, e.size, sora_pkg::hex(&e.sha256), e.file));
    }
    Ok(out)
}

pub fn image_begin(size: u64) -> Result<(), String> {
    let _guard = INSTALLING.try_lock().ok_or("outra atualização já está em andamento")?;
    if !matches!(sysimg::boot_state(), Some(sysimg::Boot::Slot { .. })) {
        return Err("o sistema não subiu de um disco A/B: não há onde instalar".into());
    }
    if size == 0 || size > sora_sysimg::MAX_IMAGE {
        return Err(alloc::format!("imagem de {size} bytes fora do limite ({} bytes)", sora_sysimg::MAX_IMAGE));
    }
    let mut exp = EXPECTED.lock();
    if exp.is_some_and(|(n, _)| n != size) {
        *exp = None;
    }
    let mut buf = Vec::new();
    buf.try_reserve_exact(size as usize).map_err(|_| String::from("sem memória para a imagem"))?;
    *RECV.lock() = Some(Receiving { buf, size: size as usize });
    Ok(())
}

pub fn image_write(data: &[u8]) -> Result<(), String> {
    let mut g = RECV.lock();
    let r = g.as_mut().ok_or("nenhuma imagem em recebimento (use image-begin)")?;
    if r.buf.len() + data.len() > r.size {
        *g = None;
        return Err("a imagem recebida passou do tamanho anunciado".into());
    }
    r.buf.extend_from_slice(data);
    Ok(())
}

pub fn image_commit() -> Result<Installed, String> {
    let _guard = INSTALLING.try_lock().ok_or("outra atualização já está em andamento")?;
    let r = RECV.lock().take().ok_or("nenhuma imagem em recebimento (use image-begin)")?;
    if r.buf.len() != r.size {
        return Err(alloc::format!("imagem incompleta: {} de {} bytes", r.buf.len(), r.size));
    }
    if let Some((_, want)) = EXPECTED.lock().take()
        && sora_pkg::sha256(&r.buf) != want
    {
        return Err("a imagem não confere com o SHA-256 do índice do canal".into());
    }
    let i = sysimg::install(&r.buf).map_err(|e| String::from(e.message()))?;
    Ok(Installed { slot: i.slot as u8, generation: i.generation, files: i.files as u32 })
}

/// `cargo xtask install-test` (I5f-4): o firmware subiu o bootloader da ESP instalada; o kernel
/// acha o volume A/B na GPT do disco (I5e), monta o `/sys` do slot A e o `/data` da partição
/// `SORA-DATA` (I5f-1) e confere as escolhas gravadas na instalação. Sem ramdisk, sem virtio.
pub fn run_installed() -> ! {
    use crate::drivers::{ahci, nvme};
    use crate::fs::vfs;

    let devices = pci::init();
    virtio::probe(&devices);
    ahci::probe(&devices);
    nvme::probe(&devices);
    if let Err(e) = sysimg::mount() {
        kprintln!("INSTALL boot erro: {}", e.message());
        qemu::exit(ExitCode::Failed);
    }
    let generation = sysimg::header().map_or(0, |h| h.generation);
    let from_gpt = match sysimg::boot_state() {
        Some(sysimg::Boot::Slot { slot, control, fell_back, .. }) => {
            kprintln!(
                "INSTALL boot slot={} gen={generation} control={control} fallback={}",
                sora_sysimg::boot::name(slot),
                fell_back as u8
            );
            control != 0 && !fell_back
        }
        _ => false,
    };
    let files = sysimg::read("/etc/os-release").is_ok() || sysimg::header().is_some_and(|h| h.count > 0);
    let data = vfs::mount_data().is_ok() && !vfs::data_in_ram();
    let prefs = if data {
        crate::settings::load();
        Some(crate::settings::current())
    } else {
        None
    };
    if let Some(p) = &prefs {
        kprintln!("INSTALL data language={} layout={} utc={}", p.language.code(), p.layout.code(), p.utc_offset_min);
    } else {
        kprintln!("INSTALL data não montou a partição SORA-DATA");
    }
    let ok = from_gpt
        && files
        && prefs.is_some_and(|p| {
            p.language == sora_host_common::settings::Language::En
                && p.layout == sora_host_common::settings::Layout::BrAbnt2
                && p.utc_offset_min == -180
        });
    if ok {
        kprintln!("INSTALL ok");
        qemu::exit(ExitCode::Success);
    }
    kprintln!("INSTALL falhou");
    qemu::exit(ExitCode::Failed);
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
