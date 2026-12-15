//! `sora:app/proc` (A2b) na Linux Edition: executa outro app até o fim, na
//! mesma thread, compartilhando terminal e pasta pessoal. `spawn` (A4a) roda o
//! filho numa thread própria (com o próprio terminal: stdout), e `wait`
//! espera por ela com prazo.

use std::collections::BTreeSet;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use sora_host_common::Capability;
use sora_host_common::proc::{MAX_ARGS, MAX_DEPTH, not_found, too_deep, valid_name};

use std::time::{Duration, Instant};

use sora_host_common::Manifest;
use sora_host_common::ipc::no_child;

use crate::sora::app::proc;
use crate::{AppState, KILL_FLAG, locate_app, run_inner};

/// Filhos de `spawn` ainda não esperados, por app.
const MAX_CHILDREN: usize = 16;

impl AppState {
    /// Manifesto e componente do app instalado `name`.
    fn find_app(&self, name: &str) -> Result<(Manifest, Vec<u8>), String> {
        let found = valid_name(name)
            .then(|| {
                self.ctx
                    .apps_dirs
                    .iter()
                    .map(|d| d.join(name))
                    .find(|d| d.join("app.toml").is_file())
            })
            .flatten();
        let Some(dir) = found else {
            return Err(not_found(name));
        };
        locate_app(&dir)
            .and_then(|(m, path)| Ok((m, std::fs::read(path)?)))
            .map_err(|e| format!("{name}: {e:#}"))
    }
}

impl AppState {
    fn spawn_with(
        &mut self,
        name: String,
        args: Vec<String>,
        ends: Vec<u32>,
        mask: u8,
    ) -> wasmtime::Result<Result<u32, String>> {
        self.require(Capability::Proc, "sora:app/proc")?;

        if !ends.is_empty() {
            self.require(Capability::Ipc, "sora:app/ipc")?;
        }
        if args.len() > MAX_ARGS {
            return Ok(Err(format!("argumentos demais (máximo {MAX_ARGS})")));
        }
        if self.children.len() >= MAX_CHILDREN {
            return Ok(Err(format!(
                "filhos demais (máximo {MAX_CHILDREN}); use wait"
            )));
        }
        let (manifest, wasm) = match self.find_app(&name) {
            Ok(x) => x,
            Err(e) => return Ok(Err(e)),
        };
        let pid = self.pid;
        let moved = match self
            .ctx
            .ipc
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .detach(pid, &ends)
        {
            Ok(m) => m,
            Err(e) => return Ok(Err(e)),
        };
        let ctx = self.ctx.clone();
        let depth = self.depth;
        let cwd = self.cwd.clone();
        let child_name = name.clone();
        let kill = Arc::new(AtomicBool::new(false));
        let kill_in = kill.clone();
        let thread = std::thread::Builder::new()
            .name(format!("app-{name}"))
            .spawn(move || {
                KILL_FLAG.with(|k| *k.borrow_mut() = Some(kill_in));
                let (r, _) =
                    run_inner(&ctx, manifest, &wasm, Vec::new(), &args, None, depth, moved, mask, cwd);
                match r {
                    Ok(out) => out.result,
                    Err(f) => Err(f.message()),
                }
            })
            .map_err(|e| wasmtime::Error::msg(format!("criando a thread de {child_name}: {e}")))?;
        self.next_child += 1;
        self.children.insert(self.next_child, (name, thread, kill));
        Ok(Ok(self.next_child))
    }
}

