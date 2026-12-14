//! Subconjunto WASI 0.2 da ABI (A1c, ADR-010) pela ABI canônica, à mão.
//!
//! | Interface | Funções |
//! |---|---|
//! | `wasi:cli/environment` | `get-arguments`, `get-environment`, `initial-cwd` |
//! | `wasi:cli/exit` | `exit`, `exit-with-code` (encerram o app por trap) |
//! | `wasi:clocks/monotonic-clock` | `now`, `resolution` (`subscribe-*` → trap) |
//! | `wasi:clocks/wall-clock` | `now`, `resolution` |
//! | `wasi:random/random` | `get-random-bytes`, `get-random-u64` |
//! | `wasi:cli/stdin`, `stdout`, `stderr` | handles fixos de `wasi:io/streams` (U0, ADR-028; capability `term`) |
//! | `wasi:io/streams` | `read`, `blocking-read`, `check-write`, `write`, `blocking-write-and-flush`, `flush`, `blocking-flush`; o resto → trap |
//! | `wasi:io/poll` | registrado só para recusar (trap), igual à Linux Edition |
//!
//! Os fluxos padrão exigem `term`; os de arquivo (`wasi:filesystem`, ver `wasifs_abi`) exigem `fs`.

use alloc::format;
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;

use sora_host_common::stdio::{self, Read};
use sora_host_common::wasi::{MAX_RANDOM, VERSION};
use sora_host_common::Capability;
use crate::rt::Linker;

use crate::{Cx, Platform, State, alloc, write_bytes, write_list, write_string};

fn module(name: &str) -> String {
    format!("{name}@{VERSION}")
}

fn no_pollables() -> crate::rt::Error {
    crate::rt::err("pollables não são suportados pela ABI do SORAOS (ADR-010)")
}

fn exit<P>(caller: &mut Cx<'_, P>, code: u8) -> crate::rt::Error {
    caller.data_mut().exit_code = Some(code);
    crate::rt::err(format!("exit({code})"))
}

/// Grava uma `list<T>` cujos elementos são pares de strings (ou strings
/// soltas): cada string vira (ptr, len) de 8 bytes; `per_elem` = nº de strings
/// por elemento. Retorna (ptr da lista, nº de elementos).
pub(crate) fn write_string_list<P>(
    caller: &mut Cx<'_, P>,
    items: &[&str],
    per_elem: usize,
) -> Result<(i32, i32), crate::rt::Error> {
    let mut rec = Vec::with_capacity(items.len() * 8);
    for s in items {
        let (p, l) = write_string(caller, s)?;
        rec.extend_from_slice(&p.to_le_bytes());
        rec.extend_from_slice(&l.to_le_bytes());
    }
    let arr = alloc(caller, 4, rec.len() as i32)?;
    write_bytes(caller, arr, &rec)?;
    Ok((arr, (items.len() / per_elem) as i32))
}

pub(crate) fn write_pair<P>(
    caller: &mut Cx<'_, P>,
    ret: i32,
    (a, b): (i32, i32),
) -> Result<(), crate::rt::Error> {
    let mut rec = [0u8; 8];
    rec[..4].copy_from_slice(&a.to_le_bytes());
    rec[4..].copy_from_slice(&b.to_le_bytes());
    write_bytes(caller, ret, &rec)
}

/// `record datetime { seconds: u64, nanoseconds: u32 }`: 16 bytes, alinhado a 8.
fn write_datetime<P>(
    caller: &mut Cx<'_, P>,
    ret: i32,
    (s, n): (u64, u32),
) -> Result<(), crate::rt::Error> {
    let mut rec = [0u8; 16];
    rec[..8].copy_from_slice(&s.to_le_bytes());
    rec[8..12].copy_from_slice(&n.to_le_bytes());
    write_bytes(caller, ret, &rec)
}

