//! Subconjunto WASI 0.2 da ABI (A1c, ADR-010) pela ABI canônica, à mão.
//!
//! | Interface | Funções |
//! |---|---|
//! | `wasi:cli/environment` | `get-arguments`, `get-environment`, `initial-cwd` |
//! | `wasi:cli/exit` | `exit`, `exit-with-code` (encerram o app por trap) |
//! | `wasi:clocks/monotonic-clock` | `now`, `resolution` (`subscribe-*` → trap) |
//! | `wasi:clocks/wall-clock` | `now`, `resolution` |
//! | `wasi:random/random` | `get-random-bytes`, `get-random-u64` |
//! | `wasi:io/poll` | registrado só para recusar (trap), igual à Linux Edition |
//!
//! Nada aqui exige capability.

use alloc::format;
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;

use sora_host_common::wasi::{MAX_RANDOM, VERSION};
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
    Ok(())
}
