//! QEMU: saída via dispositivo `isa-debug-exit` (iobase 0xf4) e leitura de
//! arquivos do `fw_cfg` (portas 0x510/0x511), por onde o `xtask` diz ao kernel
//! se o boot é interativo (`opt/soraos/mode` = `interactive`).

use alloc::vec::Vec;
use x86_64::instructions::port::Port;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u32)]
pub enum ExitCode {
    /// O QEMU termina com status (0x10 << 1) | 1 = 33.
    Success = 0x10,
    /// O QEMU termina com status (0x11 << 1) | 1 = 35.
    Failed = 0x11,
}

pub fn exit(code: ExitCode) -> ! {
    // SAFETY: a porta 0xf4 só tem efeito com `-device isa-debug-exit` no QEMU;
    // em hardware real a escrita é ignorada e caímos no laço de `hlt`.
    unsafe { Port::new(0xf4).write(code as u32) };
    loop {
        x86_64::instructions::hlt();
    }
}

const FW_CFG_SELECTOR: u16 = 0x510;
const FW_CFG_DATA: u16 = 0x511;
const FW_CFG_SIGNATURE: u16 = 0x0000;
const FW_CFG_FILE_DIR: u16 = 0x0019;

fn fw_cfg_select(key: u16) {
    // SAFETY: interface fw_cfg do QEMU; em hardware real as portas não
    // respondem e a assinatura não confere (nada mais é lido).
    unsafe { Port::<u16>::new(FW_CFG_SELECTOR).write(key) };
}

fn fw_cfg_read(buf: &mut [u8]) {
    let mut data = Port::<u8>::new(FW_CFG_DATA);
    for b in buf {
        // SAFETY: ver `fw_cfg_select`.
        *b = unsafe { data.read() };
    }
}

/// Conteúdo de um arquivo do `fw_cfg` (`-fw_cfg name=...,string=...`).
pub fn fw_cfg_file(name: &str) -> Option<Vec<u8>> {
    let mut sig = [0u8; 4];
    fw_cfg_select(FW_CFG_SIGNATURE);
    fw_cfg_read(&mut sig);
    if &sig != b"QEMU" {
        return None;
    }
    fw_cfg_select(FW_CFG_FILE_DIR);
    let mut count = [0u8; 4];
    fw_cfg_read(&mut count);
    for _ in 0..u32::from_be_bytes(count).min(1024) {
        let mut entry = [0u8; 64];
        fw_cfg_read(&mut entry);
        let size = u32::from_be_bytes(entry[0..4].try_into().unwrap()) as usize;
        let select = u16::from_be_bytes(entry[4..6].try_into().unwrap());
        let raw = &entry[8..];
        let end = raw.iter().position(|&b| b == 0).unwrap_or(raw.len());
        if &raw[..end] == name.as_bytes() {
            let mut out = alloc::vec![0u8; size.min(4096)];
            fw_cfg_select(select);
            fw_cfg_read(&mut out);
            return Some(out);
        }
    }
    None
}

/// O QEMU roda num host Windows (`opt/soraos/host` = `windows`)? Lá o slirp não repassa a
/// recusa de porta fechada, então o gate `NET sock tcp` aceita "tempo esgotado".
pub fn host_windows() -> bool {
    fw_cfg_file("opt/soraos/host").is_some_and(|v| v.starts_with(b"windows"))
}

/// O `xtask qemu` pediu um boot interativo?
pub fn interactive() -> bool {
    fw_cfg_file("opt/soraos/mode").is_some_and(|v| v.starts_with(b"interactive"))
}

/// Como o kernel deve seguir depois da inicialização básica (C11a).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Boot {
    /// QEMU do `xtask`: gates (e, se pedido, o shell depois).
    Gates,
    /// PC de verdade (sem `fw_cfg`) ou `cargo xtask hw`: modo hardware.
    Hardware,
    /// `cargo xtask gates hw`: modo hardware verificado pelos gates `HW *`.
    HardwareCheck,
    /// `cargo xtask update-test`: um boot curto de atualização A/B (C9).
    Update,
    /// `cargo xtask install-test`: sobe só do disco instalado (I5f), sem ramdisk.
    Installed,
    /// `cargo xtask venus-probe`: sonda do Venus na virtio-gpu (C8).
    Venus,
}

pub fn boot() -> Boot {
    let mut sig = [0u8; 4];
    fw_cfg_select(FW_CFG_SIGNATURE);
    fw_cfg_read(&mut sig);
    if &sig != b"QEMU" {
        return Boot::Hardware;
    }
    match fw_cfg_file("opt/soraos/mode") {
        Some(v) if v.starts_with(b"hwcheck") => Boot::HardwareCheck,
        Some(v) if v.starts_with(b"hardware") => Boot::Hardware,
        Some(v) if v.starts_with(b"upd") => Boot::Update,
        Some(v) if v.starts_with(b"inst") => Boot::Installed,
        Some(v) if v.starts_with(b"venus") => Boot::Venus,
        _ => Boot::Gates,
    }
}