impl proc::Host for AppState {
    fn run(&mut self, name: String, args: Vec<String>) -> wasmtime::Result<Result<(), String>> {
        self.require(Capability::Proc, "sora:app/proc")?;
        if self.depth + 1 >= MAX_DEPTH {
            return Ok(Err(too_deep()));
        }
        if args.len() > MAX_ARGS {
            return Ok(Err(format!("argumentos demais (máximo {MAX_ARGS})")));
        }
        let (manifest, wasm) = match self.find_app(&name) {
            Ok(x) => x,
            Err(e) => return Ok(Err(e)),
        };

        let ctx = self.ctx.clone();
        let input = self.term_input.take();
        let (r, input) = run_inner(
            &ctx,
            manifest,
            &wasm,
            Vec::new(),
            &args,
            input,
            self.depth + 1,
            Vec::new(),
            0,
            self.cwd.clone(),
        );
        self.term_input = input;
        Ok(match r {
            Ok(out) => {
                self.term_output.push_str(&out.term_output);
                out.result
            }
            Err(f) => Err(f.message()),
        })
    }

    fn spawn(
        &mut self,
        name: String,
        args: Vec<String>,
        ends: Vec<u32>,
    ) -> wasmtime::Result<Result<u32, String>> {
        self.spawn_with(name, args, ends, 0)
    }

    fn spawn_io(
        &mut self,
        name: String,
        args: Vec<String>,
        ends: Vec<u32>,
        io: proc::StdioEnds,
    ) -> wasmtime::Result<Result<u32, String>> {
        // As pontas dos fluxos vêm antes das comuns (ordem: entrada, saída, erro).
        let mut all = Vec::new();
        let mut mask = 0u8;
        for (bit, end) in [io.stdin, io.stdout, io.stderr].into_iter().enumerate() {
            if let Some(e) = end {
                mask |= 1 << bit;
                all.push(e);
            }
        }
        all.extend(ends);
        self.spawn_with(name, args, all, mask)
    }

    fn wait(&mut self, pid: u32, timeout_ms: u32) -> wasmtime::Result<Option<Result<(), String>>> {
        self.require(Capability::Proc, "sora:app/proc")?;
        let Some((_, thread, _)) = self.children.get(&pid) else {
            return Ok(Some(Err(no_child(pid))));
        };
        let deadline = Instant::now() + Duration::from_millis(timeout_ms as u64);
        while !thread.is_finished() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(1));
        }
        if !thread.is_finished() {
            return Ok(None);
        }
        let (name, thread, _) = self.children.remove(&pid).expect("filho existe");
        Ok(Some(thread.join().unwrap_or_else(|_| {
            Err(format!("{name}: a thread do app falhou"))
        })))
    }

    fn wait_code(
        &mut self,
        pid: u32,
        timeout_ms: u32,
    ) -> wasmtime::Result<Option<proc::ExitStatus>> {
        Ok(self.wait(pid, timeout_ms)?.map(|r| proc::ExitStatus {
            code: sora_host_common::proc::exit_code(&r),
            message: r.err(),
        }))
    }

    fn kill(&mut self, job: u32) -> wasmtime::Result<Result<(), String>> {
        self.require(Capability::Proc, "sora:app/proc")?;
        Ok(match self.children.get(&job) {
            Some((_, _, flag)) => {
                flag.store(true, Ordering::Relaxed);
                Ok(())
            }
            None => Err(sora_host_common::proc::no_process(job)),
        })
    }

    fn kill_pid(&mut self, _pid: u32) -> wasmtime::Result<Result<(), String>> {
        self.require(Capability::ProcAdmin, "sora:app/proc")?;
        Ok(Err(sora_host_common::proc::KILL_PID_UNSUPPORTED.into()))
    }

    fn list_apps(&mut self) -> wasmtime::Result<Vec<String>> {
        self.require(Capability::Proc, "sora:app/proc")?;
        let mut names = BTreeSet::new();
        for dir in &self.ctx.apps_dirs {
            let Ok(rd) = std::fs::read_dir(dir) else {
                continue;
            };
            for e in rd.flatten() {
                let name = e.file_name().to_string_lossy().into_owned();
                if valid_name(&name) && e.path().join("app.toml").is_file() {
                    names.insert(name);
                }
            }
        }
        Ok(names.into_iter().collect())
    }
}
