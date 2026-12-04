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

use anyhow::{Context, Result, anyhow};
use sora_host_common::wasi as abi_wasi;
use sora_host_common::{ABI_VERSION, Capability, Manifest};
use wasmtime::component::{Component, HasSelf, Linker};
use wasmtime::{Config, Engine, Store};

use sora_host_common::gfx;
pub use sora_host_common::gfx::Frame;

mod term_fs;
mod wasi_host;

pub use term_fs::{DiskFs, default_home};

wasmtime::component::bindgen!({
    path: "../../wit/sora-app",
    world: "gui-app",
    // Funções importadas podem retornar erro (trap) — usado quando o app
    // chama algo sem ter a capability correspondente.
    imports: { default: trappable },
    with: { "wasi:io/poll.pollable": crate::wasi_host::Pollable },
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
    events: VecDeque<Event>,
    /// `wasi:cli/environment`: `[nome do app, argumentos...]` e ambiente.
    args: Vec<String>,
    env: Vec<(String, String)>,
    /// `sora:app/term`: linhas fixas (testes) ou `None` = stdin.
    term_input: Option<VecDeque<String>>,
    term_output: String,
    echo_term: bool,
    /// `sora:app/fs`: pasta pessoal.
    fs: DiskFs,
}

impl AppState {
    fn require(&self, cap: Capability, iface: &str) -> wasmtime::Result<()> {
        if !self.manifest.has(cap) {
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
        Ok(self.surfaces.create(title, width, height))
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

    fn destroy(&mut self, surface: u32) -> wasmtime::Result<()> {
        self.require(Capability::Gfx, "sora:app/surface")?;
        self.surfaces.destroy(surface);
        Ok(())
    }
}

impl sora::app::input::Host for AppState {
    fn poll(&mut self) -> wasmtime::Result<Option<Event>> {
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
    linker: Linker<AppState>,
    pub fuel: u64,
    pub echo_logs: bool,
    /// Argumentos repassados ao app (depois do nome, que é sempre o 1º).
    pub args: Vec<String>,
    /// Pasta pessoal de `sora:app/fs` (padrão: [`default_home`]).
    pub home: PathBuf,
    /// Linhas para `term.read-line` (`None` = ler de stdin).
    pub term_input: Option<Vec<String>>,
    /// Se `true`, `term.write` vai para stdout.
    pub echo_term: bool,
}

impl Runtime {
    pub fn new() -> Result<Self> {
        let mut config = Config::new();
        config.wasm_component_model(true);
        config.consume_fuel(true);
        let engine = Engine::new(&config)?;
        let mut linker = Linker::new(&engine);
        GuiApp::add_to_linker::<_, HasSelf<_>>(&mut linker, |s| s)?;
        Ok(Self {
            engine,
            linker,
            fuel: DEFAULT_FUEL,
            echo_logs: true,
            args: Vec::new(),
            home: default_home(),
            term_input: None,
            echo_term: true,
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
        let component = Component::new(&self.engine, wasm)
            .map_err(anyhow::Error::from)
            .context("componente inválido")?;
        let args = std::iter::once(manifest.name.clone())
            .chain(self.args.iter().cloned())
            .collect();
        let env = vec![(abi_wasi::EDITION_VAR.to_string(), "linux".to_string())];
        let mut store = Store::new(
            &self.engine,
            AppState {
                args,
                env,
                manifest,
                logs: Vec::new(),
                echo: self.echo_logs,
                surfaces: gfx::Surfaces::default(),
                events: events.into(),
                term_input: self.term_input.clone().map(VecDeque::from),
                term_output: String::new(),
                echo_term: self.echo_term,
                fs: DiskFs {
                    root: self.home.clone(),
                },
            },
        );
        store.set_fuel(self.fuel)?;

        let app = GuiApp::instantiate(&mut store, &component, &self.linker)
            .map_err(anyhow::Error::from)
            .context("falha ao instanciar o app")?;
        let result = match app.call_run(&mut store) {
            Ok(r) => r,
            // `wasi:cli/exit` encerra o app por trap.
            Err(e) => match e.downcast_ref::<wasi_host::AppExit>() {
                Some(wasi_host::AppExit(code)) => abi_wasi::exit_result(*code),
                None => return Err(anyhow::Error::from(e).context("o app sofreu um trap")),
            },
        };

        let fuel_used = self.fuel - store.get_fuel()?;
        let state = store.into_data();
        Ok(RunOutcome {
            result,
            logs: state.logs,
            fuel_used,
            frames: state.surfaces.into_frames(),
            term_output: state.term_output,
        })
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
