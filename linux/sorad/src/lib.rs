//! `sorad`: executa apps SORAOS (componentes WASM) sobre Linux.
//!
//! Implementa a ABI `sora:app@0.2.0` (ver `wit/sora-app/world.wit`) com
//! wasmtime, incluindo o subconjunto WASI (A1c, `wasi.rs`). O linker cobre o mundo `gui-app` (superconjunto de `app`), então
//! apps gráficos e não gráficos rodam do mesmo jeito.
//!
//! Gráficos (L0/A1a): **headless** — as superfícies ficam em memória e os
//! quadros apresentados são devolvidos em [`RunOutcome::frames`] (e podem ser
//! gravados como PPM pela CLI). O compositor real vem na L1.

use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use anyhow::{Context, Result, anyhow};
use sora_host_common::wasi as abi_wasi;
use sora_host_common::{ABI_VERSION, Capability, Manifest};
use wasmtime::component::{Component, HasSelf, Linker};
use wasmtime::{Config, Engine, Store};

use sora_host_common::gfx;
pub use sora_host_common::gfx::Frame;

mod ipc_host;
mod proc_host;
mod storage_host;
mod term_fs;
mod net_host;
mod pkg_host;
mod settings_host;
mod sysinfo_host;
mod update_host;
mod wasi_host;
mod webgpu_host;
mod wm_host;

pub use pkg_host::default_pkg_dir;
pub use settings_host::default_settings_file;
pub use term_fs::{DiskFs, default_home};

wasmtime::component::bindgen!({
    path: "../../wit/sora-app",
    world: "gui-app",
    // Funções importadas podem retornar erro (trap) — usado quando o app
    // chama algo sem ter a capability correspondente.
    imports: { default: trappable },
    with: {
        "wasi:io/poll.pollable": crate::wasi_host::Pollable,
        "wasi:io/streams.input-stream": crate::wasi_host::InputStream,
        "wasi:io/streams.output-stream": crate::wasi_host::OutputStream,
        "wasi:io/error.error": crate::wasi_host::IoError,
        "wasi:filesystem/types.descriptor": crate::wasi_host::Descriptor,
        "wasi:filesystem/types.directory-entry-stream": crate::wasi_host::DirStream,
    },
});

use sora::app::host::{Edition, Info};
pub use sora::app::input::{Event, EventKind};
pub use sora::app::log::Level;
use sora::app::surface::Rect;

/// Combustível padrão por execução (limita loops infinitos).
pub const DEFAULT_FUEL: u64 = 1_000_000_000;

/// Estado de host de uma instância de app.
pub struct AppState {
    manifest: Manifest,
    /// Linhas registradas via `sora:app/log` (também vão para stderr).
    pub logs: Vec<(Level, String)>,
    /// Se `true`, imprime os logs em stderr.
    echo: bool,
    surfaces: gfx::Surfaces,
    swaps: gfx::Swapchains,
    events: VecDeque<Event>,
    /// `wasi:cli/environment`: `[nome do app, argumentos...]` e ambiente.
    args: Vec<String>,
    env: Vec<(String, String)>,
    /// `sora:app/term`: roteiro (testes) ou `None` = terminal de verdade.
    term_input: Option<TermScript>,
    term_output: String,
    /// Entrada padrão (U0): bytes ainda não lidos.
    stdin: sora_host_common::stdio::Stdin,
    wasi_files: sora_host_common::wasifs::Files,
    /// Diretório de trabalho (relativo à raiz da pasta pessoal), herdado pelos filhos.
    cwd: String,
    echo_term: bool,
    /// `sora:app/fs`: pasta pessoal.
    fs: DiskFs,
    /// `sora:app/handle`: handles de arquivo (H1).
    files: sora_host_common::handle::FileHandles,
    /// `sora:app/proc`: configuração para iniciar outros apps e nível atual.
    ctx: Arc<Ctx>,
    depth: usize,
    /// Capability que o app tentou usar sem ter (para a mensagem de `proc`).
    denied: Option<&'static str>,
    /// `sora:app/ipc`: identificador deste app no hub de canais.
    pid: u64,
    /// Filhos iniciados com `proc.spawn`: id → (nome, thread, bandeira de `proc.kill`).
    children: std::collections::BTreeMap<
        u32,
        (
            String,
            std::thread::JoinHandle<std::result::Result<(), String>>,
            Arc<std::sync::atomic::AtomicBool>,
        ),
    >,
    next_child: u32,
    /// `sora:app/webgpu`: a GPU de software do app (depois do `request-device`).
    gpu: Option<sora_gpu::Device>,
    /// `sora:app/net` (ADR-032): sockets do app.
    net: net_host::StdNet,
}

