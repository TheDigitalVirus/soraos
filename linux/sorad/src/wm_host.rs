//! `sora:app/wm` (A4b) na Linux Edition: sem compositor ainda (L1), as janelas
//! são o registro de `host-common` compartilhado pelos apps de uma execução,
//! e a tela tem o tamanho fixo `HEADLESS_SCREEN`.

use sora_host_common::Capability;
use sora_host_common::wm::{HEADLESS_SCREEN, Registry};

use crate::AppState;
use crate::sora::app::wm;

impl AppState {
    pub(crate) fn wm(&self) -> std::sync::MutexGuard<'_, Registry> {
        self.ctx.wm.lock().unwrap_or_else(|e| e.into_inner())
    }
}

impl wm::Host for AppState {
    fn windows(&mut self) -> wasmtime::Result<Vec<wm::Window>> {
        self.require(Capability::Wm, "sora:app/wm")?;
        Ok(self
            .wm()
            .list()
            .into_iter()
            .map(|w| wm::Window {
                id: w.id,
                app: w.app,
                title: w.title,
                focused: w.focused,
            })
            .collect())
    }

    fn focus(&mut self, id: u32) -> wasmtime::Result<Result<(), String>> {
        self.require(Capability::Wm, "sora:app/wm")?;
        Ok(self.wm().focus(id))
    }

    fn screen_size(&mut self) -> wasmtime::Result<(u32, u32)> {
        self.require(Capability::Wm, "sora:app/wm")?;
        Ok(HEADLESS_SCREEN)
    }

    fn desktop(&mut self) -> wasmtime::Result<Result<u32, String>> {
        self.require(Capability::Wm, "sora:app/wm")?;
        let (w, h) = HEADLESS_SCREEN;
        let id = match self.surfaces.create("desktop".into(), w, h) {
            Ok(id) => id,
            Err(e) => return Ok(Err(e)),
        };
        let pid = self.pid;
        let claimed = self.wm().claim_desktop(pid, id);
        if claimed.is_err() {
            self.surfaces.destroy(id);
        }
        Ok(claimed.map(|()| id))
    }
}
