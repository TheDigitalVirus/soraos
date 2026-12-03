//! Subconjunto WASI 0.2 da ABI (A1c, ADR-010) na Linux Edition.
//!
//! Implementado à mão (sem `wasmtime-wasi`) para expor **exatamente** o mesmo
//! subconjunto que o Core: argumentos/ambiente, `exit`, relógios e aleatório.
//! Pollables existem no WIT (por causa de `monotonic-clock.subscribe-*`), mas
//! o host recusa criá-los — igual ao Core.

use std::time::{Instant, SystemTime, UNIX_EPOCH};

use sora_host_common::wasi::MAX_RANDOM;
use wasmtime::component::Resource;

use crate::AppState;
use crate::wasi::cli::{environment, exit};
use crate::wasi::clocks::{monotonic_clock, wall_clock};
use crate::wasi::io::poll;
use crate::wasi::random::random;

/// Tipo do resource `wasi:io/poll.pollable`. Nunca é criado por este host.
pub struct Pollable;

/// Trap usado para encerrar o app por `wasi:cli/exit` (código; 0 = sucesso).
#[derive(Debug)]
pub struct AppExit(pub u8);

impl std::fmt::Display for AppExit {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "exit({})", self.0)
    }
}

impl std::error::Error for AppExit {}

/// Origem do relógio monotônico (o WASI não fixa a origem).
pub(crate) fn epoch() -> Instant {
    static EPOCH: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();
    *EPOCH.get_or_init(Instant::now)
}

fn no_pollables<T>() -> wasmtime::Result<T> {
    wasmtime::bail!("pollables não são suportados pela ABI do SORAOS (ADR-010)")
}

impl environment::Host for AppState {
    fn get_environment(&mut self) -> wasmtime::Result<Vec<(String, String)>> {
        Ok(self.env.clone())
    }
    fn get_arguments(&mut self) -> wasmtime::Result<Vec<String>> {
        Ok(self.args.clone())
    }
    fn initial_cwd(&mut self) -> wasmtime::Result<Option<String>> {
        Ok(None)
    }
}

impl exit::Host for AppState {
    fn exit(&mut self, status: Result<(), ()>) -> wasmtime::Result<()> {
        Err(wasmtime::Error::new(AppExit(u8::from(status.is_err()))))
    }
    fn exit_with_code(&mut self, code: u8) -> wasmtime::Result<()> {
        Err(wasmtime::Error::new(AppExit(code)))
    }
}

impl monotonic_clock::Host for AppState {
    fn now(&mut self) -> wasmtime::Result<monotonic_clock::Instant> {
        Ok(epoch().elapsed().as_nanos() as u64)
    }
    fn resolution(&mut self) -> wasmtime::Result<monotonic_clock::Duration> {
        Ok(1)
    }
    fn subscribe_instant(
        &mut self,
        _when: monotonic_clock::Instant,
    ) -> wasmtime::Result<Resource<Pollable>> {
        no_pollables()
    }
    fn subscribe_duration(
        &mut self,
        _when: monotonic_clock::Duration,
    ) -> wasmtime::Result<Resource<Pollable>> {
        no_pollables()
    }
}

impl wall_clock::Host for AppState {
    fn now(&mut self) -> wasmtime::Result<wall_clock::Datetime> {
        let d = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default();
        Ok(wall_clock::Datetime {
            seconds: d.as_secs(),
            nanoseconds: d.subsec_nanos(),
        })
    }
    fn resolution(&mut self) -> wasmtime::Result<wall_clock::Datetime> {
        Ok(wall_clock::Datetime {
            seconds: 0,
            nanoseconds: 1,
        })
    }
}

impl random::Host for AppState {
    fn get_random_bytes(&mut self, len: u64) -> wasmtime::Result<Vec<u8>> {
        if len > MAX_RANDOM {
            wasmtime::bail!("get-random-bytes: {len} bytes é demais");
        }
        let mut buf = vec![0u8; len as usize];
        getrandom::getrandom(&mut buf).map_err(|e| wasmtime::format_err!("getrandom: {e}"))?;
        Ok(buf)
    }
    fn get_random_u64(&mut self) -> wasmtime::Result<u64> {
        let mut b = [0u8; 8];
        getrandom::getrandom(&mut b).map_err(|e| wasmtime::format_err!("getrandom: {e}"))?;
        Ok(u64::from_le_bytes(b))
    }
}

impl poll::Host for AppState {
    fn poll(&mut self, _in: Vec<Resource<Pollable>>) -> wasmtime::Result<Vec<u32>> {
        no_pollables()
    }
}

impl poll::HostPollable for AppState {
    fn ready(&mut self, _self: Resource<Pollable>) -> wasmtime::Result<bool> {
        no_pollables()
    }
    fn block(&mut self, _self: Resource<Pollable>) -> wasmtime::Result<()> {
        no_pollables()
    }
    fn drop(&mut self, _rep: Resource<Pollable>) -> wasmtime::Result<()> {
        Ok(())
    }
}
