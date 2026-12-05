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
//!
//! Sem capability (subconjunto WASI 0.2, A1c): [`env`] (argumentos e ambiente),
//! [`time`] (relógios), [`random`] e [`process::exit`].
//!
//! Terminal (capability `term`) e arquivos na pasta pessoal (capability `fs`):
//! [`term`] (com [`println!`]/[`print!`]) e [`fs`].

#[doc(hidden)]
pub mod bindings {
    wit_bindgen::generate!({
        path: "../../wit/sora-app",
        world: "gui-app",
        pub_export_macro: true,
        export_macro_name: "export_app",
        default_bindings_module: "sora_sdk::bindings",
        // Gera também as interfaces WASI do mundo (A1c).
        generate_all,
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

        /// Superfície já criada pelo host (ex.: a área de trabalho do `wm`).
        pub(crate) fn from_raw(id: u32, width: u32, height: u32) -> Self {
            Self { id, width, height }
        }

        pub fn width(&self) -> u32 {
            self.width
        }

        /// Identificador (o `surface` dos eventos de entrada).
        pub fn id(&self) -> u32 {
            self.id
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
    pub use crate::bindings::sora::app::input::{Event, EventKind, poll, wait};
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

/// Argumentos e ambiente (`wasi:cli/environment`). `args()[0]` é o nome do app.
pub mod env {
    use crate::bindings::wasi::cli::environment as raw;

    pub fn args() -> Vec<String> {
        raw::get_arguments()
    }

    pub fn vars() -> Vec<(String, String)> {
        raw::get_environment()
    }

    pub fn var(name: &str) -> Option<String> {
        vars().into_iter().find(|(k, _)| k == name).map(|(_, v)| v)
    }

    /// Edição que executa o app (`"linux"` ou `"core"`), pela variável `SORA_EDITION`.
    pub fn edition() -> Option<String> {
        var("SORA_EDITION")
    }
}

/// Relógios (`wasi:clocks`).
pub mod time {
    use crate::bindings::wasi::clocks::{monotonic_clock, wall_clock};

    /// Instante monotônico em nanossegundos (origem arbitrária; só serve para medir intervalos).
    pub fn monotonic_ns() -> u64 {
        monotonic_clock::now()
    }

    /// Resolução do relógio monotônico, em nanossegundos.
    pub fn resolution_ns() -> u64 {
        monotonic_clock::resolution()
    }

    /// (segundos, nanossegundos) desde 1970-01-01 UTC.
    pub fn wall() -> (u64, u32) {
        let d = wall_clock::now();
        (d.seconds, d.nanoseconds)
    }
}

/// Aleatório criptograficamente seguro (`wasi:random/random`).
pub mod random {
    use crate::bindings::wasi::random::random as raw;

    pub fn bytes(len: usize) -> Vec<u8> {
        raw::get_random_bytes(len as u64)
    }

    pub fn u64() -> u64 {
        raw::get_random_u64()
    }
}

/// Encerramento do app (`wasi:cli/exit`).
pub mod process {
    use crate::bindings::wasi::cli::exit as raw;

    /// Encerra o app agora: código 0 = sucesso; outro = erro
    /// ("o app saiu com código N").
    pub fn exit(code: u8) -> ! {
        raw::exit_with_code(code);
        unreachable!("wasi:cli/exit não retorna")
    }
}

/// Terminal de texto. Requer `capabilities = ["term"]`.
pub mod term {
    use crate::bindings::sora::app::term as raw;

    pub fn write(text: &str) {
        raw::write(text)
    }

    /// (colunas, linhas).
    pub fn size() -> (u32, u32) {
        raw::size()
    }

    /// Espera uma linha digitada (sem `\n`); `None` = fim da entrada.
    pub fn read_line() -> Option<String> {
        raw::read_line()
    }

    pub use raw::{Key, KeyCode};

    /// Espera uma tecla, sem eco; `None` = fim da entrada.
    pub fn read_key() -> Option<Key> {
        raw::read_key()
    }

    /// Sequências ANSI aceitas pelas duas edições (ver `sora:app/term`).
    pub mod ansi {
        pub const CLEAR: &str = "\x1b[2J";
        pub const HOME: &str = "\x1b[H";
        pub const CLEAR_LINE: &str = "\x1b[K";
        pub const INVERSE: &str = "\x1b[7m";
        pub const RESET: &str = "\x1b[0m";
        pub const HIDE_CURSOR: &str = "\x1b[?25l";
        pub const SHOW_CURSOR: &str = "\x1b[?25h";

        /// Move o cursor (linha e coluna a partir de 1).
        pub fn goto(row: u32, col: u32) -> String {
            format!("\x1b[{row};{col}H")
        }
    }
}

/// Escreve no terminal (`sora:app/term`), sem quebra de linha.
#[macro_export]
macro_rules! print {
    ($($t:tt)*) => { $crate::term::write(&::std::format!($($t)*)) };
}

/// Escreve uma linha no terminal (`sora:app/term`).
#[macro_export]
macro_rules! println {
    () => { $crate::term::write("\n") };
    ($($t:tt)*) => { $crate::term::write(&::std::format!("{}\n", ::std::format_args!($($t)*))) };
}

/// Arquivos na pasta pessoal do usuário. Requer `capabilities = ["fs"]`.
///
/// Caminhos com nomes 8.3 em minúsculas (`notas/hoje.txt`); `""` ou `/` é a
/// raiz da pasta pessoal.
pub mod fs {
    use crate::bindings::sora::app::fs as raw;
    pub use raw::DirEntry;

    pub fn read(path: &str) -> Result<Vec<u8>, String> {
        raw::read(path)
    }

    pub fn read_to_string(path: &str) -> Result<String, String> {
        String::from_utf8(read(path)?).map_err(|_| format!("não é texto UTF-8: {path}"))
    }

    pub fn write(path: &str, data: &[u8]) -> Result<(), String> {
        raw::write(path, data)
    }

    pub fn list(path: &str) -> Result<Vec<DirEntry>, String> {
        raw::list_dir(path)
    }

    pub fn mkdir(path: &str) -> Result<(), String> {
        raw::mkdir(path)
    }

    pub fn remove(path: &str) -> Result<(), String> {
        raw::remove(path)
    }
}

/// Executar outros apps. Requer `capabilities = ["proc"]`.
pub mod proc {
    use crate::bindings::sora::app::proc as raw;

    /// Executa o app `name` até o fim, no mesmo terminal. `Err` traz o motivo
    /// ("app não encontrado: x", "o app saiu com código 1", ...).
    pub fn run(name: &str, args: &[&str]) -> Result<(), String> {
        let args: Vec<String> = args.iter().map(|s| s.to_string()).collect();
        raw::run(name, &args)
    }

    /// Apps instalados, em ordem alfabética.
    pub fn list() -> Vec<String> {
        raw::list_apps()
    }

    /// Inicia o app `name` **sem esperar** (A4a), passando pontas de canal
    /// (que deixam de ser deste app). Devolve o identificador para [`wait`].
    pub fn spawn(name: &str, args: &[&str], ends: &[u32]) -> Result<u32, String> {
        let args: Vec<String> = args.iter().map(|s| s.to_string()).collect();
        raw::spawn(name, &args, ends)
    }

    /// Espera até `timeout_ms` o filho terminar: `None` = ainda rodando.
    pub fn wait(pid: u32, timeout_ms: u32) -> Option<Result<(), String>> {
        raw::wait(pid, timeout_ms)
    }
}

/// Gerência de janelas (A4b): para o desktop shell. Requer
/// `capabilities = ["wm"]`.
pub mod wm {
    use crate::bindings::sora::app::wm as raw;
    pub use raw::Window;

    /// Janelas abertas, de trás para a frente (a última tem o foco).
    pub fn windows() -> Vec<Window> {
        raw::windows()
    }

    pub fn focus(id: u32) -> Result<(), String> {
        raw::focus(id)
    }

    /// (largura, altura) da tela.
    pub fn screen_size() -> (u32, u32) {
        raw::screen_size()
    }

    /// Cria a área de trabalho (superfície do tamanho da tela, atrás de tudo).
    /// Os eventos dela chegam por `input` com `surface` = `Surface::id()`.
    pub fn desktop() -> Result<crate::gfx::Surface, String> {
        let (w, h) = raw::screen_size();
        let id = raw::desktop()?;
        Ok(crate::gfx::Surface::from_raw(id, w, h))
    }
}

/// Canais entre apps (A4a). Requer `capabilities = ["ipc"]`.
pub mod ipc {
    use crate::bindings::sora::app::ipc as raw;

    /// Cria um canal: as duas pontas.
    pub fn channel() -> Result<(u32, u32), String> {
        raw::channel()
    }

    pub fn send(end: u32, msg: &[u8]) -> Result<(), String> {
        raw::send(end, msg)
    }

    /// `Ok(None)` = nada em `timeout_ms`; `Err("canal fechado")` = acabou.
    pub fn recv(end: u32, timeout_ms: u32) -> Result<Option<Vec<u8>>, String> {
        raw::recv(end, timeout_ms)
    }

    pub fn close(end: u32) {
        raw::close(end)
    }

    /// Pontas recebidas de quem iniciou este app.
    pub fn inherited() -> Vec<u32> {
        raw::inherited()
    }
}

/// Leitura de discos crus (setores de 512 bytes). Requer `capabilities = ["storage"]`.
/// Somente leitura.
pub mod storage {
    use crate::bindings::sora::app::storage as raw;
    pub use raw::DiskInfo;

    pub const SECTOR: u64 = 512;

    pub fn disks() -> Vec<DiskInfo> {
        raw::disks()
    }

    /// `count` setores (1..=256) a partir de `lba`.
    pub fn read(disk: u32, lba: u64, count: u32) -> Result<Vec<u8>, String> {
        raw::read(disk, lba, count)
    }
}
