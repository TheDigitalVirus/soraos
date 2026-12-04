//! `sora:app/proc` (A2b) na Linux Edition: executa outro app até o fim, na
//! mesma thread, compartilhando terminal e pasta pessoal.

use std::collections::BTreeSet;

use sora_host_common::Capability;
use sora_host_common::proc::{MAX_ARGS, MAX_DEPTH, not_found, too_deep, valid_name};

use crate::sora::app::proc;
use crate::{AppState, locate_app, run_inner};

impl proc::Host for AppState {
    fn run(&mut self, name: String, args: Vec<String>) -> wasmtime::Result<Result<(), String>> {
        self.require(Capability::Proc, "sora:app/proc")?;
        if self.depth + 1 >= MAX_DEPTH {
            return Ok(Err(too_deep()));
        }
        if args.len() > MAX_ARGS {
            return Ok(Err(format!("argumentos demais (máximo {MAX_ARGS})")));
        }
        let found = valid_name(&name)
            .then(|| {
                self.ctx
                    .apps_dirs
                    .iter()
                    .map(|d| d.join(&name))
                    .find(|d| d.join("app.toml").is_file())
            })
            .flatten();
        let Some(dir) = found else {
            return Ok(Err(not_found(&name)));
        };
        let loaded = locate_app(&dir).and_then(|(m, path)| Ok((m, std::fs::read(path)?)));
        let (manifest, wasm) = match loaded {
            Ok(x) => x,
            Err(e) => return Ok(Err(format!("{name}: {e:#}"))),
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
