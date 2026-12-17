//! `sora:app/settings` na Linux Edition: guarda as preferências num arquivo de texto
//! (`chave=valor`, ver `sora_host_common::settings`) ao lado da pasta pessoal. O sorad não tem
//! compositor nem terminal próprios, então só **guarda**: quem aplica são os apps, ao lerem.
//!
//! Lê o arquivo a cada `get` e regrava a cada `set`, então todos os apps (e execuções) enxergam o
//! mesmo valor.

use std::path::{Path, PathBuf};

use sora_host_common::Capability;
use sora_host_common::settings::Prefs;

use crate::AppState;
use crate::sora::app::settings;

const IFACE: &str = "sora:app/settings";

/// `settings.cfg` ao lado da pasta pessoal padrão (`…/soraos/settings.cfg`).
pub fn default_settings_file() -> PathBuf {
    let home = crate::default_home();
    home.parent().unwrap_or(&home).join("settings.cfg")
}

fn load(path: &Path) -> Prefs {
    std::fs::read_to_string(path).map(|t| Prefs::from_text(&t)).unwrap_or_default()
}

fn save(path: &Path, prefs: &Prefs) -> Result<(), String> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| format!("não foi possível gravar as preferências: {e}"))?;
    }
    // Grava num temporário e renomeia: nunca deixa o arquivo pela metade.
    let tmp = path.with_extension("tmp");
    std::fs::write(&tmp, prefs.to_text())
        .and_then(|()| std::fs::rename(&tmp, path))
        .map_err(|e| format!("não foi possível gravar as preferências: {e}"))
}

impl settings::Host for AppState {
    fn get(&mut self, key: String) -> wasmtime::Result<String> {
        self.require(Capability::Settings, IFACE)?;
        Ok(load(&self.ctx.settings_file).get(&key).unwrap_or_default())
    }

    fn set(&mut self, key: String, value: String) -> wasmtime::Result<Result<(), String>> {
        self.require(Capability::Settings, IFACE)?;
        let path = self.ctx.settings_file.clone();
        let mut prefs = load(&path);
        Ok(prefs.set(&key, &value).and_then(|()| save(&path, &prefs)))
    }
}
