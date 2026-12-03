//! Runtime de apps do SORAOS Core.
//!
//! O wasmi não implementa o component model. Para rodar **o mesmo `.wasm`**
//! (componente) da Linux Edition, este crate:
//! 1. extrai do componente o módulo core principal (o que exporta `run`);
//! 2. implementa diretamente a ABI canônica dos imports de `sora:app`.
//!
//! Isso vale para mundos "planos" (funções com tipos simples, sem resources).
//! Quando a ABI ganhar resources (A1+), este crate precisa evoluir para um
//! instanciador de componentes de verdade. Ver ADR-008 em `docs/adr/README.md`.
//!
//! `no_std` + `alloc`. Testado no host com os mesmos apps de conformance.

#![no_std]
#![forbid(unsafe_code)]
#[cfg(test)]
extern crate std;

extern crate alloc;

mod component;
pub mod wire;

use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec;
use alloc::vec::Vec;

pub use component::{ExtractError, main_module};
use sora_host_common::{ABI_VERSION, Capability, Manifest};
use wasmi::TrapCode;
use wasmi::{
    Caller, Config, Engine, Extern, Linker, Memory, Module, Store, StoreLimits,
    StoreLimitsBuilder, TypedFunc,
};

/// Nível de log (mesma ordem do enum `sora:app/log.level`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Level {
    Trace,
    Debug,
    Info,
    Warn,
    Error,
}

impl Level {
    pub(crate) fn from_abi(v: i32) -> Option<Self> {
        Some(match v {
            0 => Self::Trace,
            1 => Self::Debug,
            2 => Self::Info,
            3 => Self::Warn,
            4 => Self::Error,
            _ => return None,
        })
    }
}

/// Como a execução terminou.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Status {
    /// `run` retornou `ok`.
    Ok,
    /// `run` retornou `err(mensagem)`.
    AppError(String),
    /// O app chamou uma interface sem ter a capability.
    CapabilityDenied(&'static str),
    /// Combustível esgotado (loop longo/infinito).
    FuelExhausted,
    /// Qualquer outro trap (unreachable, acesso fora da memória, violação da ABI...).
    Trap(String),
}

#[derive(Debug, Clone)]
pub struct Report {
    pub status: Status,
    pub logs: Vec<(Level, String)>,
    pub fuel_used: u64,
}

/// Erro antes de executar (arquivo inválido, imports desconhecidos...).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LoadError {
    Extract(ExtractError),
    Invalid(String),
    MissingExport(&'static str),
}

pub const DEFAULT_FUEL: u64 = 1_000_000_000;
/// Limite de memória linear por app.
pub const MEMORY_LIMIT: usize = 64 * 1024 * 1024;
/// Maior string aceita do app numa chamada (proteção do host).
const MAX_STRING: usize = 64 * 1024;

const EDITION_CORE: u8 = 1; // índice de `core` em `sora:app/host.edition`

struct State {
    app_name: String,
    caps: Vec<Capability>,
    logs: Vec<(Level, String)>,
    denied: Option<&'static str>,
    limits: StoreLimits,
}

fn memory(caller: &Caller<'_, State>) -> Result<Memory, wasmi::Error> {
    caller
        .get_export("memory")
        .and_then(Extern::into_memory)
        .ok_or_else(|| wasmi::Error::new("app não exporta `memory`"))
}

fn read_string(caller: &Caller<'_, State>, ptr: i32, len: i32) -> Result<String, wasmi::Error> {
    let len = len as u32 as usize;
    if len > MAX_STRING {
        return Err(wasmi::Error::new("string grande demais"));
    }
    let mut buf = vec![0u8; len];
    memory(caller)?
        .read(caller, ptr as u32 as usize, &mut buf)
        .map_err(|_| wasmi::Error::new("string fora da memória do app"))?;
    String::from_utf8(buf).map_err(|_| wasmi::Error::new("string não é UTF-8"))
}

/// Copia `s` para a memória do app via `cabi_realloc`; retorna (ptr, len).
fn write_string(caller: &mut Caller<'_, State>, s: &str) -> Result<(i32, i32), wasmi::Error> {
    let realloc: TypedFunc<(i32, i32, i32, i32), i32> = caller
        .get_export("cabi_realloc")
        .and_then(Extern::into_func)
        .ok_or_else(|| wasmi::Error::new("app não exporta `cabi_realloc`"))?
        .typed(&*caller)?;
    let len = s.len() as i32;
    let ptr = realloc.call(&mut *caller, (0, 0, 1, len))?;
    memory(caller)?
        .write(&mut *caller, ptr as u32 as usize, s.as_bytes())
        .map_err(|_| wasmi::Error::new("cabi_realloc devolveu ponteiro inválido"))?;
    Ok((ptr, len))
}

fn write_bytes(caller: &mut Caller<'_, State>, at: i32, bytes: &[u8]) -> Result<(), wasmi::Error> {
    memory(caller)?
        .write(&mut *caller, at as u32 as usize, bytes)
        .map_err(|_| wasmi::Error::new("ponteiro de retorno fora da memória do app"))
}