impl AppState {
    fn require(&mut self, cap: Capability, iface: &str) -> wasmtime::Result<()> {
        if !self.manifest.has(cap) {
            self.denied = Some(cap.as_str());
            wasmtime::bail!(
                "app '{}' chamou {iface} sem a capability '{}'",
                self.manifest.name,
                cap.as_str()
            );
        }
        Ok(())
    }
}

impl sora::app::log::Host for AppState {
    fn log(&mut self, level: Level, message: String) -> wasmtime::Result<()> {
        self.require(Capability::Log, "sora:app/log")?;
        if self.echo {
            eprintln!("[{}] {:?}: {}", self.manifest.name, level, message);
        }
        self.logs.push((level, message));
        Ok(())
    }
}

impl sora::app::host::Host for AppState {
    fn get_info(&mut self) -> wasmtime::Result<Info> {
        Ok(Info {
            edition: Edition::Linux,
            abi_version: ABI_VERSION.to_string(),
            app_name: self.manifest.name.clone(),
        })
    }
}

impl sora::app::surface::Host for AppState {
    fn create(
        &mut self,
        title: String,
        width: u32,
        height: u32,
    ) -> wasmtime::Result<Result<u32, String>> {
        self.require(Capability::Gfx, "sora:app/surface")?;
        let r = self.surfaces.create(title.clone(), width, height);
        if let Ok(id) = r {
            self.swaps.note(id, width, height);
            let (pid, app) = (self.pid, self.manifest.name.clone());
            self.wm().add(pid, id, &app, &title);
        }
        Ok(r)
    }

    fn present(
        &mut self,
        surface: u32,
        pixels: Vec<u8>,
        damage: Vec<Rect>,
    ) -> wasmtime::Result<Result<(), String>> {
        self.require(Capability::Gfx, "sora:app/surface")?;
        let damage: Vec<(u32, u32, u32, u32)> = damage
            .iter()
            .map(|r| (r.x, r.y, r.width, r.height))
            .collect();
        Ok(self.surfaces.present(surface, pixels, &damage))
    }

    fn resize(&mut self, surface: u32, width: u32, height: u32) -> wasmtime::Result<Result<(), String>> {
        self.require(Capability::Gfx, "sora:app/surface")?;
        if self.swaps.has_chain(surface) {
            return Ok(Err("a superfície tem swapchain: não muda de tamanho".into()));
        }
        let r = self.surfaces.resize(surface, width, height);
        if r.is_ok() {
            self.swaps.resized(surface, width, height);
        }
        Ok(r)
    }

    fn destroy(&mut self, surface: u32) -> wasmtime::Result<()> {
        self.require(Capability::Gfx, "sora:app/surface")?;
        self.surfaces.destroy(surface);
        self.swaps.forget(surface);
        let pid = self.pid;
        self.wm().remove(pid, surface);
        Ok(())
    }

    fn create_swapchain(&mut self, surface: u32, count: u32) -> wasmtime::Result<Result<(), String>> {
        self.require(Capability::Gfx, "sora:app/surface")?;
        Ok(self.swaps.create(surface, count))
    }

    fn acquire_next(&mut self, surface: u32) -> wasmtime::Result<Result<Option<u32>, String>> {
        self.require(Capability::Gfx, "sora:app/surface")?;
        Ok(self.swaps.acquire_next(surface))
    }

    fn write_buffer(
        &mut self,
        surface: u32,
        buffer: u32,
        offset: u32,
        data: Vec<u8>,
    ) -> wasmtime::Result<Result<(), String>> {
        self.require(Capability::Gfx, "sora:app/surface")?;
        Ok(self.swaps.write(surface, buffer, offset, &data))
    }

    fn commit(
        &mut self,
        surface: u32,
        buffer: u32,
        damage: Vec<Rect>,
    ) -> wasmtime::Result<Result<(), String>> {
        self.require(Capability::Gfx, "sora:app/surface")?;
        let damage = Self::rects(&damage);
        Ok(self
            .swaps
            .commit(surface, buffer, &damage, None)
            .and_then(|()| self.flush_swaps()))
    }

