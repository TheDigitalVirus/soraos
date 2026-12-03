//! SDK para apps SORAOS.
//!
//! ```ignore
//! use sora_sdk::{App, log};
//!
//! struct Hello;
//!
//! impl App for Hello {
//!     fn run() -> Result<(), String> {
//!         log::info("olá, SORAOS!");
//!         Ok(())
//!     }
//! }
//!
//! sora_sdk::export_app!(Hello);
//! ```
//!
//! Compile com `cargo build --target wasm32-unknown-unknown --release` e
//! transforme em componente com `cargo xtask app <nome>`.

#[doc(hidden)]
pub mod bindings {
    wit_bindgen::generate!({
        path: "../../wit/sora-app",
        world: "app",
        pub_export_macro: true,
        export_macro_name: "export_app",
        default_bindings_module: "sora_sdk::bindings",
    });
}

/// Trait que todo app implementa.
pub use bindings::Guest as App;

/// Registra o tipo que implementa [`App`] como ponto de entrada do componente.
pub use bindings::export_app;

/// Informações do host (edição, versão da ABI, nome do app).
pub mod host {
    pub use crate::bindings::sora::app::host::{Edition, Info, get_info as info};
}

/// Log. Requer `capabilities = ["log"]` no `app.toml`.
pub mod log {
    pub use crate::bindings::sora::app::log::Level;
    use crate::bindings::sora::app::log::log;

    pub fn trace(msg: &str) {
        log(Level::Trace, msg)
    }
    pub fn debug(msg: &str) {
        log(Level::Debug, msg)
    }
    pub fn info(msg: &str) {
        log(Level::Info, msg)
    }
    pub fn warn(msg: &str) {
        log(Level::Warn, msg)
    }
    pub fn error(msg: &str) {
        log(Level::Error, msg)
    }
}
