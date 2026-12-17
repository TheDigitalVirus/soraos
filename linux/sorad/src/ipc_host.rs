//! `sora:app/ipc` (A4a) na Linux Edition: o hub de `host-common`
//! compartilhado pelos apps de uma execução; `recv` espera em fatias de 1 ms.

use std::time::{Duration, Instant};

use sora_host_common::Capability;

use crate::AppState;
use crate::sora::app::ipc;

impl AppState {
    fn hub(&self) -> std::sync::MutexGuard<'_, sora_host_common::ipc::Hub> {
        self.ctx.ipc.lock().unwrap_or_else(|e| e.into_inner())
    }
}

impl ipc::Host for AppState {
    fn channel(&mut self) -> wasmtime::Result<Result<(u32, u32), String>> {
        self.require(Capability::Ipc, "sora:app/ipc")?;
        let pid = self.pid;
        Ok(self.hub().channel(pid))
    }

    fn send(&mut self, end: u32, msg: Vec<u8>) -> wasmtime::Result<Result<(), String>> {
        self.require(Capability::Ipc, "sora:app/ipc")?;
        let pid = self.pid;
        Ok(self.hub().send(pid, end, &msg))
    }

    fn recv(
        &mut self,
        end: u32,
        timeout_ms: u32,
    ) -> wasmtime::Result<Result<Option<Vec<u8>>, String>> {
        self.require(Capability::Ipc, "sora:app/ipc")?;
        let pid = self.pid;
        let deadline = Instant::now() + Duration::from_millis(timeout_ms as u64);
        loop {
            let r = self.hub().try_recv(pid, end);
            match r {
                Ok(None) if Instant::now() < deadline => {
                    std::thread::sleep(Duration::from_millis(1));
                }
                r => return Ok(r),
            }
        }
    }

    fn send_handle(&mut self, end: u32, h: u32, rights: u32) -> wasmtime::Result<Result<(), String>> {
        self.require(Capability::Ipc, "sora:app/ipc")?;
        self.require(Capability::Fs, "sora:app/ipc")?;
        let pid = self.pid;
        Ok(match self.files.export(h, rights) {
            Ok(g) => self.hub().send_grant(pid, end, g),
            Err(e) => Err(e),
        })
    }

    fn recv_handle(
        &mut self,
        end: u32,
        timeout_ms: u32,
    ) -> wasmtime::Result<Result<Option<u32>, String>> {
        self.require(Capability::Ipc, "sora:app/ipc")?;
        self.require(Capability::Fs, "sora:app/ipc")?;
        let pid = self.pid;
        let deadline = Instant::now() + Duration::from_millis(timeout_ms as u64);
        loop {
            let r = self.hub().try_recv_grant(pid, end);
            match r {
                Ok(None) if Instant::now() < deadline => {
                    std::thread::sleep(Duration::from_millis(1));
                }
                Ok(g) => return Ok(g.map(|g| self.files.import(g)).transpose()),
                Err(e) => return Ok(Err(e)),
            }
        }
    }

    fn send_surface(
        &mut self,
        _end: u32,
        _surface: u32,
        _rights: u32,
    ) -> wasmtime::Result<Result<(), String>> {
        self.require(Capability::Ipc, "sora:app/ipc")?;
        self.require(Capability::Gfx, "sora:app/ipc")?;
        Ok(Err("indisponível nesta edição".into()))
    }

    fn recv_surface(
        &mut self,
        _end: u32,
        _timeout_ms: u32,
    ) -> wasmtime::Result<Result<Option<u32>, String>> {
        self.require(Capability::Ipc, "sora:app/ipc")?;
        self.require(Capability::Gfx, "sora:app/ipc")?;
        Ok(Err("indisponível nesta edição".into()))
    }

    fn close(&mut self, end: u32) -> wasmtime::Result<()> {
        self.require(Capability::Ipc, "sora:app/ipc")?;
        let pid = self.pid;
        self.hub().close(pid, end);
        Ok(())
    }

    fn inherited(&mut self) -> wasmtime::Result<Vec<u32>> {
        self.require(Capability::Ipc, "sora:app/ipc")?;
        let pid = self.pid;
        Ok(self.hub().inherited(pid))
    }
}
