//! `sorad`: executa apps SORAOS (componentes WASM) sobre Linux.
//!
//! Implementa a ABI `sora:app` (ver `wit/sora-app/world.wit`) usando wasmtime.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result, anyhow};
use sora_host_common::{ABI_VERSION, Capability, Manifest};
use wasmtime::component::{Component, HasSelf, Linker};
use wasmtime::{Config, Engine, Store};

wasmtime::component::bindgen!({
    path: "../../wit/sora-app",
    world: "app",
    // Funções importadas podem retornar erro (trap) — usado quando o app
    // chama algo sem ter a capability correspondente.
    imports: { default: trappable },
});

use sora::app::host::{Edition, Info};
use sora::app::log::Level;

/// Combustível padrão por execução (limita loops infinitos).
pub const DEFAULT_FUEL: u64 = 1_000_000_000;

/// Estado de host de uma instância de app.
pub struct AppState {
    manifest: Manifest,
    /// Linhas registradas via `sora:app/log` (também vão para stderr).
    pub logs: Vec<(Level, String)>,
    /// Se `true`, imprime os logs em stderr.
    echo: bool,
}

impl sora::app::log::Host for AppState {
    fn log(&mut self, level: Level, message: String) -> wasmtime::Result<()> {
        if !self.manifest.has(Capability::Log) {
            wasmtime::bail!(
                "app '{}' chamou sora:app/log sem a capability '{}'",
                self.manifest.name,
                Capability::Log.as_str()
            );
        }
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

/// Resultado de uma execução.
#[derive(Debug)]
pub struct RunOutcome {
    /// `Ok(())` se o app terminou bem; `Err(msg)` se retornou erro.
    pub result: Result<(), String>,
    pub logs: Vec<(Level, String)>,
    pub fuel_used: u64,
}

/// Runtime reutilizável (um `Engine` para vários apps).
pub struct Runtime {
    engine: Engine,
    linker: Linker<AppState>,
    pub fuel: u64,
    pub echo_logs: bool,
}

impl Runtime {
    pub fn new() -> Result<Self> {
        let mut config = Config::new();
        config.wasm_component_model(true);
        config.consume_fuel(true);
        let engine = Engine::new(&config)?;
        let mut linker = Linker::new(&engine);
        App::add_to_linker::<_, HasSelf<_>>(&mut linker, |s| s)?;
        Ok(Self {
            engine,
            linker,
            fuel: DEFAULT_FUEL,
            echo_logs: true,
        })
    }

    /// Executa um componente já carregado em memória.
    ///
    /// Um trap (erro de execução, capability negada, combustível esgotado)
    /// é retornado como `Err` — nunca derruba o processo `sorad`.
    pub fn run_bytes(&self, manifest: Manifest, wasm: &[u8]) -> Result<RunOutcome> {
        let component = Component::new(&self.engine, wasm)
            .map_err(anyhow::Error::from)
            .context("componente inválido")?;
        let mut store = Store::new(
            &self.engine,
            AppState {
                manifest,
                logs: Vec::new(),
                echo: self.echo_logs,
            },
        );
        store.set_fuel(self.fuel)?;

        let app = App::instantiate(&mut store, &component, &self.linker)
            .map_err(anyhow::Error::from)
            .context("falha ao instanciar o app")?;
        let result = app
            .call_run(&mut store)
            .map_err(anyhow::Error::from)
            .context("o app sofreu um trap")?;

        let fuel_used = self.fuel - store.get_fuel()?;
        let state = store.into_data();
        Ok(RunOutcome {
            result,
            logs: state.logs,
            fuel_used,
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
