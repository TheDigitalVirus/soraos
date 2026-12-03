//! Primeiro app SORAOS. Roda sem alterações nas duas edições.

use sora_sdk::host::{self, Edition};
use sora_sdk::{App, log};

struct Hello;

impl App for Hello {
    fn run() -> Result<(), String> {
        let info = host::info();
        let edition = match info.edition {
            Edition::Linux => "Linux Edition",
            Edition::Core => "Core",
        };
        log::info(&format!(
            "Olá do app '{}'! Rodando no SORAOS {edition} (ABI {}).",
            info.app_name, info.abi_version
        ));
        Ok(())
    }
}

sora_sdk::export_app!(Hello);
