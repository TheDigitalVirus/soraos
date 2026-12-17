//! Runtime de apps do SORAOS Core.
//!
//! O wasmi não implementa o component model. Para rodar **o mesmo `.wasm`**
//! (componente) da Linux Edition, este crate:
//! 1. extrai do componente o módulo core principal (o que exporta `run`);
//! 2. implementa diretamente a ABI canônica dos imports de `sora:app`.
//!
//! Isso vale para mundos "planos" (funções com tipos simples, sem resources),
//! que é o caso da ABI 0.2.0 (ADR-008, ADR-009), inclusive do subconjunto WASI
//! (ADR-010, `wasi.rs`). Gráficos, entrada, relógios e aleatório vêm de uma
//! [`Platform`] fornecida por quem chama [`run_with`].
//!
//! `no_std` + `alloc`. Testado no host com os mesmos apps de conformance.

#![no_std]
// `unsafe` só em `rt::load_module` com a feature `aot` (desserializar o `.cwasm`).
#![cfg_attr(not(feature = "aot"), forbid(unsafe_code))]
#![cfg_attr(feature = "aot", deny(unsafe_code))]
#[cfg(test)]
extern crate std;

extern crate alloc;

mod component;
mod ipc_abi;
pub mod platform;
mod proc_abi;
mod rt;
mod storage_abi;
mod term_fs;
mod pkg_abi;
mod power_abi;
mod settings_abi;
mod net_abi;
mod sysinfo_abi;
mod update_abi;
mod wasifs_abi;
mod wasi;
#[cfg(feature = "gpu")]
mod webgpu_abi;
pub mod wire;
mod wm_abi;

use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec;
use alloc::vec::Vec;

