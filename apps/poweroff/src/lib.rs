//! `poweroff` — desliga o computador (`sora:app/power`, ADR-042). Só este app tem a capability
//! `power`; na Linux Edition o pedido é recusado (quem desliga é o Linux).

use sora_sdk::{App, outln, power};

struct Poweroff;

impl App for Poweroff {
    fn run() -> Result<(), String> {
        power::off()?;
        outln!("desligando...");
        Ok(())
    }
}

sora_sdk::export_app!(Poweroff);
