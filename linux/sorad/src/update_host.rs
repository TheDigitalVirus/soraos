//! `sora:app/update` (C9b) na Linux Edition: não existe atualização do
//! sistema por aqui (quem atualiza é a distribuição). A capability continua
//! sendo exigida, como no Core.

use sora_host_common::Capability;
use sora_host_common::update::not_available;

use crate::AppState;
use crate::sora::app::update::{self, BootStatus, Installed};

const IFACE: &str = "sora:app/update";

impl update::Host for AppState {
    fn status(&mut self) -> wasmtime::Result<Result<BootStatus, String>> {
        self.require(Capability::Update, IFACE)?;
        Ok(Err(not_available()))
    }

    fn install(&mut self, _url: String) -> wasmtime::Result<Result<Installed, String>> {
        self.require(Capability::Update, IFACE)?;
        Ok(Err(not_available()))
    }
}