fn linker(engine: &Engine) -> Result<Linker<State>, wasmi::Error> {
    let mut linker = Linker::<State>::new(engine);

    // sora:app/log.log(level, message)
    linker.func_wrap(
        "sora:app/log@0.1.0",
        "log",
        |caller: Caller<'_, State>, level: i32, ptr: i32, len: i32| -> Result<(), wasmi::Error> {
            if !caller.data().caps.contains(&Capability::Log) {
                let name = caller.data().app_name.clone();
                return Err(deny(caller, Capability::Log, &name));
            }
            let level = Level::from_abi(level).ok_or_else(|| wasmi::Error::new("nível de log inválido"))?;
            let msg = read_string(&caller, ptr, len)?;
            let mut caller = caller;
            caller.data_mut().logs.push((level, msg));
            Ok(())
        },
    )?;

    // sora:app/host.get-info() -> info  (retorno indireto via ponteiro)
    linker.func_wrap(
        "sora:app/host@0.1.0",
        "get-info",
        |mut caller: Caller<'_, State>, ret: i32| -> Result<(), wasmi::Error> {
            let name = caller.data().app_name.clone();
            let (abi_ptr, abi_len) = write_string(&mut caller, ABI_VERSION)?;
            let (name_ptr, name_len) = write_string(&mut caller, &name)?;
            // record info { edition: u8 @0, abi-version: string @4, app-name: string @12 }
            let mut rec = [0u8; 20];
            rec[0] = EDITION_CORE;
            rec[4..8].copy_from_slice(&abi_ptr.to_le_bytes());
            rec[8..12].copy_from_slice(&abi_len.to_le_bytes());
            rec[12..16].copy_from_slice(&name_ptr.to_le_bytes());
            rec[16..20].copy_from_slice(&name_len.to_le_bytes());
            write_bytes(&mut caller, ret, &rec)
        },
    )?;
    Ok(linker)
}

fn deny(mut caller: Caller<'_, State>, cap: Capability, app: &str) -> wasmi::Error {
    caller.data_mut().denied = Some(cap.as_str());
    wasmi::Error::new(format!("app '{app}' chamou uma interface sem a capability '{}'", cap.as_str()))
}

/// Carrega e executa um app. Um app com defeito nunca derruba o host: tudo
/// que acontece na execução vira um [`Status`].
pub fn run(manifest: &Manifest, wasm: &[u8], fuel: u64) -> Result<Report, LoadError> {
    let module_bytes = main_module(wasm).map_err(LoadError::Extract)?;

    let mut config = Config::default();
    config.consume_fuel(true);
    let engine = Engine::new(&config);
    let module = Module::new(&engine, module_bytes).map_err(|e| LoadError::Invalid(e.to_string()))?;

    let mut store = Store::new(
        &engine,
        State {
            app_name: manifest.name.clone(),
            caps: manifest.capabilities.clone(),
            logs: Vec::new(),
            denied: None,
            limits: StoreLimitsBuilder::new().memory_size(MEMORY_LIMIT).build(),
        },
    );
    store.limiter(|s| &mut s.limits);
    store
        .set_fuel(fuel)
        .map_err(|e| LoadError::Invalid(e.to_string()))?;

    let linker = linker(&engine).map_err(|e| LoadError::Invalid(e.to_string()))?;
    let instance = linker
        .instantiate_and_start(&mut store, &module)
        .map_err(|e| LoadError::Invalid(e.to_string()))?;
    let run = instance
        .get_typed_func::<(), i32>(&store, "run")
        .map_err(|_| LoadError::MissingExport("run"))?;

    let outcome = run.call(&mut store, ());
    let fuel_used = fuel - store.get_fuel().unwrap_or(0);

    let status = match outcome {
        Ok(ret) => read_result(&mut store, &instance, ret),
        Err(e) => {
            if let Some(cap) = store.data().denied {
                Status::CapabilityDenied(cap)
            } else if e.as_trap_code() == Some(TrapCode::OutOfFuel) || matches!(store.get_fuel(), Ok(0)) {
                Status::FuelExhausted
            } else {
                Status::Trap(e.to_string())
            }
        }
    };

    // Libera memória que o app alocou para o retorno, se ele exportar.
    if let Ok(post) = instance.get_typed_func::<i32, ()>(&store, "cabi_post_run")
        && let Status::Ok | Status::AppError(_) = status
    {
        let _ = post.call(&mut store, 0);
    }

    Ok(Report {
        status,
        logs: core::mem::take(&mut store.data_mut().logs),
        fuel_used,
    })
}

/// Lê `result<_, string>` do ponteiro devolvido por `run`.
fn read_result(store: &mut Store<State>, instance: &wasmi::Instance, ret: i32) -> Status {
    let Some(mem) = instance.get_memory(&*store, "memory") else {
        return Status::Trap("app não exporta `memory`".into());
    };
    let mut raw = [0u8; 12];
    if mem.read(&*store, ret as u32 as usize, &mut raw).is_err() {
        return Status::Trap("ponteiro de retorno de `run` inválido".into());
    }
    match raw[0] {
        0 => Status::Ok,
        1 => {
            let ptr = u32::from_le_bytes(raw[4..8].try_into().unwrap()) as usize;
            let len = u32::from_le_bytes(raw[8..12].try_into().unwrap()) as usize;
            if len > MAX_STRING {
                return Status::Trap("mensagem de erro grande demais".into());
            }
            let mut buf = vec![0u8; len];
            if mem.read(&*store, ptr, &mut buf).is_err() {
                return Status::Trap("mensagem de erro fora da memória".into());
            }
            Status::AppError(String::from_utf8_lossy(&buf).into_owned())
        }
        _ => Status::Trap("discriminante inválido em result".into()),
    }
}