pub use component::{ExtractError, main_module};
pub use platform::{Headless, NoPlatform, Platform};
use sora_host_common::{ABI_VERSION, Capability, Manifest};
use rt::{
    Caller, Engine, Extern, Linker, Memory, Store, StoreLimits, StoreLimitsBuilder, TypedFunc,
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

/// Resultado de um app filho para `sora:app/proc.run` (mesmas mensagens da
/// Linux Edition, `host_common::proc`).
pub fn proc_result(r: &Result<Report, LoadError>, name: &str) -> Result<(), String> {
    use sora_host_common::proc;
    match r {
        Ok(rep) => match &rep.status {
            Status::Ok => Ok(()),
            Status::AppError(m) => Err(m.clone()),
            Status::CapabilityDenied(c) => Err(proc::denied(c)),
            Status::FuelExhausted => Err(proc::OUT_OF_FUEL.into()),
            Status::Trap(m) => Err(proc::trap(m)),
        },
        // Encerrado por `proc.kill`/`kill-pid` (I0): mensagem igual à da Linux Edition.
        Err(LoadError::Invalid(m)) if m == proc::KILLED => Err(m.clone()),
        Err(e) => Err(format!("{name}: {e:?}")),
    }
}

pub const DEFAULT_FUEL: u64 = 1_000_000_000;
/// Limite de memória linear por app.
pub const MEMORY_LIMIT: usize = 64 * 1024 * 1024;
/// Maior string aceita do app numa chamada (proteção do host).
const MAX_STRING: usize = 64 * 1024;
/// Maior `present` aceito (o app não tem mais memória que isso).
const MAX_PIXELS: usize = MEMORY_LIMIT;
/// Mais regiões de dano por `present`.
const MAX_RECTS: usize = 4096;

const EDITION_CORE: u8 = 1; // índice de `core` em `sora:app/host.edition`

struct State<P> {
    app_name: String,
    caps: Vec<Capability>,
    logs: Vec<(Level, String)>,
    denied: Option<&'static str>,
    /// `sora:app/handle`: handles de arquivo (H1).
    files: sora_host_common::handle::FileHandles,
    limits: StoreLimits,
    platform: P,
    /// `surface` swapchains (ADR-024).
    swaps: sora_host_common::gfx::Swapchains,
    /// Código de `wasi:cli/exit` (o app encerra por trap).
    exit_code: Option<u8>,
    /// Entrada padrão (U0): bytes ainda não lidos.
    stdin: sora_host_common::stdio::Stdin,
    /// Descriptors e fluxos de `wasi:filesystem` (U0d).
    wasi_files: sora_host_common::wasifs::Files,
    /// Diretório de trabalho (relativo à raiz da pasta pessoal).
    cwd: String,
    /// `sora:app/webgpu`: a GPU de software do app (depois do `request-device`).
    #[cfg(feature = "gpu")]
    gpu: Option<sora_gpu::Device>,
}

type Cx<'a, P> = Caller<'a, State<P>>;

fn memory<P>(caller: &mut Cx<'_, P>) -> Result<Memory, crate::rt::Error> {
    caller
        .get_export("memory")
        .and_then(Extern::into_memory)
        .ok_or_else(|| crate::rt::err("app não exporta `memory`"))
}

fn read_bytes<P>(
    caller: &mut Cx<'_, P>,
    ptr: i32,
    len: i32,
    max: usize,
) -> Result<Vec<u8>, crate::rt::Error> {
    let len = len as u32 as usize;
    if len > max {
        return Err(crate::rt::err("dados grandes demais"));
    }
    let mut buf = vec![0u8; len];
    memory(caller)?
        .read(caller, ptr as u32 as usize, &mut buf)
        .map_err(|_| crate::rt::err("ponteiro fora da memória do app"))?;
    Ok(buf)
}

fn read_string<P>(caller: &mut Cx<'_, P>, ptr: i32, len: i32) -> Result<String, crate::rt::Error> {
    String::from_utf8(read_bytes(caller, ptr, len, MAX_STRING)?)
        .map_err(|_| crate::rt::err("string não é UTF-8"))
}

/// Reserva `size` bytes na memória do app via `cabi_realloc`.
fn alloc<P>(caller: &mut Cx<'_, P>, align: i32, size: i32) -> Result<i32, crate::rt::Error> {
    let realloc: TypedFunc<(i32, i32, i32, i32), i32> = caller
        .get_export("cabi_realloc")
        .and_then(Extern::into_func)
        .ok_or_else(|| crate::rt::err("app não exporta `cabi_realloc`"))?
        .typed(&*caller)?;
    realloc.call(&mut *caller, (0, 0, align, size))
}

/// Copia `bytes` para a memória do app; retorna (ptr, len).
fn write_list<P>(caller: &mut Cx<'_, P>, bytes: &[u8]) -> Result<(i32, i32), crate::rt::Error> {
    let len = i32::try_from(bytes.len()).map_err(|_| crate::rt::err("lista grande demais"))?;
    let ptr = alloc(caller, 1, len)?;
    memory(caller)?
        .write(&mut *caller, ptr as u32 as usize, bytes)
        .map_err(|_| crate::rt::err("cabi_realloc devolveu ponteiro inválido"))?;
    Ok((ptr, len))
}

/// Copia `s` para a memória do app via `cabi_realloc`; retorna (ptr, len).
fn write_string<P>(caller: &mut Cx<'_, P>, s: &str) -> Result<(i32, i32), crate::rt::Error> {
    write_list(caller, s.as_bytes())
}

fn write_bytes<P>(caller: &mut Cx<'_, P>, at: i32, bytes: &[u8]) -> Result<(), crate::rt::Error> {
    memory(caller)?
        .write(&mut *caller, at as u32 as usize, bytes)
        .map_err(|_| crate::rt::err("ponteiro de retorno fora da memória do app"))
}

/// Grava `result<T, string>` em `ret`: ok → disc 0 + `ok_payload` em @4;
/// err → disc 1, ptr @4, len @8.
fn write_result<P>(
    caller: &mut Cx<'_, P>,
    ret: i32,
    r: Result<&[u8], &str>,
) -> Result<(), crate::rt::Error> {
    let mut rec = [0u8; 12];
    match r {
        Ok(payload) => rec[4..4 + payload.len()].copy_from_slice(payload),
        Err(msg) => {
            let (ptr, len) = write_string(caller, msg)?;
            rec[0] = 1;
            rec[4..8].copy_from_slice(&ptr.to_le_bytes());
            rec[8..12].copy_from_slice(&len.to_le_bytes());
        }
    }
    write_bytes(caller, ret, &rec)
}

/// Apresenta à plataforma os quadros de swapchain que ficaram prontos.
fn flush_swaps<P: Platform>(st: &mut State<P>) -> Result<(), String> {
    let mut first = Ok(());
    for (sid, px, dmg) in st.swaps.pump() {
        let r = st.platform.present(sid, px, &dmg);
        if first.is_ok() {
            first = r;
        }
    }
    for (sid, buffer, dmg) in st.swaps.pump_external() {
        let r = st.platform.present_buffer(sid, buffer, &dmg);
        if first.is_ok() {
            first = r;
        }
    }
    first
}

/// `webgpu.present`: a textura vai direto para um buffer compartilhado com o compositor (sem a
/// cópia inteira em memória do runtime). Cria sozinho um swapchain de 2 buffers na primeira vez.
/// `Ok(false)`: a plataforma não tem memória compartilhada (ou a superfície já tem outro
/// swapchain) e o chamador usa o caminho de cópia.
#[cfg(feature = "gpu")]
pub(crate) fn present_texture<P: Platform>(st: &mut State<P>, tex: u32, surface: u32) -> Result<bool, String> {
    let Some(bytes) = st.swaps.buffer_bytes(surface) else { return Ok(false) };
    if !st.swaps.is_external(surface) {
        if st.swaps.has_chain(surface) {
            return Ok(false);
        }
        match st.platform.create_swapchain_mem(surface, 2, bytes) {
            None => return Ok(false),
            Some(Err(e)) => return Err(e),
            Some(Ok(mems)) => st.swaps.create_external(surface, mems)?,
        }
    }
    let Some(dev) = st.gpu.as_ref() else { return Ok(false) };
    let (w, h, _) = dev.texture_info(tex)?;
    if (w as usize) * (h as usize) * 4 != bytes {
        return Err(format!("textura {w}x{h} não cabe na superfície ({bytes} bytes)"));
    }
    // Backpressure: espera o compositor devolver um buffer.
    // O prazo é de tempo (não de tentativas): quanto o compositor leva para devolver um buffer
    // depende da máquina (no QEMU/TCG um quadro de 1280×800 pode levar centenas de ms).
    const WAIT_NS: u64 = 10_000_000_000;
    let start = st.platform.monotonic_ns();
    let mut tries = 0u32;
    let buffer = loop {
        sync_releases(st, surface);
        match st.swaps.acquire_next(surface)? {
            Some(b) => break b,
            None => {
                tries += 1;
                if tries % 1024 == 0 && st.platform.monotonic_ns().saturating_sub(start) > WAIT_NS {
                    return Err("sem buffer livre no swapchain".into());
                }
            }
        }
    };
    let dev = st.gpu.as_ref().ok_or("sem device")?;
    let mut res = Ok(());
    dev.write_texture_bgra(tex, |off, chunk| {
        if res.is_ok() {
            res = st.swaps.write(surface, buffer, off as u32, chunk);
        }
    })?;
    res?;
    st.swaps.commit(surface, buffer, &[], None)?;
    flush_swaps(st)?;
    Ok(true)
}

/// Passa ao `Swapchains` os buffers que o compositor já terminou de ler.
fn sync_releases<P: Platform>(st: &mut State<P>, id: u32) {
    if st.swaps.is_external(id) {
        while let Some(b) = st.platform.poll_buffer_release(id) {
            st.swaps.release(id, b);
        }
    }
}

/// Grava `result<option<u32>, string>` (option @4, valor @8).
fn write_option_u32<P>(
    caller: &mut Cx<'_, P>,
    ret: i32,
    r: Result<Option<u32>, String>,
) -> Result<(), crate::rt::Error> {
    match r {
        Ok(b) => {
            let mut payload = [0u8; 8];
            if let Some(i) = b {
                payload[0] = 1;
                payload[4..8].copy_from_slice(&i.to_le_bytes());
            }
            write_result(caller, ret, Ok(&payload))
        }
        Err(e) => write_result(caller, ret, Err(&e)),
    }
}

/// `surface.commit` e `commit-fenced`.
fn do_commit<P: Platform>(
    caller: &mut Cx<'_, P>,
    id: i32,
    buffer: i32,
    dptr: i32,
    dlen: i32,
    fence: Option<u32>,
    ret: i32,
) -> Result<(), crate::rt::Error> {
    require(caller, Capability::Gfx)?;
    if dlen as u32 as usize > MAX_RECTS {
        return Err(crate::rt::err("regiões de dano demais"));
    }
    let raw = read_bytes(caller, dptr, (dlen as u32 * 16) as i32, MAX_RECTS * 16)?;
    let u = |b: &[u8], i: usize| u32::from_le_bytes([b[i], b[i + 1], b[i + 2], b[i + 3]]);
    let damage: Vec<(u32, u32, u32, u32)> = raw
        .chunks_exact(16)
        .map(|r| (u(r, 0), u(r, 4), u(r, 8), u(r, 12)))
        .collect();
    let st = caller.data_mut();
    let r = st
        .swaps
        .commit(id as u32, buffer as u32, &damage, fence)
        .and_then(|()| flush_swaps(st));
    match r {
        Ok(()) => write_result(caller, ret, Ok(&[])),
        Err(e) => write_result(caller, ret, Err(&e)),
    }
}

/// Verifica a capability; sem ela, registra e devolve o trap.
fn require<P>(caller: &mut Cx<'_, P>, cap: Capability) -> Result<(), crate::rt::Error> {
    if caller.data().caps.contains(&cap) {
        return Ok(());
    }
    let app = caller.data().app_name.clone();
    caller.data_mut().denied = Some(cap.as_str());
    Err(crate::rt::err(format!(
        "app '{app}' chamou uma interface sem a capability '{}'",
        cap.as_str()
    )))
}

fn linker<P: Platform + 'static>(engine: &Engine) -> Result<Linker<State<P>>, crate::rt::Error> {
    let mut linker = Linker::<State<P>>::new(engine);

    // log.log(level, message)
    linker.func_wrap(
        "sora:app/log@0.2.0",
        "log",
        |mut caller: Cx<'_, P>, level: i32, ptr: i32, len: i32| -> Result<(), crate::rt::Error> {
            require(&mut caller, Capability::Log)?;
            let level =
                Level::from_abi(level).ok_or_else(|| crate::rt::err("nível de log inválido"))?;
            let msg = read_string(&mut caller, ptr, len)?;
            caller.data_mut().logs.push((level, msg));
            Ok(())
        },
    )?;

    // host.get-info() -> info (retorno indireto)
    linker.func_wrap(
        "sora:app/host@0.2.0",
        "get-info",
        |mut caller: Cx<'_, P>, ret: i32| -> Result<(), crate::rt::Error> {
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

    // surface.create(title, width, height) -> result<u32, string>
    linker.func_wrap(
        "sora:app/surface@0.2.0",
        "create",
        |mut caller: Cx<'_, P>,
         tptr: i32,
         tlen: i32,
         w: i32,
         h: i32,
         ret: i32|
         -> Result<(), crate::rt::Error> {
            require(&mut caller, Capability::Gfx)?;
            let title = read_string(&mut caller, tptr, tlen)?;
            let r = caller
                .data_mut()
                .platform
                .create(&title, w as u32, h as u32);
            match r {
                Ok(id) => {
                    caller.data_mut().swaps.note(id, w as u32, h as u32);
                    write_result(&mut caller, ret, Ok(&id.to_le_bytes()))
                }
                Err(e) => write_result(&mut caller, ret, Err(&e)),
            }
        },
    )?;

    // surface.present(id, pixels: list<u8>, damage: list<rect>) -> result<_, string>
    linker.func_wrap(
        "sora:app/surface@0.2.0",
        "present",
        |mut caller: Cx<'_, P>,
         id: i32,
         pptr: i32,
         plen: i32,
         dptr: i32,
         dlen: i32,
         ret: i32|
         -> Result<(), crate::rt::Error> {
            require(&mut caller, Capability::Gfx)?;
            let pixels = read_bytes(&mut caller, pptr, plen, MAX_PIXELS)?;
            if dlen as u32 as usize > MAX_RECTS {
                return Err(crate::rt::err("regiões de dano demais"));
            }
            let raw = read_bytes(&mut caller, dptr, (dlen as u32 * 16) as i32, MAX_RECTS * 16)?;
            let u = |b: &[u8], i: usize| u32::from_le_bytes([b[i], b[i + 1], b[i + 2], b[i + 3]]);
            let damage: Vec<(u32, u32, u32, u32)> = raw
                .chunks_exact(16)
                .map(|r| (u(r, 0), u(r, 4), u(r, 8), u(r, 12)))
                .collect();
            let r = caller
                .data_mut()
                .platform
                .present(id as u32, pixels, &damage);
            match r {
                Ok(()) => write_result(&mut caller, ret, Ok(&[])),
                Err(e) => write_result(&mut caller, ret, Err(&e)),
            }
        },
    )?;

    // surface.resize(id, width, height) -> result<_, string>
    linker.func_wrap(
        "sora:app/surface@0.2.0",
        "resize",
        |mut caller: Cx<'_, P>, id: i32, w: i32, h: i32, ret: i32| -> Result<(), crate::rt::Error> {
            require(&mut caller, Capability::Gfx)?;
            if caller.data().swaps.has_chain(id as u32) {
                return write_result(&mut caller, ret, Err("a superfície tem swapchain: não muda de tamanho"));
            }
            let r = caller.data_mut().platform.resize(id as u32, w as u32, h as u32);
            match r {
                Ok(()) => {
                    caller.data_mut().swaps.resized(id as u32, w as u32, h as u32);
                    write_result(&mut caller, ret, Ok(&[]))
                }
                Err(e) => write_result(&mut caller, ret, Err(&e)),
            }
        },
    )?;

    // surface.destroy(id)
    linker.func_wrap(
        "sora:app/surface@0.2.0",
        "destroy",
        |mut caller: Cx<'_, P>, id: i32| -> Result<(), crate::rt::Error> {
            require(&mut caller, Capability::Gfx)?;
            caller.data_mut().swaps.forget(id as u32);
            caller.data_mut().platform.destroy(id as u32);
            Ok(())
        },
    )?;

    // surface.create-swapchain(surface, count) -> result<_, string>
    linker.func_wrap(
        "sora:app/surface@0.2.0",
        "create-swapchain",
        |mut caller: Cx<'_, P>, id: i32, count: i32, ret: i32| -> Result<(), crate::rt::Error> {
            require(&mut caller, Capability::Gfx)?;
            let st = caller.data_mut();
            let made = match st.swaps.buffer_bytes(id as u32) {
                Some(bytes) => match st.platform.create_swapchain_mem(id as u32, count as u32, bytes) {
                    Some(Ok(mems)) => st.swaps.create_external(id as u32, mems),
                    Some(Err(e)) => Err(e),
                    None => st.swaps.create(id as u32, count as u32),
                },
                None => st.swaps.create(id as u32, count as u32),
            };
            match made {
                Ok(()) => write_result(&mut caller, ret, Ok(&[])),
                Err(e) => write_result(&mut caller, ret, Err(&e)),
            }
        },
    )?;

    // surface.acquire-next(surface) -> result<option<u32>, string>
    linker.func_wrap(
        "sora:app/surface@0.2.0",
        "acquire-next",
        |mut caller: Cx<'_, P>, id: i32, ret: i32| -> Result<(), crate::rt::Error> {
            require(&mut caller, Capability::Gfx)?;
            sync_releases(caller.data_mut(), id as u32);
            let r = caller.data_mut().swaps.acquire_next(id as u32);
            write_option_u32(&mut caller, ret, r)
        },
    )?;

    // surface.write-buffer(surface, buffer, offset, data: list<u8>) -> result<_, string>
    linker.func_wrap(
        "sora:app/surface@0.2.0",
        "write-buffer",
        |mut caller: Cx<'_, P>,
         id: i32,
         buffer: i32,
         offset: i32,
         dptr: i32,
         dlen: i32,
         ret: i32|
         -> Result<(), crate::rt::Error> {
            require(&mut caller, Capability::Gfx)?;
            let data = read_bytes(&mut caller, dptr, dlen, MAX_PIXELS)?;
            match caller
                .data_mut()
                .swaps
                .write(id as u32, buffer as u32, offset as u32, &data)
            {
                Ok(()) => write_result(&mut caller, ret, Ok(&[])),
                Err(e) => write_result(&mut caller, ret, Err(&e)),
            }
        },
    )?;

    // surface.commit(surface, buffer, damage: list<rect>) -> result<_, string>
    linker.func_wrap(
        "sora:app/surface@0.2.0",
        "commit",
        |mut caller: Cx<'_, P>,
         id: i32,
         buffer: i32,
         dptr: i32,
         dlen: i32,
         ret: i32|
         -> Result<(), crate::rt::Error> {
            do_commit(&mut caller, id, buffer, dptr, dlen, None, ret)
        },
    )?;

    // surface.commit-fenced(surface, buffer, damage, acquire) -> result<_, string>
    linker.func_wrap(
        "sora:app/surface@0.2.0",
        "commit-fenced",
        |mut caller: Cx<'_, P>,
         id: i32,
         buffer: i32,
         dptr: i32,
         dlen: i32,
         fence: i32,
         ret: i32|
         -> Result<(), crate::rt::Error> {
            do_commit(&mut caller, id, buffer, dptr, dlen, Some(fence as u32), ret)
        },
    )?;

    // surface.poll-release(surface) -> result<option<u32>, string>
    linker.func_wrap(
        "sora:app/surface@0.2.0",
        "poll-release",
        |mut caller: Cx<'_, P>, id: i32, ret: i32| -> Result<(), crate::rt::Error> {
            require(&mut caller, Capability::Gfx)?;
            sync_releases(caller.data_mut(), id as u32);
            let r = caller.data_mut().swaps.poll_release(id as u32);
            write_option_u32(&mut caller, ret, r)
        },
    )?;

    // surface.create-fence() -> result<u32, string>
    linker.func_wrap(
        "sora:app/surface@0.2.0",
        "create-fence",
        |mut caller: Cx<'_, P>, ret: i32| -> Result<(), crate::rt::Error> {
            require(&mut caller, Capability::Gfx)?;
            match caller.data_mut().swaps.create_fence() {
                Ok(f) => write_result(&mut caller, ret, Ok(&f.to_le_bytes())),
                Err(e) => write_result(&mut caller, ret, Err(&e)),
            }
        },
    )?;

    // surface.signal-fence(fence) -> result<_, string>; depois apresenta o que ficou pronto
    linker.func_wrap(
        "sora:app/surface@0.2.0",
        "signal-fence",
        |mut caller: Cx<'_, P>, fence: i32, ret: i32| -> Result<(), crate::rt::Error> {
            require(&mut caller, Capability::Gfx)?;
            let r = caller
                .data_mut()
                .swaps
                .signal_fence(fence as u32)
                .and_then(|()| flush_swaps(caller.data_mut()));
            match r {
                Ok(()) => write_result(&mut caller, ret, Ok(&[])),
                Err(e) => write_result(&mut caller, ret, Err(&e)),
            }
        },
    )?;

    // surface.fence-signaled(fence) -> result<bool, string>
    linker.func_wrap(
        "sora:app/surface@0.2.0",
        "fence-signaled",
        |mut caller: Cx<'_, P>, fence: i32, ret: i32| -> Result<(), crate::rt::Error> {
            require(&mut caller, Capability::Gfx)?;
            match caller.data().swaps.fence_signaled(fence as u32) {
                Ok(b) => write_result(&mut caller, ret, Ok(&[b as u8])),
                Err(e) => write_result(&mut caller, ret, Err(&e)),
            }
        },
    )?;

    // surface.destroy-fence(fence); quadros que o esperavam são descartados
    linker.func_wrap(
        "sora:app/surface@0.2.0",
        "destroy-fence",
        |mut caller: Cx<'_, P>, fence: i32| -> Result<(), crate::rt::Error> {
            require(&mut caller, Capability::Gfx)?;
            caller.data_mut().swaps.destroy_fence(fence as u32);
            let _ = flush_swaps(caller.data_mut());
            Ok(())
        },
    )?;

    // input.poll() -> option<event>
    //   disc u8 @0; event @4: kind u8 @4, surface u32 @8, code u32 @12, x s32 @16, y s32 @20
    linker.func_wrap(
        "sora:app/input@0.2.0",
        "poll",
        |mut caller: Cx<'_, P>, ret: i32| -> Result<(), crate::rt::Error> {
            require(&mut caller, Capability::Input)?;
            let mut rec = [0u8; 24];
            if let Some(ev) = caller.data_mut().platform.poll() {
                rec[0] = 1;
                rec[4] = ev.kind as u8;
                rec[8..12].copy_from_slice(&ev.surface.to_le_bytes());
                rec[12..16].copy_from_slice(&ev.code.to_le_bytes());
                rec[16..20].copy_from_slice(&ev.x.to_le_bytes());
                rec[20..24].copy_from_slice(&ev.y.to_le_bytes());
            }
            write_bytes(&mut caller, ret, &rec)
        },
    )?;

    linker.func_wrap(
        "sora:app/input@0.2.0",
        "wait",
        |mut caller: Cx<'_, P>, timeout_ms: i32, ret: i32| -> Result<(), crate::rt::Error> {
            require(&mut caller, Capability::Input)?;
            let mut rec = [0u8; 24];
            if let Some(ev) = caller.data_mut().platform.wait(timeout_ms as u32) {
                rec[0] = 1;
                rec[4] = ev.kind as u8;
                rec[8..12].copy_from_slice(&ev.surface.to_le_bytes());
                rec[12..16].copy_from_slice(&ev.code.to_le_bytes());
                rec[16..20].copy_from_slice(&ev.x.to_le_bytes());
                rec[20..24].copy_from_slice(&ev.y.to_le_bytes());
            }
            write_bytes(&mut caller, ret, &rec)
        },
    )?;

    wasi::add_to_linker(&mut linker)?;
    wasifs_abi::add_to_linker(&mut linker)?;
    term_fs::add_to_linker(&mut linker)?;
    proc_abi::add_to_linker(&mut linker)?;
    storage_abi::add_to_linker(&mut linker)?;
    ipc_abi::add_to_linker(&mut linker)?;
    wm_abi::add_to_linker(&mut linker)?;
    update_abi::add_to_linker(&mut linker)?;
    settings_abi::add_to_linker(&mut linker)?;
    pkg_abi::add_to_linker(&mut linker)?;
    sysinfo_abi::add_to_linker(&mut linker)?;
    power_abi::add_to_linker(&mut linker)?;
    net_abi::add_to_linker(&mut linker)?;
    #[cfg(feature = "gpu")]
    webgpu_abi::add_to_linker(&mut linker)?;
    Ok(linker)
}