    fn commit_fenced(
        &mut self,
        surface: u32,
        buffer: u32,
        damage: Vec<Rect>,
        acquire: u32,
    ) -> wasmtime::Result<Result<(), String>> {
        self.require(Capability::Gfx, "sora:app/surface")?;
        let damage = Self::rects(&damage);
        Ok(self
            .swaps
            .commit(surface, buffer, &damage, Some(acquire))
            .and_then(|()| self.flush_swaps()))
    }

    fn poll_release(&mut self, surface: u32) -> wasmtime::Result<Result<Option<u32>, String>> {
        self.require(Capability::Gfx, "sora:app/surface")?;
        Ok(self.swaps.poll_release(surface))
    }

    fn create_fence(&mut self) -> wasmtime::Result<Result<u32, String>> {
        self.require(Capability::Gfx, "sora:app/surface")?;
        Ok(self.swaps.create_fence())
    }

    fn signal_fence(&mut self, fence: u32) -> wasmtime::Result<Result<(), String>> {
        self.require(Capability::Gfx, "sora:app/surface")?;
        Ok(self
            .swaps
            .signal_fence(fence)
            .and_then(|()| self.flush_swaps()))
    }

    fn fence_signaled(&mut self, fence: u32) -> wasmtime::Result<Result<bool, String>> {
        self.require(Capability::Gfx, "sora:app/surface")?;
        Ok(self.swaps.fence_signaled(fence))
    }

    fn destroy_fence(&mut self, fence: u32) -> wasmtime::Result<()> {
        self.require(Capability::Gfx, "sora:app/surface")?;
        self.swaps.destroy_fence(fence);
        let _ = self.flush_swaps();
        Ok(())
    }
}

impl AppState {
    /// Apresenta os quadros de swapchain que ficaram prontos.
    fn flush_swaps(&mut self) -> Result<(), String> {
        let mut first = Ok(());
        for (sid, px, dmg) in self.swaps.pump() {
            let r = self.surfaces.present(sid, px, &dmg);
            if first.is_ok() {
                first = r;
            }
        }
        first
    }

    fn rects(damage: &[Rect]) -> Vec<(u32, u32, u32, u32)> {
        damage
            .iter()
            .map(|r| (r.x, r.y, r.width, r.height))
            .collect()
    }
}

impl sora::app::input::Host for AppState {
    fn poll(&mut self) -> wasmtime::Result<Option<Event>> {
        self.require(Capability::Input, "sora:app/input")?;
        Ok(self.events.pop_front())
    }

    /// Headless: a fila de eventos é fixa, então não há o que esperar.
    fn wait(&mut self, _timeout_ms: u32) -> wasmtime::Result<Option<Event>> {
        self.require(Capability::Input, "sora:app/input")?;
        Ok(self.events.pop_front())
    }
}

/// Resultado de uma execução.
#[derive(Debug)]
pub struct RunOutcome {
    /// `Ok(())` se o app terminou bem; `Err(msg)` se retornou erro.
    pub result: Result<(), String>,
    pub logs: Vec<(Level, String)>,
    pub fuel_used: u64,
    /// Último quadro apresentado de cada superfície criada (em ordem de criação).
    pub frames: Vec<Frame>,
    /// Tudo o que o app escreveu em `sora:app/term`.
    pub term_output: String,
}

/// Runtime reutilizável (um `Engine` para vários apps).
pub struct Runtime {
    engine: Engine,
    /// Mantém viva a thread que avança as épocas do motor (para quando o `Runtime` some).
    _ticker: Arc<()>,
    linker: Linker<AppState>,
    pub fuel: u64,
    pub echo_logs: bool,
    /// Argumentos repassados ao app (depois do nome, que é sempre o 1º).
    pub args: Vec<String>,
    /// Pasta pessoal de `sora:app/fs` (padrão: [`default_home`]).
    pub home: PathBuf,
    /// Linhas para `term.read-line` (`None` = ler de stdin). Com isto ou
    /// `term_keys`, o terminal é roteirizado (o que faltar = fim da entrada).
    pub term_input: Option<Vec<String>>,
    /// Teclas para `term.read-key` (`None` = teclado de verdade).
    pub term_keys: Option<Vec<sora_host_common::keys::Key>>,
    /// Se `true`, `term.write` vai para stdout.
    pub echo_term: bool,
    /// Onde `sora:app/proc` procura apps (`<dir>/<nome>/app.toml`). Padrão:
    /// `$SORA_APPS` (lista de diretórios, como o `PATH`).
    pub apps_dirs: Vec<PathBuf>,
    /// Imagens de disco para `sora:app/storage` (id = posição na lista).
    pub disks: Vec<PathBuf>,
    /// Posições de `disks` que aceitam `storage.write` (`--disk-rw`, I5c).
    pub disks_rw: Vec<usize>,
    /// Arquivo das preferências (`sora:app/settings`); padrão: [`default_settings_file`].
    pub settings_file: PathBuf,
    /// Raiz dos pacotes instalados (`sora:app/pkg`); padrão: [`default_pkg_dir`].
    pub pkg_dir: PathBuf,
}

