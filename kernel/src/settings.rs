//! Preferências do usuário (`sora:app/settings`): tema, layout do teclado, fuso e relógio de 24 h.
//!
//! O kernel guarda o valor (`host_common::settings::Prefs`), grava em `/data/settings.cfg` quando há
//! disco de dados e **aplica**: manda o tema/fuso/relógio ao compositor (`compd`) e troca o layout
//! que traduz teclas para o terminal.

use spin::Mutex;

use sora_host_common::settings::{Language, Layout, Prefs};

/// Onde as preferências ficam gravadas (só existe com o disco de dados montado).
const FILE: &str = "/data/settings.cfg";

static PREFS: Mutex<Prefs> = Mutex::new(Prefs { dark: true, layout: Layout::Us, utc_offset_min: 0, clock_24h: true, language: Language::PtBr });

/// Lê `/data/settings.cfg` (se houver) e aplica. Chamar depois de montar o disco de dados.
pub fn load() {
    let loaded = crate::fs::vfs::read(FILE)
        .ok()
        .and_then(|b| core::str::from_utf8(&b).ok().map(Prefs::from_text));
    if let Some(p) = loaded {
        *PREFS.lock() = p;
        crate::kprintln!("settings: carregadas de {FILE} ({})", p.to_text().replace('\n', " "));
    }
    apply();
}

pub fn current() -> Prefs {
    *PREFS.lock()
}

/// Valor de `key` como texto (vazio se a chave não existe).
pub fn get(key: &str) -> alloc::string::String {
    PREFS.lock().get(key).unwrap_or_default()
}

/// Altera, grava (melhor esforço) e aplica.
pub fn set(key: &str, value: &str) -> Result<(), alloc::string::String> {
    let text = {
        let mut p = PREFS.lock();
        p.set(key, value)?;
        p.to_text()
    };
    // Sem disco de dados (boot só com ramdisk) a preferência vale até o desligamento.
    let _ = crate::fs::vfs::write(FILE, text.as_bytes());
    apply();
    Ok(())
}

/// Troca o valor sem gravar nem validar duas vezes (para os gates restaurarem o estado).
#[cfg(test)]
pub fn replace(p: Prefs) {
    *PREFS.lock() = p;
    apply();
}

/// Aplica as preferências atuais: layout das teclas e compositor.
pub fn apply() {
    let p = current();
    crate::input::set_layout(p.layout);
    crate::compd::send_settings(p.dark, p.utc_offset_min, p.clock_24h);
}
