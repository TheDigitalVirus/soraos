//! Firmware do QEMU: escolha entre UEFI (OVMF) e BIOS.

use std::process::Command;

use anyhow::{Result, bail};

use crate::root;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Firmware {
    Uefi,
    Bios,
}

impl Firmware {
    pub fn parse(s: &str) -> Result<Self> {
        match s.to_ascii_lowercase().as_str() {
            "uefi" => Ok(Self::Uefi),
            "bios" => Ok(Self::Bios),
            other => bail!("firmware desconhecido: {other} (use uefi ou bios)"),
        }
    }
}

/// Firmware UEFI (OVMF) no QEMU; BIOS é o padrão dele.
pub fn add_firmware(cmd: &mut Command, fw: Firmware) -> Result<()> {
    match fw {
        Firmware::Uefi => {
            // Sem rede (ou com proxy): SORA_OVMF_CODE e SORA_OVMF_VARS apontam para um OVMF já instalado
            // (ex.: /usr/share/OVMF/OVMF_CODE_4M.fd e OVMF_VARS_4M.fd).
            let (code, vars) = match (
                std::env::var_os("SORA_OVMF_CODE"),
                std::env::var_os("SORA_OVMF_VARS"),
            ) {
                (Some(c), Some(v)) => (std::path::PathBuf::from(c), std::path::PathBuf::from(v)),
                _ => {
                    use ovmf_prebuilt::{Arch, FileType, Prebuilt, Source};
                    let ovmf = Prebuilt::fetch(Source::LATEST, root().join("target/ovmf"))
                        .map_err(|e| anyhow::anyhow!("baixando OVMF: {e:?}"))?;
                    (
                        ovmf.get_file(Arch::X64, FileType::Code),
                        ovmf.get_file(Arch::X64, FileType::Vars),
                    )
                }
            };
            cmd.arg("-drive").arg(format!(
                "if=pflash,format=raw,unit=0,readonly=on,file={}",
                code.display()
            ));
            cmd.arg("-drive").arg(format!(
                "if=pflash,format=raw,unit=1,snapshot=on,file={}",
                vars.display()
            ));
        }
        Firmware::Bios => {}
    }
    Ok(())
}
