//! Execução de apps WASM como **processos de ring 3** (fases C5c → C5d-2).
//!
//! Cada app vira um processo que roda o runtime `/sys/bin/appvm` (ELF do crate
//! `user/appvm`, com o `sora-appvm` dentro). O kernel entrega manifesto +
//! fuel + `.wasm` como entrada do processo e lê o resultado (`sora_appvm::wire`).
//! Um bug no runtime ou no wasmi derruba só o processo.
//!
//! Fluxo: [`load`] (manifesto + `.wasm` do VFS) → [`spawn`] → [`wait`].

use crate::sync::IrqMutex;
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

use sora_appvm::wire;
use sora_appvm::{LoadError, Report};
use sora_host_common::Manifest;
use sora_host_common::gfx::{Frame, InputEvent};
use spin::Once;

use crate::fs::vfs;
use crate::kprintln;
use crate::process::{self, Exit};
use crate::sched::TaskId;

pub type JobId = usize;
const MAX_JOBS: usize = 16;
/// Caminho do runtime de apps (ring 3) na sysimg.
pub const RUNTIME_PATH: &str = "/sys/bin/appvm";
/// Runtime com wasmtime (W1b): roda `.cwasm` (código nativo pré-compilado pelo xtask).
pub const RUNTIME_AOT_PATH: &str = "/sys/bin/appvm-aot";
/// Um `.cwasm` é um ELF; um `.wasm` começa com `\0asm`.
const ELF_MAGIC: &[u8] = b"\x7fELF";

/// O código é nativo pré-compilado (`.cwasm`)?
pub fn is_native(code: &[u8]) -> bool {
    code.starts_with(ELF_MAGIC)
}
/// Pilha do processo do runtime (o wasmi precisa de ~32–64 KiB; o compilador
/// de WGSL e o interpretador da GPU de software, A5, são recursivos).
const RUNTIME_STACK: u64 = 1024 * 1024;

struct Job {
    name: String,
    task: TaskId,
}

#[derive(Debug, Clone)]
pub struct Finished {
    pub name: String,
    pub result: Result<Report, LoadError>,
    /// Tick em que o runtime começou a executar o app.
    pub started: u64,
    /// Tick em que terminou.
    pub finished: u64,
    /// Anel de privilégio em que o runtime rodou (3 = processo de usuário).
    pub ring: u8,
    /// Último quadro de cada superfície que o app criou (C6).
    pub frames: Vec<Frame>,
    /// O que o app escreveu no terminal (A2a).
    pub term_output: String,
}

/// Opções extras de execução.
#[derive(Default)]
pub struct Opts {
    pub events: Vec<InputEvent>,
    /// Argumentos depois do nome do app.
    pub args: Vec<String>,
    /// Linhas para `term.read-line` (`None` = teclado).
    pub term_input: Option<Vec<String>>,
    /// Teclas para `term.read-key` (`None` = teclado).
    pub term_keys: Option<Vec<sora_host_common::keys::Key>>,
    /// Usar o terminal deste processo (filho de `proc.run`).
    pub term_owner: Option<crate::sched::TaskId>,
    /// Nível na cadeia de `proc.run`.
    pub depth: usize,
    /// O processo fica parado até `process::start` (ver `process::Spawn`).
    pub paused: bool,
    /// Diretório de trabalho inicial (herdado de quem iniciou o app).
    pub cwd: String,
}

/// Usado por tarefas e por syscalls (`proc.spawn`): lock que desliga as
/// interrupções.
static JOBS: IrqMutex<Vec<Option<Job>>> = IrqMutex::new(Vec::new());

/// Tarefa (processo) de um app em execução.
pub fn task_of(job: JobId) -> Option<TaskId> {
    JOBS.lock().get(job)?.as_ref().map(|j| j.task)
}

/// Job (app iniciado por `apps::spawn*`) que roda na tarefa `task`; `None` para tarefas que não
/// são apps (kernel, `compd`, `init`).
pub fn job_of_task(task: TaskId) -> Option<JobId> {
    JOBS.lock()
        .iter()
        .position(|j| j.as_ref().is_some_and(|j| j.task == task))
}
static RUNTIME: Once<Result<Vec<u8>, &'static str>> = Once::new();
static RUNTIME_AOT: Once<Result<Vec<u8>, &'static str>> = Once::new();

fn runtime_aot_elf() -> Result<&'static [u8], &'static str> {
    RUNTIME_AOT
        .call_once(|| {
            vfs::read(RUNTIME_AOT_PATH).map_err(|_| "runtime /sys/bin/appvm-aot ausente")
        })
        .as_deref()
        .map_err(|e| *e)
}

fn runtime_elf() -> Result<&'static [u8], &'static str> {
    RUNTIME
        .call_once(|| vfs::read(RUNTIME_PATH).map_err(|_| "runtime /sys/bin/appvm ausente"))
        .as_deref()
        .map_err(|e| *e)
}

/// O `.cwasm` só vale se vier da `sysimg` assinada.
/// Apps instalados pelo usuário (`sora:app/pkg`, I4b).
pub const PKG_APPS: &str = "/data/apps";

