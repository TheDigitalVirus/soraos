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
//!
//! Gráficos (capability `gfx`) e entrada (capability `input`): ver [`gfx`] e
//! [`input`]. O mundo usado é `sora:app/gui-app` (superconjunto de `app`); um
//! app que não chama essas interfaces não as importa.

#[doc(hidden)]
pub mod bindings {
    wit_bindgen::generate!({
        path: "../../wit/sora-app",
        world: "gui-app",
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

/// Superfícies 2D. Requer `capabilities = ["gfx"]`.
pub mod gfx {
    use crate::bindings::sora::app::surface as raw;
    pub use raw::Rect;

    /// Uma superfície (janela) do host. Destruída ao sair de escopo.
    pub struct Surface {
        id: u32,
        width: u32,
        height: u32,
    }

    impl Surface {
        /// Cria uma superfície `width`×`height`.
        pub fn new(title: &str, width: u32, height: u32) -> Result<Self, String> {
            let id = raw::create(title, width, height)?;
            Ok(Self { id, width, height })
        }

        pub fn width(&self) -> u32 {
            self.width
        }

        pub fn height(&self) -> u32 {
            self.height
        }

        /// Buffer BGRA8 zerado do tamanho da superfície.
        pub fn buffer(&self) -> Vec<u8> {
            vec![0; (self.width * self.height * 4) as usize]
        }

        /// Entrega o quadro inteiro (`damage` vazio = superfície toda).
        pub fn present(&self, pixels: &[u8], damage: &[Rect]) -> Result<(), String> {
            raw::present(self.id, pixels, damage)
        }
    }

    impl Drop for Surface {
        fn drop(&mut self) {
            raw::destroy(self.id);
        }
    }
}

/// Eventos de entrada. Requer `capabilities = ["input"]`.
pub mod input {
    pub use crate::bindings::sora::app::input::{Event, EventKind, poll};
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
