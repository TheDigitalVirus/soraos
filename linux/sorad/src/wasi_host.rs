//! Subconjunto WASI 0.2 da ABI (A1c, ADR-010) na Linux Edition.
//!
//! Implementado à mão (sem `wasmtime-wasi`) para expor **exatamente** o mesmo
//! subconjunto que o Core: argumentos/ambiente, `exit`, relógios e aleatório.
//! Pollables existem no WIT (por causa de `monotonic-clock.subscribe-*`), mas
//! o host recusa criá-los — igual ao Core.

use std::time::{Instant, SystemTime, UNIX_EPOCH};

use sora_host_common::Capability;
use sora_host_common::stdio::{self, Read};
use sora_host_common::wasi::MAX_RANDOM;
use wasmtime::component::Resource;

use crate::AppState;
use crate::sora::app::term::Host as _;
use crate::wasi::cli::{environment, exit, stderr, stdin, stdout};
use crate::wasi::clocks::{monotonic_clock, wall_clock};
use crate::wasi::io::{error, poll, streams};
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
    fn ready(&mut self, _p: Resource<Pollable>) -> wasmtime::Result<bool> {
        no_pollables()
    }
    fn block(&mut self, _p: Resource<Pollable>) -> wasmtime::Result<()> {
        no_pollables()
    }
    fn drop(&mut self, _rep: Resource<Pollable>) -> wasmtime::Result<()> {
        Ok(())
    }
}

/// Tipos dos resources `wasi:io/streams` e `wasi:io/error` (U0, ADR-028). O número do handle (`rep`) é o fixo de
/// `sora_host_common::stdio`; o `error` nunca é criado.
pub struct InputStream;
pub struct OutputStream;
pub struct IoError;

fn unsupported<T>() -> wasmtime::Result<T> {
    wasmtime::bail!("{}", stdio::UNSUPPORTED)
}

impl AppState {
    fn out_fd(&mut self, r: &Resource<OutputStream>) -> wasmtime::Result<u8> {
        self.require(Capability::Term, "wasi:io/streams")?;
        match r.rep() {
            stdio::STDOUT => Ok(1),
            stdio::STDERR => Ok(2),
            _ => wasmtime::bail!("handle de output-stream inválido"),
        }
    }

    fn write_out(&mut self, fd: u8, data: &[u8]) -> wasmtime::Result<()> {
        let pid = self.pid;
        let end = self.ctx.ipc.lock().unwrap_or_else(|e| e.into_inner()).stdio_end(pid, fd as usize);
        let Some(end) = end else {
            // Sem ligação, erro e saída vão ao terminal.
            return self.write(String::from_utf8_lossy(data).into_owned());
        };
        for chunk in data.chunks(sora_host_common::ipc::MAX_MSG) {
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
            loop {
                let r = self.ctx.ipc.lock().unwrap_or_else(|e| e.into_inner()).send(pid, end, chunk);
                match r {
                    // Fila cheia: espera o leitor esvaziar (contrapressão do pipe).
                    Err(e) if e == sora_host_common::ipc::queue_full() && std::time::Instant::now() < deadline => {
                        std::thread::sleep(std::time::Duration::from_millis(1));
                    }
                    // Leitor fechado ou fila travada: o resto é descartado.
                    Err(_) => return Ok(()),
                    Ok(()) => break,
                }
            }
        }
        Ok(())
    }

    fn read_in(
        &mut self,
        r: &Resource<InputStream>,
        len: u64,
        block: bool,
    ) -> wasmtime::Result<Result<Vec<u8>, streams::StreamError>> {
        self.require(Capability::Term, "wasi:io/streams")?;
        if r.rep() != stdio::STDIN {
            wasmtime::bail!("handle de input-stream inválido");
        }
        if !self.stdin.has_data() && !self.stdin.at_eof() {
            let pid = self.pid;
            let end = self.ctx.ipc.lock().unwrap_or_else(|e| e.into_inner()).stdio_end(pid, 0);
            if let Some(end) = end {
                loop {
                    let r = self.ctx.ipc.lock().unwrap_or_else(|e| e.into_inner()).try_recv(pid, end);
                    match r {
                        Ok(Some(b)) => self.stdin.feed(&b, false),
                        Ok(None) if block => {
                            std::thread::sleep(std::time::Duration::from_millis(1));
                            continue;
                        }
                        Ok(None) => {}
                        Err(_) => self.stdin.feed(&[], true),
                    }
                    break;
                }
            } else if block {
                let line = self.read_line()?;
                self.stdin.feed_line(line);
            }
        }
        Ok(match self.stdin.take(len) {
            Read::Data(d) => Ok(d),
            Read::Closed => Err(streams::StreamError::Closed),
        })
    }
}

impl stdin::Host for AppState {
    fn get_stdin(&mut self) -> wasmtime::Result<Resource<InputStream>> {
        self.require(Capability::Term, "wasi:cli/stdin")?;
        Ok(Resource::new_own(stdio::STDIN))
    }
}