/// Pasta do app `name`: o do sistema (`/sys/apps`) tem prioridade sobre o instalado (`/data/apps`);
/// o `pkg` já recusa nomes do sistema. Sem nenhum dos dois, devolve o do sistema (erro na carga).
pub fn app_dir(name: &str) -> alloc::string::String {
    let sys = alloc::format!("/sys/apps/{name}");
    if vfs::exists(&alloc::format!("{sys}/app.toml")).unwrap_or(false) {
        return sys;
    }
    let pkg = alloc::format!("{PKG_APPS}/{name}");
    if vfs::exists(&alloc::format!("{pkg}/app.toml")).unwrap_or(false) { pkg } else { sys }
}

pub fn native_allowed(dir: &str) -> bool {
    dir.starts_with("/sys/")
}

/// Lê `dir/app.toml` e o código do app do VFS: o `.cwasm` (nativo) só é aceito dentro da `sysimg`
/// assinada (`/sys/`), nunca de disco ou rede (regra 8); sem ele, cai no `.wasm` (interpretado).
pub fn load(dir: &str) -> Result<(Manifest, Vec<u8>), &'static str> {
    let toml = vfs::read(&format!("{dir}/app.toml")).map_err(|_| "app.toml ausente")?;
    let text = core::str::from_utf8(&toml).map_err(|_| "app.toml não é UTF-8")?;
    let manifest = Manifest::parse(text).map_err(|_| "app.toml inválido")?;
    if native_allowed(dir)
        && let Ok(native) = vfs::read(&format!("{dir}/{}.cwasm", manifest.name))
        && is_native(&native)
    {
        return Ok((manifest, native));
    }
    let wasm = vfs::read(&format!("{dir}/{}.wasm", manifest.name))
        .map_err(|_| "binário do app ausente")?;
    Ok((manifest, wasm))
}

/// Inicia o app num processo novo de ring 3.
pub fn spawn(manifest: Manifest, wasm: Vec<u8>, fuel: u64) -> Result<JobId, &'static str> {
    spawn_with_events(manifest, wasm, fuel, Vec::new())
}

/// Como [`spawn`], com eventos de entrada já na fila do processo.
pub fn spawn_with_events(
    manifest: Manifest,
    wasm: Vec<u8>,
    fuel: u64,
    events: Vec<InputEvent>,
) -> Result<JobId, &'static str> {
    spawn_opts(
        manifest,
        wasm,
        fuel,
        Opts {
            events,
            ..Opts::default()
        },
    )
}

/// Como [`spawn`], com eventos, argumentos e entrada de terminal.
pub fn spawn_opts(
    manifest: Manifest,
    wasm: Vec<u8>,
    fuel: u64,
    opts: Opts,
) -> Result<JobId, &'static str> {
    let runtime = if is_native(&wasm) {
        runtime_aot_elf()?
    } else {
        runtime_elf()?
    };
    let image = process::elf::load(runtime, RUNTIME_STACK)?;
    let input = wire::encode_input(&manifest.to_toml(), fuel, &opts.args, &opts.cwd, &wasm);
    drop(wasm);

    let mut jobs = JOBS.lock();
    if jobs.is_empty() {
        jobs.resize_with(MAX_JOBS, || None);
    }
    let id = jobs
        .iter()
        .position(Option::is_none)
        .ok_or("tabela de apps cheia")?;
    let opts = process::Spawn {
        input: Some(input),
        caps: manifest.capabilities.clone(),
        events: opts.events,
        label: manifest.name.clone(),
        term_input: opts.term_input,
        term_keys: opts.term_keys,
        term_owner: opts.term_owner,
        depth: opts.depth,
        paused: opts.paused,
        display: false,
        cwd: opts.cwd,
    };
    let task = process::spawn_image("app", &image, opts)?;
    jobs[id] = Some(Job {
        name: manifest.name,
        task,
    });
    Ok(id)
}

/// Espera o app terminar (até `timeout_ticks`), imprime os logs e libera a
/// entrada da tabela.
pub fn wait(id: JobId, timeout_ticks: u64) -> Option<Finished> {
    let task = JOBS.lock().get(id)?.as_ref()?.task;
    let done = process::wait(task, timeout_ticks)?;
    let name = JOBS.lock()[id].take()?.name;

    let outcome = done.output.as_deref().and_then(wire::decode_outcome);
    let finished = match outcome {
        Some(o) => Finished {
            name,
            result: o.result,
            started: o.started,
            finished: o.finished,
            ring: o.ring,
            frames: done.frames,
            term_output: done.term_output,
        },
        None => {
            // O runtime morreu sem entregar resultado (falha em ring 3, pânico...).
            let why = match &done.exit {
                Exit::Killed => String::from(sora_host_common::proc::KILLED),
                Exit::Faulted(r) => format!("runtime encerrado por falha: {r}"),
                other => format!("runtime terminou sem resultado: {other:?}"),
            };
            Finished {
                name,
                result: Err(LoadError::Invalid(why)),
                started: 0,
                finished: 0,
                ring: 3,
                frames: done.frames,
                term_output: done.term_output,
            }
        }
    };
    match &finished.result {
        Ok(r) => {
            for (level, msg) in &r.logs {
                kprintln!("[{}] {level:?}: {msg}", finished.name);
            }
        }
        Err(e) => kprintln!("[{}] não executou: {e:?}", finished.name),
    }
    Some(finished)
}