pub(crate) fn add_to_linker<P: Platform + 'static>(
    linker: &mut Linker<State<P>>,
) -> Result<(), crate::rt::Error> {
    let env = module("wasi:cli/environment");
    linker.func_wrap(&env, "get-arguments", |mut c: Cx<'_, P>, ret: i32| {
        let mut args = vec![c.data().app_name.clone()];
        args.extend(c.data_mut().platform.args());
        let refs: Vec<&str> = args.iter().map(String::as_str).collect();
        let list = write_string_list(&mut c, &refs, 1)?;
        write_pair(&mut c, ret, list)
    })?;
    linker.func_wrap(&env, "get-environment", |mut c: Cx<'_, P>, ret: i32| {
        let vars = c.data_mut().platform.env();
        let refs: Vec<&str> = vars
            .iter()
            .flat_map(|(k, v)| [k.as_str(), v.as_str()])
            .collect();
        let list = write_string_list(&mut c, &refs, 2)?;
        write_pair(&mut c, ret, list)
    })?;
    // option<string>: none
    linker.func_wrap(&env, "initial-cwd", |mut c: Cx<'_, P>, ret: i32| {
        write_bytes(&mut c, ret, &[0u8; 12])
    })?;

    let ex = module("wasi:cli/exit");
    linker.func_wrap(
        &ex,
        "exit",
        |mut c: Cx<'_, P>, status: i32| -> Result<(), crate::rt::Error> {
            Err(exit(&mut c, u8::from(status != 0)))
        },
    )?;
    linker.func_wrap(
        &ex,
        "exit-with-code",
        |mut c: Cx<'_, P>, code: i32| -> Result<(), crate::rt::Error> { Err(exit(&mut c, code as u8)) },
    )?;

    let mono = module("wasi:clocks/monotonic-clock");
    linker.func_wrap(&mono, "now", |mut c: Cx<'_, P>| -> i64 {
        c.data_mut().platform.monotonic_ns() as i64
    })?;
    linker.func_wrap(&mono, "resolution", |mut c: Cx<'_, P>| -> i64 {
        c.data_mut().platform.monotonic_resolution_ns() as i64
    })?;
    for f in ["subscribe-instant", "subscribe-duration"] {
        linker.func_wrap(
            &mono,
            f,
            |_: Cx<'_, P>, _: i64| -> Result<i32, crate::rt::Error> { Err(no_pollables()) },
        )?;
    }

    let wall = module("wasi:clocks/wall-clock");
    linker.func_wrap(&wall, "now", |mut c: Cx<'_, P>, ret: i32| {
        let now = c.data_mut().platform.wall_clock();
        write_datetime(&mut c, ret, now)
    })?;
    linker.func_wrap(&wall, "resolution", |mut c: Cx<'_, P>, ret: i32| {
        let ns = c.data_mut().platform.monotonic_resolution_ns();
        write_datetime(
            &mut c,
            ret,
            (ns / 1_000_000_000, (ns % 1_000_000_000) as u32),
        )
    })?;

    let rnd = module("wasi:random/random");
    linker.func_wrap(
        &rnd,
        "get-random-bytes",
        |mut c: Cx<'_, P>, len: i64, ret: i32| {
            let len = len as u64;
            if len > MAX_RANDOM {
                return Err(crate::rt::err(format!(
                    "get-random-bytes: {len} bytes é demais"
                )));
            }
            let mut buf = vec![0u8; len as usize];
            c.data_mut()
                .platform
                .random(&mut buf)
                .map_err(crate::rt::err)?;
            let list = write_list(&mut c, &buf)?;
            write_pair(&mut c, ret, list)
        },
    )?;
    linker.func_wrap(
        &rnd,
        "get-random-u64",
        |mut c: Cx<'_, P>| -> Result<i64, crate::rt::Error> {
            let mut b = [0u8; 8];
            c.data_mut()
                .platform
                .random(&mut b)
                .map_err(crate::rt::err)?;
            Ok(i64::from_le_bytes(b))
        },
    )?;

    // Pollables: só para recusar com a mesma mensagem da Linux Edition.
    let poll = module("wasi:io/poll");
    linker.func_wrap(&poll, "[resource-drop]pollable", |_: Cx<'_, P>, _: i32| {})?;
    linker.func_wrap(
        &poll,
        "[method]pollable.ready",
        |_: Cx<'_, P>, _: i32| -> Result<i32, crate::rt::Error> { Err(no_pollables()) },
    )?;
    linker.func_wrap(
        &poll,
        "[method]pollable.block",
        |_: Cx<'_, P>, _: i32| -> Result<(), crate::rt::Error> { Err(no_pollables()) },
    )?;
    linker.func_wrap(
        &poll,
        "poll",
        |_: Cx<'_, P>, _: i32, _: i32, _: i32| -> Result<(), crate::rt::Error> { Err(no_pollables()) },
    )?;

    add_stdio(linker)?;
    Ok(())
}

fn unsupported() -> crate::rt::Error {
    crate::rt::err(stdio::UNSUPPORTED)
}

/// `result<_, stream-error>` com `closed` (12 bytes, alinhado a 4).
const CLOSED_UNIT: [u8; 12] = [1, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0, 0];

/// Para onde vai um `output-stream`: fluxo padrão (1 saída, 2 erro) ou arquivo.
enum Out {
    Std(u8),
    File(u32),
}