/// Executa um app sem gráficos ([`NoPlatform`]).
pub fn run(manifest: &Manifest, wasm: &[u8], fuel: u64) -> Result<Report, LoadError> {
    run_with(manifest, wasm, fuel, NoPlatform).0
}

/// Carrega e executa um app com a plataforma dada, que é devolvida no fim
/// (com as superfícies/eventos como ficaram). Um app com defeito nunca
/// derruba o host: tudo que acontece na execução vira um [`Status`].
pub fn run_with<P: Platform + 'static>(
    manifest: &Manifest,
    wasm: &[u8],
    fuel: u64,
    platform: P,
) -> (Result<Report, LoadError>, P) {
    let mut store = None;
    let r = execute(manifest, wasm, fuel, platform, &mut store);
    let platform = store
        .expect("store criado antes de qualquer erro")
        .into_data()
        .platform;
    (r, platform)
}

fn execute<P: Platform + 'static>(
    manifest: &Manifest,
    wasm: &[u8],
    fuel: u64,
    mut platform: P,
    slot: &mut Option<Store<State<P>>>,
) -> Result<Report, LoadError> {
    platform.started(&manifest.name);
    let cwd = platform.initial_cwd();
    let mut wasi_files = sora_host_common::wasifs::Files::default();
    wasi_files.set_cwd(&cwd);
    let engine = rt::engine().map_err(|e| LoadError::Invalid(e.to_string()))?;
    let state = State {
        app_name: manifest.name.clone(),
        caps: manifest.capabilities.clone(),
        logs: Vec::new(),
        denied: None,
        files: sora_host_common::handle::FileHandles::new(),
        limits: StoreLimitsBuilder::new().memory_size(MEMORY_LIMIT).build(),
        platform,
        swaps: Default::default(),
        exit_code: None,
        stdin: Default::default(),
        wasi_files,
        cwd,
        #[cfg(feature = "gpu")]
        gpu: None,
    };
    let store = slot.insert(Store::new(&engine, state));
    store.limiter(|s| &mut s.limits);

    // Sem `aot`: `main_module` extrai o módulo core do componente. Com `aot`, `wasm` já é o `.cwasm`.
    #[cfg(not(feature = "aot"))]
    main_module(wasm).map_err(LoadError::Extract)?;
    let module = rt::load_module(&engine, wasm).map_err(|e| LoadError::Invalid(e.to_string()))?;
    store
        .set_fuel(fuel)
        .map_err(|e| LoadError::Invalid(e.to_string()))?;

    let linker = linker::<P>(&engine).map_err(|e| LoadError::Invalid(e.to_string()))?;
    let instance = rt::instantiate(&linker, store, &module)
        .map_err(|e| LoadError::Invalid(e.to_string()))?;
    let run = instance
        .get_typed_func::<(), i32>(&mut *store, "run")
        .map_err(|_| LoadError::MissingExport("run"))?;

    let outcome = run.call(&mut *store, ());
    let fuel_used = fuel - store.get_fuel().unwrap_or(0);

    let returned = outcome.is_ok();
    let status = match outcome {
        Ok(ret) => read_result(store, &instance, ret),
        Err(e) => {
            if let Some(code) = store.data().exit_code {
                match sora_host_common::wasi::exit_result(code) {
                    Ok(()) => Status::Ok,
                    Err(msg) => Status::AppError(msg),
                }
            } else if let Some(cap) = store.data().denied {
                Status::CapabilityDenied(cap)
            } else if rt::is_out_of_fuel(&e) || matches!(store.get_fuel(), Ok(0))
            {
                Status::FuelExhausted
            } else {
                Status::Trap(e.to_string())
            }
        }
    };

    // Libera memória que o app alocou para o retorno, se ele exportar.
    if let Ok(post) = instance.get_typed_func::<i32, ()>(&mut *store, "cabi_post_run")
        && returned
        && let Status::Ok | Status::AppError(_) = status
    {
        let _ = post.call(&mut *store, 0);
    }

    Ok(Report {
        status,
        logs: core::mem::take(&mut store.data_mut().logs),
        fuel_used,
    })
}

/// Lê `result<_, string>` do ponteiro devolvido por `run`.
fn read_result<P>(store: &mut Store<State<P>>, instance: &rt::Instance, ret: i32) -> Status {
    let Some(mem) = instance.get_memory(&mut *store, "memory") else {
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