impl stdout::Host for AppState {
    fn get_stdout(&mut self) -> wasmtime::Result<Resource<OutputStream>> {
        self.require(Capability::Term, "wasi:cli/stdout")?;
        Ok(Resource::new_own(stdio::STDOUT))
    }
}

impl stderr::Host for AppState {
    fn get_stderr(&mut self) -> wasmtime::Result<Resource<OutputStream>> {
        self.require(Capability::Term, "wasi:cli/stderr")?;
        Ok(Resource::new_own(stdio::STDERR))
    }
}

impl error::Host for AppState {}

impl error::HostError for AppState {
    fn to_debug_string(&mut self, _e: Resource<IoError>) -> wasmtime::Result<String> {
        unsupported()
    }
    fn drop(&mut self, _rep: Resource<IoError>) -> wasmtime::Result<()> {
        Ok(())
    }
}

impl streams::Host for AppState {}

impl streams::HostInputStream for AppState {
    fn read(&mut self, s: Resource<InputStream>, len: u64) -> wasmtime::Result<Result<Vec<u8>, streams::StreamError>> {
        self.read_in(&s, len, false)
    }
    fn blocking_read(
        &mut self,
        s: Resource<InputStream>,
        len: u64,
    ) -> wasmtime::Result<Result<Vec<u8>, streams::StreamError>> {
        self.read_in(&s, len, true)
    }
    fn skip(&mut self, _s: Resource<InputStream>, _len: u64) -> wasmtime::Result<Result<u64, streams::StreamError>> {
        unsupported()
    }
    fn blocking_skip(
        &mut self,
        _s: Resource<InputStream>,
        _len: u64,
    ) -> wasmtime::Result<Result<u64, streams::StreamError>> {
        unsupported()
    }
    fn subscribe(&mut self, _s: Resource<InputStream>) -> wasmtime::Result<Resource<Pollable>> {
        no_pollables()
    }
    fn drop(&mut self, _rep: Resource<InputStream>) -> wasmtime::Result<()> {
        Ok(())
    }
}

impl streams::HostOutputStream for AppState {
    fn check_write(&mut self, s: Resource<OutputStream>) -> wasmtime::Result<Result<u64, streams::StreamError>> {
        self.out_fd(&s)?;
        Ok(Ok(stdio::MAX_WRITE))
    }
    fn write(
        &mut self,
        s: Resource<OutputStream>,
        contents: Vec<u8>,
    ) -> wasmtime::Result<Result<(), streams::StreamError>> {
        let fd = self.out_fd(&s)?;
        if contents.len() as u64 > stdio::MAX_WRITE {
            wasmtime::bail!("write acima do que check-write autorizou");
        }
        self.write_out(fd, &contents)?;
        Ok(Ok(()))
    }
    fn blocking_write_and_flush(
        &mut self,
        s: Resource<OutputStream>,
        contents: Vec<u8>,
    ) -> wasmtime::Result<Result<(), streams::StreamError>> {
        let fd = self.out_fd(&s)?;
        if contents.len() > stdio::MAX_BLOCKING_WRITE {
            wasmtime::bail!("dados grandes demais");
        }
        self.write_out(fd, &contents)?;
        Ok(Ok(()))
    }
    fn flush(&mut self, s: Resource<OutputStream>) -> wasmtime::Result<Result<(), streams::StreamError>> {
        self.out_fd(&s)?;
        Ok(Ok(()))
    }
    fn blocking_flush(&mut self, s: Resource<OutputStream>) -> wasmtime::Result<Result<(), streams::StreamError>> {
        self.out_fd(&s)?;
        Ok(Ok(()))
    }
    fn subscribe(&mut self, _s: Resource<OutputStream>) -> wasmtime::Result<Resource<Pollable>> {
        no_pollables()
    }
    fn write_zeroes(
        &mut self,
        _s: Resource<OutputStream>,
        _len: u64,
    ) -> wasmtime::Result<Result<(), streams::StreamError>> {
        unsupported()
    }
    fn blocking_write_zeroes_and_flush(
        &mut self,
        _s: Resource<OutputStream>,
        _len: u64,
    ) -> wasmtime::Result<Result<(), streams::StreamError>> {
        unsupported()
    }
    fn splice(
        &mut self,
        _s: Resource<OutputStream>,
        _src: Resource<InputStream>,
        _len: u64,
    ) -> wasmtime::Result<Result<u64, streams::StreamError>> {
        unsupported()
    }
    fn blocking_splice(
        &mut self,
        _s: Resource<OutputStream>,
        _src: Resource<InputStream>,
        _len: u64,
    ) -> wasmtime::Result<Result<u64, streams::StreamError>> {
        unsupported()
    }
    fn drop(&mut self, _rep: Resource<OutputStream>) -> wasmtime::Result<()> {
        Ok(())
    }
}