fn check_out<P>(c: &mut Cx<'_, P>, handle: i32) -> Result<Out, crate::rt::Error> {
    if c.data().wasi_files.is_out(handle as u32) {
        crate::require(c, Capability::Fs)?;
        return Ok(Out::File(handle as u32));
    }
    crate::require(c, Capability::Term)?;
    match handle as u32 {
        stdio::STDOUT => Ok(Out::Std(1)),
        stdio::STDERR => Ok(Out::Std(2)),
        _ => Err(crate::rt::err("handle de output-stream inválido")),
    }
}

/// Grava no destino; `false` = o fluxo de arquivo falhou (`stream-error::closed`).
fn put_out<P: Platform>(c: &mut Cx<'_, P>, out: &Out, data: &[u8]) -> bool {
    match out {
        Out::Std(fd) => {
            c.data_mut().platform.stdio_write(*fd, data);
            true
        }
        Out::File(sid) => {
            let st = c.data_mut();
            st.wasi_files.stream_write(&mut st.platform, *sid, data).is_ok()
        }
    }
}

/// `Ok(true)` = fluxo de arquivo; `Ok(false)` = a entrada padrão.
fn check_in<P>(c: &mut Cx<'_, P>, handle: i32) -> Result<bool, crate::rt::Error> {
    if c.data().wasi_files.is_in(handle as u32) {
        crate::require(c, Capability::Fs)?;
        return Ok(true);
    }
    crate::require(c, Capability::Term)?;
    if handle as u32 == stdio::STDIN {
        Ok(false)
    } else {
        Err(crate::rt::err("handle de input-stream inválido"))
    }
}

/// Lê (bloqueando ou não) e grava o `result<list<u8>, stream-error>` em `ret` (12 bytes).
fn do_read<P: Platform + 'static>(
    c: &mut Cx<'_, P>,
    handle: i32,
    len: i64,
    ret: i32,
    block: bool,
) -> Result<(), crate::rt::Error> {
    let file = check_in(c, handle)?;
    let len = len as u64;
    if file {
        let st = c.data_mut();
        return match st.wasi_files.stream_read(&mut st.platform, handle as u32, len.min(stdio::MAX_READ)) {
            Ok(bytes) => {
                let (ptr, n) = write_list(c, &bytes)?;
                let mut rec = [0u8; 12];
                rec[4..8].copy_from_slice(&ptr.to_le_bytes());
                rec[8..12].copy_from_slice(&n.to_le_bytes());
                write_bytes(c, ret, &rec)
            }
            Err(_) => write_bytes(c, ret, &CLOSED_UNIT),
        };
    }
    if !c.data().stdin.has_data() && !c.data().stdin.at_eof() {
        match c.data_mut().platform.stdio_read(block) {
            Some(bytes) => c.data_mut().stdin.feed(&bytes, false),
            None => c.data_mut().stdin.feed(&[], true),
        }
    }
    match c.data_mut().stdin.take(len) {
        Read::Data(bytes) => {
            let (ptr, n) = write_list(c, &bytes)?;
            let mut rec = [0u8; 12];
            rec[4..8].copy_from_slice(&ptr.to_le_bytes());
            rec[8..12].copy_from_slice(&n.to_le_bytes());
            write_bytes(c, ret, &rec)
        }
        Read::Closed => write_bytes(c, ret, &CLOSED_UNIT),
    }
}

