//! Execução de apps WASM em tarefas próprias (fase C5c).
//!
//! Cada app roda numa tarefa com pilha de 256 KiB (`stack::APP_STACK`) e é
//! preemptado como qualquer tarefa: vários apps rodam ao mesmo tempo. O fuel
//! continua limitando o trabalho total de cada um.
//!
//! Fluxo: [`load`] (manifesto + `.wasm` do VFS) → [`spawn`] → [`wait`].

use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

use sora_appvm::{LoadError, Report};
use sora_host_common::Manifest;
use spin::Mutex;

use crate::arch::apic;
use crate::fs::vfs;
use crate::kprintln;
use crate::sched::{self, stack};

pub type JobId = usize;
const MAX_JOBS: usize = 16;

struct Job {
    /// Entrada (retirada pela tarefa ao começar).
    input: Option<(Manifest, Vec<u8>, u64)>,
    /// Saída (preenchida ao terminar).
    output: Option<Finished>,
}

#[derive(Debug, Clone)]
pub struct Finished {
    pub name: String,
    pub result: Result<Report, LoadError>,
    /// Tick em que a tarefa começou a executar o app.
    pub started: u64,
    /// Tick em que terminou.
    pub finished: u64,
}

static JOBS: Mutex<Vec<Option<Job>>> = Mutex::new(Vec::new());

/// Lê `dir/app.toml` e `dir/<nome>.wasm` do VFS.
pub fn load(dir: &str) -> Result<(Manifest, Vec<u8>), &'static str> {
    let toml = vfs::read(&format!("{dir}/app.toml")).map_err(|_| "app.toml ausente")?;
    let text = core::str::from_utf8(&toml).map_err(|_| "app.toml não é UTF-8")?;
    let manifest = Manifest::parse(text).map_err(|_| "app.toml inválido")?;
    let wasm = vfs::read(&format!("{dir}/{}.wasm", manifest.name))
        .map_err(|_| "binário do app ausente")?;
    Ok((manifest, wasm))
}

/// Inicia o app numa tarefa nova.
pub fn spawn(manifest: Manifest, wasm: Vec<u8>, fuel: u64) -> Result<JobId, &'static str> {
    let id = {
        let mut jobs = JOBS.lock();
        if jobs.is_empty() {
            jobs.resize_with(MAX_JOBS, || None);
        }
        let id = jobs
            .iter()
            .position(Option::is_none)
            .ok_or("tabela de apps cheia")?;
        jobs[id] = Some(Job {
            input: Some((manifest, wasm, fuel)),
            output: None,
        });
        id
    };
    if let Err(e) = sched::spawn_with("app", stack::APP_STACK, app_main, id as u64) {
        JOBS.lock()[id] = None;
        return Err(e);
    }
    Ok(id)
}

fn app_main(id: u64) {
    let id = id as usize;
    let Some((manifest, wasm, fuel)) = JOBS.lock()[id].as_mut().and_then(|j| j.input.take()) else {
        return;
    };
    let started = apic::ticks();
    let result = sora_appvm::run(&manifest, &wasm, fuel);
    let finished = apic::ticks();
    drop(wasm);

    match &result {
        Ok(r) => {
            for (level, msg) in &r.logs {
                kprintln!("[{}] {level:?}: {msg}", manifest.name);
            }
        }
        Err(e) => kprintln!("[{}] não carregou: {e:?}", manifest.name),
    }
    if let Some(job) = JOBS.lock()[id].as_mut() {
        job.output = Some(Finished {
            name: manifest.name,
            result,
            started,
            finished,
        });
    }
}

/// Espera o app terminar (até `timeout_ticks`) e libera a entrada da tabela.
pub fn wait(id: JobId, timeout_ticks: u64) -> Option<Finished> {
    for _ in 0..timeout_ticks {
        {
            let mut jobs = JOBS.lock();
            if jobs.get(id)?.as_ref()?.output.is_some() {
                return jobs[id].take().and_then(|j| j.output);
            }
        }
        sched::sleep_ticks(1);
    }
    None
}