impl Runtime {
    pub fn new() -> Result<Self> {
        let mut config = Config::new();
        config.wasm_component_model(true);
        config.consume_fuel(true);
        // `proc.kill` (I0): a thread de um filho confere a bandeira de encerramento a cada época.
        config.epoch_interruption(true);
        let engine = Engine::new(&config)?;
        let ticker = Arc::new(());
        {
            let engine = engine.clone();
            let alive = Arc::downgrade(&ticker);
            std::thread::Builder::new().name("sorad-epoch".into()).spawn(move || {
                while alive.upgrade().is_some() {
                    std::thread::sleep(std::time::Duration::from_millis(5));
                    engine.increment_epoch();
                }
            })?;
        }
        let mut linker = Linker::new(&engine);
        GuiApp::add_to_linker::<_, HasSelf<_>>(&mut linker, |s| s)?;
        Ok(Self {
            engine,
            _ticker: ticker,
            linker,
            fuel: DEFAULT_FUEL,
            echo_logs: true,
            args: Vec::new(),
            home: default_home(),
            term_input: None,
            term_keys: None,
            echo_term: true,
            apps_dirs: std::env::var_os("SORA_APPS")
                .map(|v| std::env::split_paths(&v).collect())
                .unwrap_or_default(),
            disks: Vec::new(),
            disks_rw: Vec::new(),
            settings_file: default_settings_file(),
            pkg_dir: default_pkg_dir(),
        })
    }

    /// Executa um componente já carregado em memória.
    ///
    /// Um trap (erro de execução, capability negada, combustível esgotado)
    /// é retornado como `Err` — nunca derruba o processo `sorad`.
    pub fn run_bytes(&self, manifest: Manifest, wasm: &[u8]) -> Result<RunOutcome> {
        self.run_with_events(manifest, wasm, Vec::new())
    }

    /// Como [`run_bytes`](Self::run_bytes), com eventos de entrada já na fila.
    pub fn run_with_events(
        &self,
        manifest: Manifest,
        wasm: &[u8],
        events: Vec<Event>,
    ) -> Result<RunOutcome> {
        let ctx = Arc::new(Ctx {
            engine: self.engine.clone(),
            linker: self.linker.clone(),
            fuel: self.fuel,
            echo_logs: self.echo_logs,
            echo_term: self.echo_term,
            home: self.home.clone(),
            // Os pacotes instalados valem como apps (`<pkg_dir>/apps/<nome>`).
            apps_dirs: self.apps_dirs.iter().cloned().chain([self.pkg_dir.join("apps")]).collect(),
            disks: self.disks.clone(),
            disks_rw: self.disks_rw.clone(),
            settings_file: self.settings_file.clone(),
            pkg_dir: self.pkg_dir.clone(),
            pkg: Mutex::new(pkg_host::new_repo(&self.pkg_dir, self.apps_dirs.clone())),
            ipc: Mutex::new(sora_host_common::ipc::Hub::new()),
            next_pid: AtomicU64::new(1),
            wm: Mutex::new(sora_host_common::wm::Registry::new()),
        });
        let term_input =
            (self.term_input.is_some() || self.term_keys.is_some()).then(|| TermScript {
                lines: self.term_input.clone().unwrap_or_default().into(),
                keys: self.term_keys.clone().unwrap_or_default().into(),
            });
        let (r, _) = run_inner(
            &ctx,
            manifest,
            wasm,
            events,
            &self.args,
            term_input,
            0,
            Vec::new(),
            0,
            String::new(),
        );
        r.map_err(|f| f.error)
    }

