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

        /// Muda o tamanho da superfície (depois do evento `resize`) e devolve um buffer BGRA8
        /// zerado do tamanho novo. Descarta o conteúdo e o swapchain anteriores.
        pub fn resize(&mut self, width: u32, height: u32) -> Result<Vec<u8>, String> {
            raw::resize(self.id, width, height)?;
            self.width = width;
            self.height = height;
            Ok(self.buffer())
        }

        /// Cria o swapchain (ADR-024) com `count` buffers (2..=4).
        pub fn create_swapchain(&self, count: u32) -> Result<(), String> {
            raw::create_swapchain(self.id, count)
        }

        /// Buffer livre para escrever, ou `None` se todos estão em uso.
        pub fn acquire_next(&self) -> Result<Option<u32>, String> {
            raw::acquire_next(self.id)
        }

        /// Escreve `data` no buffer adquirido, a partir do byte `offset`.
        pub fn write_buffer(&self, buffer: u32, offset: u32, data: &[u8]) -> Result<(), String> {
            raw::write_buffer(self.id, buffer, offset, data)
        }

        /// Entrega o buffer (`damage` vazio = superfície toda); o que estava em
        /// exibição volta a ficar livre.
        pub fn commit(&self, buffer: u32, damage: &[Rect]) -> Result<(), String> {
            raw::commit(self.id, buffer, damage)
        }

        /// Como `commit`, mas o compositor só usa o buffer depois que `acquire` for
        /// sinalizado (ver [`Fence`]).
        pub fn commit_fenced(
            &self,
            buffer: u32,
            damage: &[Rect],
            acquire: &Fence,
        ) -> Result<(), String> {
            raw::commit_fenced(self.id, buffer, damage, acquire.0)
        }

        /// Próximo buffer que o compositor liberou, ou `None`.
        pub fn poll_release(&self) -> Result<Option<u32>, String> {
            raw::poll_release(self.id)
        }
    }

    /// Fence de CPU: sinalize quando terminar de escrever o buffer.
    pub struct Fence(u32);

    impl Fence {
        pub fn new() -> Result<Self, String> {
            raw::create_fence().map(Self)
        }

        pub fn signal(&self) -> Result<(), String> {
            raw::signal_fence(self.0)
        }

        pub fn is_signaled(&self) -> Result<bool, String> {
            raw::fence_signaled(self.0)
        }
    }

    impl Drop for Fence {
        fn drop(&mut self) {
            raw::destroy_fence(self.0);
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

/// Entrada, saída e erro padrão (`wasi:cli/stdin|stdout|stderr`, ADR-028). Requer
/// `capabilities = ["term"]`.
///
/// Num terminal, a saída vai para a tela e a entrada é a linha digitada; num pipe
/// (`proc::spawn_io`) ou redirecionamento, são os fluxos ligados pelo pai.
pub mod cli {
    use crate::bindings::wasi::cli::{stderr, stdin, stdout};
    use crate::bindings::wasi::io::streams::StreamError;

    /// Quanto pedir por leitura.
    const CHUNK: u64 = 4096;

    /// Próximo pedaço da entrada padrão; `None` = fim da entrada.
    pub fn read_chunk() -> Option<Vec<u8>> {
        let s = stdin::get_stdin();
        match s.blocking_read(CHUNK) {
            Ok(d) if d.is_empty() => None,
            Ok(d) => Some(d),
            Err(StreamError::Closed) | Err(StreamError::LastOperationFailed(_)) => None,
        }
    }

    /// Escreve `bytes` em `fd`: 1 = saída padrão, outro = erro padrão. Devolve `false`
    /// se o destino fechou (ex.: `head` já leu o que queria).
    pub fn write(fd: u8, bytes: &[u8]) -> bool {
        let out = if fd == 1 { stdout::get_stdout() } else { stderr::get_stderr() };
        for part in bytes.chunks(4096) {
            if out.blocking_write_and_flush(part).is_err() {
                return false;
            }
        }
        true
    }
}

/// Escreve na saída padrão (`wasi:cli/stdout`), sem quebra de linha. Num terminal é a tela;
/// num pipe ou redirecionamento, o fluxo ligado pelo pai.
#[macro_export]
macro_rules! out {
    ($($t:tt)*) => { { $crate::cli::write(1, ::std::format!($($t)*).as_bytes()); } };
}

/// Escreve uma linha na saída padrão.
#[macro_export]
macro_rules! outln {
    () => { { $crate::cli::write(1, b"\n"); } };
    ($($t:tt)*) => { { $crate::cli::write(1, ::std::format!("{}\n", ::std::format_args!($($t)*)).as_bytes()); } };
}

/// Escreve uma linha no erro padrão (`wasi:cli/stderr`).
#[macro_export]
macro_rules! errln {
    ($($t:tt)*) => { { $crate::cli::write(2, ::std::format!("{}\n", ::std::format_args!($($t)*)).as_bytes()); } };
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

    /// Muda o diretório de trabalho (herdado pelos apps que este iniciar).
    pub fn chdir(path: &str) -> Result<(), String> {
        raw::chdir(path)
    }

    /// Diretório de trabalho atual (`/` = raiz da pasta pessoal).
    pub fn getcwd() -> String {
        raw::getcwd()
    }

    pub fn mkdir(path: &str) -> Result<(), String> {
        raw::mkdir(path)
    }

    pub fn remove(path: &str) -> Result<(), String> {
        raw::remove(path)
    }

    /// Renomeia ou move (arquivo ou pasta) dentro da pasta pessoal; um arquivo de destino é
    /// substituído. Passa pelo `sora:app/sysinfo`, então exige também a capability `sysinfo`.
    pub fn rename(from: &str, to: &str) -> Result<(), String> {
        let abs = |p: &str| -> String {
            let joined = if p.starts_with('/') { p.to_string() } else { format!("{}/{}", getcwd(), p) };
            let parts: Vec<&str> = joined.split('/').filter(|c| !c.is_empty() && *c != ".").collect();
            format!("{}/{}", crate::sysinfo::HOME, parts.join("/"))
        };
        crate::sysinfo::rename(&abs(from), &abs(to))
    }
}

/// Arquivos com handles e direitos (H1). Requer `capabilities = ["fs"]`.
///
/// ```ignore
/// let f = sora_sdk::file::File::open("notas.txt", file::READ | file::WRITE, true)?;
/// f.write_at(0, b"oi")?;
/// let ro = f.dup(file::READ)?; // só leitura; `ro.write_at(..)` dá erro
/// ```
pub mod file {
    use crate::bindings::sora::app::handle as raw;

    pub const READ: u32 = 1;
    pub const WRITE: u32 = 2;
    pub const DUP: u32 = 4;
    /// Pode ser enviado a outro app com [`crate::ipc::send_file`].
    pub const TRANSFER: u32 = 8;

    /// Handle de arquivo; fecha ao sair de escopo.
    pub struct File(u32);

    impl File {
        pub(crate) fn raw(&self) -> u32 {
            self.0
        }

        pub(crate) fn from_raw(h: u32) -> File {
            File(h)
        }

        /// Abre `path` com `rights` (soma de [`READ`], [`WRITE`], [`DUP`]).
        pub fn open(path: &str, rights: u32, create: bool) -> Result<File, String> {
            raw::open(path, rights, create).map(File)
        }

        pub fn read_at(&self, offset: u64, len: u32) -> Result<Vec<u8>, String> {
            raw::read(self.0, offset, len)
        }

        pub fn write_at(&self, offset: u64, data: &[u8]) -> Result<u32, String> {
            raw::write(self.0, offset, data)
        }

        pub fn size(&self) -> Result<u32, String> {
            raw::size(self.0)
        }

        /// Novo handle com os direitos `rights` que este tem (nunca mais).
        pub fn dup(&self, rights: u32) -> Result<File, String> {
            raw::dup(self.0, rights).map(File)
        }
    }

    impl Drop for File {
        fn drop(&mut self) {
            let _ = raw::close(self.0);
        }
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

    /// Como [`spawn`], ligando a entrada, a saída e o erro padrão do filho a pontas de canal
    /// (pipe, ADR-028): cada ponta passa para o filho, que usa `wasi:cli/stdin|stdout|stderr`.
    pub fn spawn_io(
        name: &str,
        args: &[&str],
        ends: &[u32],
        stdin: Option<u32>,
        stdout: Option<u32>,
        stderr: Option<u32>,
    ) -> Result<u32, String> {
        let args: Vec<String> = args.iter().map(|s| s.to_string()).collect();
        raw::spawn_io(name, &args, ends, raw::StdioEnds { stdin, stdout, stderr })
    }

    /// Espera até `timeout_ms` o filho terminar: `None` = ainda rodando.
    pub fn wait(pid: u32, timeout_ms: u32) -> Option<Result<(), String>> {
        raw::wait(pid, timeout_ms)
    }

    /// Como [`wait`], com o código de saída (0 = ok; `exit-with-code(n)` = n;
    /// outro erro = 1) e a mensagem de erro, se houver (ADR-028).
    pub fn wait_code(pid: u32, timeout_ms: u32) -> Option<(u8, Option<String>)> {
        raw::wait_code(pid, timeout_ms).map(|s| (s.code, s.message))
    }

    /// Encerra um filho iniciado com [`spawn`] (I0). Depois, [`wait`] devolve
    /// `Err("o app foi encerrado")`. Só pede `proc`.
    pub fn kill(job: u32) -> Result<(), String> {
        raw::kill(job)
    }

    /// Encerra qualquer app pelo `pid` de [`crate::sysinfo::procs`] (I0). Exige
    /// `capabilities = ["proc", "proc-admin"]`; só existe no SORAOS Core.
    pub fn kill_pid(pid: u32) -> Result<(), String> {
        raw::kill_pid(pid)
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

    /// Passa `file` para a outra ponta com os direitos `rights` que ele tem (nunca mais). Exige
    /// que `file` tenha [`crate::file::TRANSFER`] e as capabilities `ipc` e `fs`.
    pub fn send_file(end: u32, file: &crate::file::File, rights: u32) -> Result<(), String> {
        raw::send_handle(end, file.raw(), rights)
    }

    /// Direitos de superfície (`send_surface`): apresentar, destruir a janela do dono, passar adiante.
    pub const SURFACE_PRESENT: u32 = 1;
    pub const SURFACE_DESTROY: u32 = 2;
    pub const SURFACE_TRANSFER: u32 = 4;

    /// Passa a superfície `surface` para a outra ponta com os direitos `rights` (nunca mais que os
    /// que você tem). Só no SORAOS Core; exige `ipc` e `gfx`.
    pub fn send_surface(end: u32, surface: u32, rights: u32) -> Result<(), String> {
        raw::send_surface(end, surface, rights)
    }

    /// Espera uma superfície vinda da outra ponta e devolve o id local, que vale em
    /// `surface::present`/`destroy` conforme os direitos. `Ok(None)` = nada em `timeout_ms`.
    pub fn recv_surface(end: u32, timeout_ms: u32) -> Result<Option<u32>, String> {
        raw::recv_surface(end, timeout_ms)
    }

    /// Espera um arquivo vindo da outra ponta. `Ok(None)` = nada em `timeout_ms`.
    pub fn recv_file(end: u32, timeout_ms: u32) -> Result<Option<crate::file::File>, String> {
        raw::recv_handle(end, timeout_ms).map(|h| h.map(crate::file::File::from_raw))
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

    /// Grava 1..=256 setores inteiros a partir de `lba` (capabilities `storage` e `disk-write`).
    pub fn write(disk: u32, lba: u64, data: &[u8]) -> Result<(), String> {
        raw::write(disk, lba, data)
    }
}

/// Atualização do sistema (C9b, só no SORAOS Core). Requer
/// `capabilities = ["update"]`.
///
/// ```ignore
/// use sora_sdk::update;
/// let st = update::status()?;          // slot, geração, à espera
/// let i = update::install("http://servidor/sysimg.img")?;  // próximo boot
/// ```
pub mod update {
    use crate::bindings::sora::app::update as raw;
    pub use raw::{BootStatus, Installed};

    pub fn status() -> Result<BootStatus, String> {
        raw::status()
    }

    /// Baixa, confere (assinatura, hashes, geração) e grava no slot inativo.
    pub fn install(url: &str) -> Result<Installed, String> {
        raw::install(url)
    }

    /// Confere o índice assinado do canal (arquivo `os-<canal>`): `canal geração tamanho sha256
    /// arquivo novo|atual`.
    pub fn check(channel: &str, index: &[u8]) -> Result<String, String> {
        raw::check(channel, index)
    }

    /// Arquivos do índice assinado do canal: `nome tamanho sha256 arquivo` por linha.
    pub fn files(channel: &str, index: &[u8]) -> Result<String, String> {
        raw::files(channel, index)
    }

    /// Começa a receber uma imagem de `size` bytes.
    pub fn image_begin(size: u64) -> Result<(), String> {
        raw::image_begin(size)
    }

    /// Anexa um pedaço da imagem, na ordem.
    pub fn image_write(data: &[u8]) -> Result<(), String> {
        raw::image_write(data)
    }

    /// Confere a imagem inteira e grava no slot inativo (vale no próximo boot).
    pub fn image_commit() -> Result<Installed, String> {
        raw::image_commit()
    }
}

/// Rede (`sora:app/net`, ADR-032). Requer `capabilities = ["net"]`. Tudo é síncrono e com prazo
/// em milissegundos; só IPv4.
///
/// ```ignore
/// use sora_sdk::net;
/// let mut s = net::Stream::connect("exemplo.com", 80, 5000)?;
/// s.write_all(b"GET / HTTP/1.0\r\n\r\n")?;
/// let parte = s.read(4096, 5000)?;   // vazio = o outro lado fechou
/// ```
pub mod net {
    use crate::bindings::sora::app::net as raw;
    pub use raw::{Datagram, LinkInfo};

    /// As funções cruas da interface (por número de socket), para quem monta a sua abstração.
    pub mod calls {
        pub use crate::bindings::sora::app::net::{
            close, tcp_accept, tcp_connect, tcp_listen, tcp_recv, tcp_send, trust_roots, udp_bind,
            udp_recv_from, udp_send_to,
        };
    }

    pub fn link() -> Result<LinkInfo, String> {
        raw::link()
    }

    pub fn resolve(name: &str, timeout_ms: u32) -> Result<String, String> {
        raw::resolve(name, timeout_ms)
    }

    /// Raízes de confiança do sistema para o TLS (arquivo `roots.bin`; ver `sora-tls`).
    pub fn trust_roots() -> Result<Vec<u8>, String> {
        raw::trust_roots()
    }

    /// Eco; devolve o tempo de ida e volta em ms.
    pub fn ping(host: &str, timeout_ms: u32) -> Result<u32, String> {
        raw::ping(host, timeout_ms)
    }

    /// Conexão TCP; fecha ao ser descartada.
    pub struct Stream(u32);

    impl Stream {
        pub fn connect(host: &str, port: u16, timeout_ms: u32) -> Result<Stream, String> {
            raw::tcp_connect(host, port, timeout_ms).map(Stream)
        }

        /// Envia uma parte; devolve quantos bytes foram aceitos.
        pub fn write(&mut self, data: &[u8]) -> Result<usize, String> {
            raw::tcp_send(self.0, data).map(|n| n as usize)
        }

        /// Envia tudo (várias chamadas se preciso).
        pub fn write_all(&mut self, mut data: &[u8]) -> Result<(), String> {
            while !data.is_empty() {
                let n = self.write(data)?;
                if n == 0 {
                    return Err("conexão encerrada pelo outro lado".into());
                }
                data = &data[n..];
            }
            Ok(())
        }

        /// Até `max` bytes; lista vazia = fim do fluxo; `tempo esgotado` = nada chegou a tempo.
        pub fn read(&mut self, max: usize, timeout_ms: u32) -> Result<Vec<u8>, String> {
            raw::tcp_recv(self.0, max as u32, timeout_ms)
        }
    }

    impl Drop for Stream {
        fn drop(&mut self) {
            raw::close(self.0);
        }
    }

    /// Socket de escuta TCP.
    pub struct Listener(u32);

    impl Listener {
        pub fn bind(port: u16) -> Result<Listener, String> {
            raw::tcp_listen(port).map(Listener)
        }

        pub fn accept(&self, timeout_ms: u32) -> Result<Stream, String> {
            raw::tcp_accept(self.0, timeout_ms).map(Stream)
        }
    }

    impl Drop for Listener {
        fn drop(&mut self) {
            raw::close(self.0);
        }
    }

    /// Socket UDP.
    pub struct Udp(u32);

    impl Udp {
        pub fn bind(port: u16) -> Result<Udp, String> {
            raw::udp_bind(port).map(Udp)
        }

        pub fn send_to(&self, host: &str, port: u16, data: &[u8]) -> Result<usize, String> {
            raw::udp_send_to(self.0, host, port, data).map(|n| n as usize)
        }

        pub fn recv_from(&self, max: usize, timeout_ms: u32) -> Result<Datagram, String> {
            raw::udp_recv_from(self.0, max as u32, timeout_ms)
        }
    }

    impl Drop for Udp {
        fn drop(&mut self) {
            raw::close(self.0);
        }
    }
}

/// GPU (A5): subconjunto do WebGPU com shaders WGSL. Requer
/// `capabilities = ["gpu"]` (e `gfx` para mostrar numa superfície).
///
/// ```ignore
/// use sora_sdk::gpu;
/// gpu::request_device()?;
/// let shader = gpu::create_shader_module(WGSL)?;
/// let tex = gpu::create_texture(256, 192, gpu::TextureFormat::Bgra8unorm)?;
/// // ... pipeline, buffers ...
/// let mut pass = gpu::RenderPass::begin(tex, Some(gpu::Color { r: 0.0, g: 0.0, b: 0.0, a: 1.0 }), None)?;
/// pass.set_pipeline(pipeline)?;
/// pass.draw(3, 1, 0, 0)?;
/// pass.finish()?;
/// gpu::present(tex, &surface)?;
/// ```
pub mod gpu {
    use crate::bindings::sora::app::webgpu as raw;
    pub use raw::{
        BindEntry, Color, CompareFunction, CullMode, IndexFormat, PipelineFlags, PipelineState,
        PrimitiveTopology, TextureFormat, VertexAttribute, VertexBufferLayout, VertexFormat,
        create_bind_group, create_buffer, create_render_pipeline, create_shader_module,
        create_texture, destroy, read_texture, request_device, write_buffer,
    };

    /// Bits de uso de buffer (os mesmos do WebGPU).
    pub mod usage {
        pub const COPY_DST: u32 = 0x0008;
        pub const INDEX: u32 = 0x0010;
        pub const VERTEX: u32 = 0x0020;
        pub const UNIFORM: u32 = 0x0040;
        pub const STORAGE: u32 = 0x0080;
    }

    /// Bytes little-endian de uma lista de `f32` (vértices, uniforms).
    pub fn f32_bytes(v: &[f32]) -> Vec<u8> {
        v.iter().flat_map(|x| x.to_le_bytes()).collect()
    }

    /// Buffer criado já com o conteúdo (`usage` ganha `COPY_DST`).
    pub fn buffer_with(data: &[u8], usage: u32) -> Result<u32, String> {
        let id = create_buffer(data.len() as u64, usage | usage::COPY_DST)?;
        write_buffer(id, 0, data)?;
        Ok(id)
    }

    /// Mostra a textura de cor numa superfície do mesmo tamanho.
    pub fn present(texture: u32, surface: &crate::gfx::Surface) -> Result<(), String> {
        raw::present(texture, surface.id())
    }

    /// Uma render pass num encoder novo; [`RenderPass::finish`] fecha e
    /// executa (`submit`).
    pub struct RenderPass {
        encoder: u32,
    }

    impl RenderPass {
        /// `depth`: (textura `depth32float`, limpar com) — `None` = sem profundidade.
        pub fn begin(
            color: u32,
            clear: Option<Color>,
            depth: Option<(u32, Option<f32>)>,
        ) -> Result<Self, String> {
            let encoder = raw::create_command_encoder()?;
            let (dt, cd) = match depth {
                Some((t, c)) => (Some(t), c),
                None => (None, None),
            };
            raw::begin_render_pass(encoder, color, clear, dt, cd)?;
            Ok(Self { encoder })
        }
        pub fn set_pipeline(&mut self, pipeline: u32) -> Result<(), String> {
            raw::set_pipeline(self.encoder, pipeline)
        }
        pub fn set_bind_group(&mut self, index: u32, group: u32) -> Result<(), String> {
            raw::set_bind_group(self.encoder, index, group)
        }
        pub fn set_vertex_buffer(&mut self, slot: u32, buffer: u32) -> Result<(), String> {
            raw::set_vertex_buffer(self.encoder, slot, buffer, 0)
        }
        pub fn set_index_buffer(&mut self, buffer: u32, format: IndexFormat) -> Result<(), String> {
            raw::set_index_buffer(self.encoder, buffer, format, 0)
        }
        pub fn draw(
            &mut self,
            vertices: u32,
            instances: u32,
            first: u32,
            first_instance: u32,
        ) -> Result<(), String> {
            raw::draw(self.encoder, vertices, instances, first, first_instance)
        }
        pub fn draw_indexed(
            &mut self,
            indices: u32,
            instances: u32,
            first: u32,
            base_vertex: i32,
        ) -> Result<(), String> {
            raw::draw_indexed(self.encoder, indices, instances, first, base_vertex, 0)
        }
        /// Fecha a passada e executa tudo.
        pub fn finish(self) -> Result<(), String> {
            raw::end_render_pass(self.encoder)?;
            raw::submit(self.encoder)
        }
    }
}

/// Preferências do usuário (`sora:app/settings`). Requer `capabilities = ["settings"]`.
///
/// Chaves: `theme` (`dark`/`light`), `layout` (`us`/`br-abnt2`), `utc-offset` (minutos a leste de
/// UTC) e `clock-24h` (`true`/`false`). O valor é o mesmo nas duas edições; o Core também aplica
/// (tema do compositor, teclas do terminal).
///
/// ```ignore
/// let tema = settings::get("theme");       // "dark"
/// settings::set("theme", "light")?;        // erro se o valor for inválido
/// ```
/// Pacotes instalados pelo usuário (`sora:app/pkg`, I4b; capability `pkg`, só o app `pkg`).
/// Quem baixa é o app; o host confere assinatura, hashes e política antes de gravar.
pub mod pkg {
    use crate::bindings::sora::app::pkg as raw;

    /// Confere o índice baixado; devolve `canal geração` e uma linha por pacote.
    pub fn index(data: &[u8]) -> Result<String, String> {
        raw::index(data)
    }

    /// Confere e instala o `.sorapkg` baixado; devolve `nome versão`.
    pub fn install(name: &str, data: &[u8]) -> Result<String, String> {
        raw::install(name, data)
    }

    /// Instalados: `nome versão` por linha.
    pub fn installed() -> String {
        raw::installed()
    }

    pub fn remove(name: &str) -> Result<(), String> {
        raw::remove(name)
    }
}

/// Desligar o computador (`sora:app/power`, ADR-042). Requer a capability `power`.
pub mod power {
    use crate::bindings::sora::app::power as raw;

    /// Pede o desligamento; erro se a edição não desliga a máquina.
    pub fn off() -> Result<(), String> {
        raw::off()
    }
}

pub mod settings {
    use crate::bindings::sora::app::settings as raw;

    /// Valor de `key` (vazio se a chave não existe).
    pub fn get(key: &str) -> String {
        raw::get(key)
    }

    pub fn set(key: &str, value: &str) -> Result<(), String> {
        raw::set(key, value)
    }
}

/// Árvore do sistema (somente leitura, menos a pasta pessoal `/data/home`), volumes e
/// estatísticas (`sora:app/sysinfo`, ADR-026). Requer a capability `sysinfo`.
pub mod sysinfo {
    use crate::bindings::sora::app::sysinfo as raw;

    pub use raw::{Entry, ProcInfo, Stats, Volume};

    /// Pasta pessoal na árvore do sistema.
    pub const HOME: &str = "/data/home";

    pub fn list(path: &str) -> Result<Vec<Entry>, String> {
        raw::list(path)
    }

    pub fn volume(path: &str) -> Result<Volume, String> {
        raw::volume_info(path)
    }

    /// Só dentro de [`HOME`].
    pub fn rename(from: &str, to: &str) -> Result<(), String> {
        raw::rename(from, to)
    }

    pub fn stats() -> Stats {
        raw::snapshot()
    }

    pub fn procs() -> Vec<ProcInfo> {
        raw::procs()
    }
}