fn add_stdio<P: Platform + 'static>(linker: &mut Linker<State<P>>) -> Result<(), crate::rt::Error> {
    for (iface, func, handle) in [
        ("wasi:cli/stdin", "get-stdin", stdio::STDIN),
        ("wasi:cli/stdout", "get-stdout", stdio::STDOUT),
        ("wasi:cli/stderr", "get-stderr", stdio::STDERR),
    ] {
        linker.func_wrap(
            &module(iface),
            func,
            move |mut c: Cx<'_, P>| -> Result<i32, crate::rt::Error> {
                crate::require(&mut c, Capability::Term)?;
                Ok(handle as i32)
            },
        )?;
    }

    // `wasi:io/error`: o `error` nunca é criado (nenhum fluxo falha com `last-operation-failed`).
    let err = module("wasi:io/error");
    linker.func_wrap(&err, "[resource-drop]error", |_: Cx<'_, P>, _: i32| {})?;
    linker.func_wrap(
        &err,
        "[method]error.to-debug-string",
        |_: Cx<'_, P>, _: i32, _: i32| -> Result<(), crate::rt::Error> { Err(unsupported()) },
    )?;

    let st = module("wasi:io/streams");
    linker.func_wrap(&st, "[resource-drop]input-stream", |mut c: Cx<'_, P>, h: i32| {
        c.data_mut().wasi_files.drop_resource(h as u32);
    })?;
    linker.func_wrap(&st, "[resource-drop]output-stream", |mut c: Cx<'_, P>, h: i32| {
        c.data_mut().wasi_files.drop_resource(h as u32);
    })?;

    linker.func_wrap(
        &st,
        "[method]input-stream.read",
        |mut c: Cx<'_, P>, h: i32, len: i64, ret: i32| do_read(&mut c, h, len, ret, false),
    )?;
    linker.func_wrap(
        &st,
        "[method]input-stream.blocking-read",
        |mut c: Cx<'_, P>, h: i32, len: i64, ret: i32| do_read(&mut c, h, len, ret, true),
    )?;
    linker.func_wrap(
        &st,
        "[method]input-stream.skip",
        |_: Cx<'_, P>, _: i32, _: i64, _: i32| -> Result<(), crate::rt::Error> { Err(unsupported()) },
    )?;
    linker.func_wrap(
        &st,
        "[method]input-stream.blocking-skip",
        |_: Cx<'_, P>, _: i32, _: i64, _: i32| -> Result<(), crate::rt::Error> { Err(unsupported()) },
    )?;
    linker.func_wrap(
        &st,
        "[method]input-stream.subscribe",
        |_: Cx<'_, P>, _: i32| -> Result<i32, crate::rt::Error> { Err(no_pollables()) },
    )?;

    // check-write: result<u64, stream-error> = 16 bytes, alinhado a 8.
    linker.func_wrap(
        &st,
        "[method]output-stream.check-write",
        |mut c: Cx<'_, P>, h: i32, ret: i32| -> Result<(), crate::rt::Error> {
            check_out(&mut c, h)?;
            let mut rec = [0u8; 16];
            rec[8..16].copy_from_slice(&stdio::MAX_WRITE.to_le_bytes());
            write_bytes(&mut c, ret, &rec)
        },
    )?;
    // write: não bloqueia, no máximo `MAX_WRITE` (o que check-write autorizou); mais que isso é trap.
    linker.func_wrap(
        &st,
        "[method]output-stream.write",
        |mut c: Cx<'_, P>, h: i32, ptr: i32, len: i32, ret: i32| -> Result<(), crate::rt::Error> {
            let out = check_out(&mut c, h)?;
            if (len as u32 as u64) > stdio::MAX_WRITE {
                return Err(crate::rt::err("write acima do que check-write autorizou"));
            }
            let data = crate::read_bytes(&mut c, ptr, len, stdio::MAX_WRITE as usize)?;
            let ok = put_out(&mut c, &out, &data);
            write_bytes(&mut c, ret, if ok { &[0u8; 12] } else { &CLOSED_UNIT })
        },
    )?;
    linker.func_wrap(
        &st,
        "[method]output-stream.blocking-write-and-flush",
        |mut c: Cx<'_, P>, h: i32, ptr: i32, len: i32, ret: i32| -> Result<(), crate::rt::Error> {
            let out = check_out(&mut c, h)?;
            let data = crate::read_bytes(&mut c, ptr, len, stdio::MAX_BLOCKING_WRITE)?;
            let ok = put_out(&mut c, &out, &data);
            write_bytes(&mut c, ret, if ok { &[0u8; 12] } else { &CLOSED_UNIT })
        },
    )?;
    for f in ["flush", "blocking-flush"] {
        linker.func_wrap(
            &st,
            &format!("[method]output-stream.{f}"),
            |mut c: Cx<'_, P>, h: i32, ret: i32| -> Result<(), crate::rt::Error> {
                check_out(&mut c, h)?;
                write_bytes(&mut c, ret, &[0u8; 12])
            },
        )?;
    }
    linker.func_wrap(
        &st,
        "[method]output-stream.subscribe",
        |_: Cx<'_, P>, _: i32| -> Result<i32, crate::rt::Error> { Err(no_pollables()) },
    )?;
    for f in ["write-zeroes", "blocking-write-zeroes-and-flush"] {
        linker.func_wrap(
            &st,
            &format!("[method]output-stream.{f}"),
            |_: Cx<'_, P>, _: i32, _: i64, _: i32| -> Result<(), crate::rt::Error> { Err(unsupported()) },
        )?;
    }
    for f in ["splice", "blocking-splice"] {
        linker.func_wrap(
            &st,
            &format!("[method]output-stream.{f}"),
            |_: Cx<'_, P>, _: i32, _: i32, _: i64, _: i32| -> Result<(), crate::rt::Error> { Err(unsupported()) },
        )?;
    }
    Ok(())
}