    /// Executa um app a partir de um diretório com `app.toml` + `<name>.wasm`
    /// (ou `app.wasm`), ou diretamente de um arquivo `.wasm` cujo diretório
    /// contém o `app.toml`.
    pub fn run_path(&self, path: &Path) -> Result<RunOutcome> {
        let (manifest, wasm_path) = locate_app(path)?;
        let wasm =
            std::fs::read(&wasm_path).with_context(|| format!("lendo {}", wasm_path.display()))?;
        self.run_bytes(manifest, &wasm)
    }
}

/// Encontra manifesto e binário de um app.
pub fn locate_app(path: &Path) -> Result<(Manifest, PathBuf)> {
    let (dir, explicit_wasm) = if path.is_dir() {
        (path.to_path_buf(), None)
    } else {
        let dir = path
            .parent()
            .ok_or_else(|| anyhow!("caminho sem diretório: {}", path.display()))?;
        (dir.to_path_buf(), Some(path.to_path_buf()))
    };

    let manifest_path = dir.join("app.toml");
    let src = std::fs::read_to_string(&manifest_path)
        .with_context(|| format!("lendo {}", manifest_path.display()))?;
    let manifest = Manifest::parse(&src)
        .with_context(|| format!("manifesto inválido em {}", manifest_path.display()))?;

    let wasm_path = match explicit_wasm {
        Some(p) => p,
        None => {
            let by_name = dir.join(format!("{}.wasm", manifest.name));
            if by_name.exists() {
                by_name
            } else {
                dir.join("app.wasm")
            }
        }
    };
    Ok((manifest, wasm_path))
}

/// Entrada roteirizada do terminal (testes): linhas para `read-line` e teclas
/// para `read-key`. Acabou = fim da entrada.
#[derive(Debug, Default, Clone)]
pub(crate) struct TermScript {
    pub lines: VecDeque<String>,
    pub keys: VecDeque<sora_host_common::keys::Key>,
}

/// Configuração compartilhada entre um app e os que ele inicia (`sora:app/proc`).
pub(crate) struct Ctx {
    engine: Engine,
    linker: Linker<AppState>,
    fuel: u64,
    echo_logs: bool,
    echo_term: bool,
    home: PathBuf,
    apps_dirs: Vec<PathBuf>,
    disks: Vec<PathBuf>,
    disks_rw: Vec<usize>,
    settings_file: PathBuf,
    pkg_dir: PathBuf,
    /// Repositório de pacotes (`sora:app/pkg`).
    pkg: Mutex<pkg_host::PkgRepo>,
    /// Canais entre os apps desta execução (`sora:app/ipc`).
    ipc: Mutex<sora_host_common::ipc::Hub>,
    next_pid: AtomicU64,
    /// Janelas de todos os apps desta execução (`sora:app/wm`, sem tela).
    wm: Mutex<sora_host_common::wm::Registry>,
}

/// Falha que não é "o app devolveu erro": trap, capability negada, carga.
pub(crate) struct Failure {
    /// Capability que o app usou sem ter.
    denied: Option<&'static str>,
    out_of_fuel: bool,
    /// Encerrado por `proc.kill` (I0).
    killed: bool,
    error: anyhow::Error,
}

impl Failure {
    fn load(e: anyhow::Error) -> Self {
        Self {
            denied: None,
            out_of_fuel: false,
            killed: false,
            error: e,
        }
    }

    /// Mensagem para `proc.run` (igual à do Core).
    pub(crate) fn message(&self) -> String {
        if self.killed {
            sora_host_common::proc::KILLED.into()
        } else if let Some(cap) = self.denied {
            sora_host_common::proc::denied(cap)
        } else if self.out_of_fuel {
            sora_host_common::proc::OUT_OF_FUEL.into()
        } else {
            sora_host_common::proc::trap(&format!("{:#}", self.error))
        }
    }
}

/// Trap usado para encerrar o app por `proc.kill` (I0).
#[derive(Debug)]
pub(crate) struct Killed;

impl std::fmt::Display for Killed {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(sora_host_common::proc::KILLED)
    }
}

impl std::error::Error for Killed {}

thread_local! {
    /// Bandeira de `proc.kill` da thread de um filho de `proc.spawn` (e dos filhos síncronos dele).
    pub(crate) static KILL_FLAG: std::cell::RefCell<Option<Arc<std::sync::atomic::AtomicBool>>> =
        const { std::cell::RefCell::new(None) };
}

/// Executa um app; devolve também a entrada de terminal que sobrou (para o
/// app que o iniciou continuar lendo dela).
#[allow(clippy::too_many_arguments)]
pub(crate) fn run_inner(
    ctx: &Arc<Ctx>,
    manifest: Manifest,
    wasm: &[u8],
    events: Vec<Event>,
    extra_args: &[String],
    term_input: Option<TermScript>,
    depth: usize,
    inherited: Vec<sora_host_common::ipc::Detached>,
    stdio: u8,
    cwd: String,
) -> (std::result::Result<RunOutcome, Failure>, Option<TermScript>) {
    // Registra o app no hub de canais já com as pontas herdadas; ao terminar
    // (qualquer que seja o caminho), as pontas dele fecham.
    let pid = ctx.next_pid.fetch_add(1, Ordering::Relaxed);
    ctx.ipc
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .add_process_io(pid, inherited, stdio);
    struct Unregister<'a>(&'a Ctx, u64);
    impl Drop for Unregister<'_> {
        fn drop(&mut self) {
            self.0
                .ipc
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .remove_process(self.1);
            self.0
                .wm
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .remove_owner(self.1);
        }
    }
    let _unregister = Unregister(ctx, pid);
    let component = match Component::new(&ctx.engine, wasm) {
        Ok(c) => c,
        Err(e) => {
            let e = anyhow::Error::from(e).context("componente inválido");
            return (Err(Failure::load(e)), term_input);
        }
    };
    let args = std::iter::once(manifest.name.clone())
        .chain(extra_args.iter().cloned())
        .collect();
    let env = vec![(abi_wasi::EDITION_VAR.to_string(), "linux".to_string())];
    let mut store = Store::new(
        &ctx.engine,
        AppState {
            args,
            env,
            manifest,
            logs: Vec::new(),
            echo: ctx.echo_logs,
            surfaces: gfx::Surfaces::default(),
            swaps: Default::default(),
            events: events.into(),
            term_input,
            term_output: String::new(),
            stdin: Default::default(),
            wasi_files: {
                let mut f = sora_host_common::wasifs::Files::default();
                f.set_cwd(&cwd);
                f
            },
            cwd,
            echo_term: ctx.echo_term,
            files: sora_host_common::handle::FileHandles::new(),
            fs: DiskFs {
                root: ctx.home.clone(),
            },
            ctx: ctx.clone(),
            depth,
            denied: None,
            pid,
            children: std::collections::BTreeMap::new(),
            next_child: 0,
            gpu: None,
            net: Default::default(),
        },
    );
    if let Err(e) = store.set_fuel(ctx.fuel) {
        let input = store.into_data().term_input;
        return (Err(Failure::load(anyhow::Error::from(e))), input);
    }

    // Filho de `proc.spawn`: a bandeira de `kill` é conferida a cada época. Os demais apps (e os
    // filhos síncronos de `run`, que herdam a thread) não têm prazo.
    match KILL_FLAG.with(|k| k.borrow().clone()) {
        Some(flag) => {
            store.set_epoch_deadline(1);
            store.epoch_deadline_callback(move |_| {
                if flag.load(Ordering::Relaxed) {
                    Err(wasmtime::Error::new(Killed))
                } else {
                    Ok(wasmtime::UpdateDeadline::Continue(1))
                }
            });
        }
        None => store.set_epoch_deadline(u64::MAX / 2),
    }

    let outcome = (|| {
        let app = GuiApp::instantiate(&mut store, &component, &ctx.linker).map_err(|e| {
            Failure::load(anyhow::Error::from(e).context("falha ao instanciar o app"))
        })?;
        match app.call_run(&mut store) {
            Ok(r) => Ok(r),
            // `wasi:cli/exit` encerra o app por trap.
            Err(e) => match e.downcast_ref::<wasi_host::AppExit>() {
                Some(wasi_host::AppExit(code)) => Ok(abi_wasi::exit_result(*code)),
                None => Err(Failure {
                    denied: store.data().denied,
                    killed: e.downcast_ref::<Killed>().is_some(),
                    out_of_fuel: e.downcast_ref::<wasmtime::Trap>()
                        == Some(&wasmtime::Trap::OutOfFuel),
                    error: anyhow::Error::from(e).context("o app sofreu um trap"),
                }),
            },
        }
    })();

    let fuel_used = ctx.fuel - store.get_fuel().unwrap_or(0);
    let state = store.into_data();
    let input = state.term_input;
    let r = outcome.map(|result| RunOutcome {
        result,
        logs: state.logs,
        fuel_used,
        frames: state.surfaces.into_frames(),
        term_output: state.term_output,
    });
    (r, input)
}
