//! `sora:app/proc` (A2b) pela ABI canônica, à mão.
//!
//! - `run(name: string, args: list<string>) -> result<_, string>`: parâmetros
//!   achatados (name ptr, len, args ptr, n, ret); `args` é um vetor de (ptr, len).
//! - `list-apps() -> list<string>`: (ptr, n) em `ret`.
//! - `spawn(name, args, ends: list<u32>) -> result<u32, string>` (A4a):
//!   (name ptr, len, args ptr, n, ends ptr, n, ret).
//! - `kill(job)` e `kill-pid(pid)` (I0): `result<_, string>` em `ret`.
//! - `wait(pid, timeout-ms) -> option<result<_, string>>` (A4a): em `ret`,
//!   16 bytes: disc da option @0, disc do result @4, string @8/@12.

use alloc::string::String;
use alloc::vec::Vec;

use sora_host_common::Capability;
use sora_host_common::proc::MAX_ARGS;
use crate::rt::Linker;

use crate::wasi::{write_pair, write_string_list};
use crate::{
    Cx, Platform, State, read_bytes, read_string, require, write_bytes, write_result, write_string,
};

/// Lê `list<string>` (vetor de (ptr, len)).
fn read_args<P>(c: &mut Cx<'_, P>, aptr: i32, n: i32) -> Result<Vec<String>, crate::rt::Error> {
    if n < 0 || n as usize > MAX_ARGS {
        return Err(crate::rt::err("argumentos demais"));
    }
    let raw = read_bytes(c, aptr, n * 8, MAX_ARGS * 8)?;
    let mut args = Vec::with_capacity(n as usize);
    for pair in raw.chunks_exact(8) {
        let p = i32::from_le_bytes(pair[..4].try_into().unwrap());
        let l = i32::from_le_bytes(pair[4..].try_into().unwrap());
        args.push(read_string(c, p, l)?);
    }
    Ok(args)
}

pub(crate) fn add_to_linker<P: Platform + 'static>(
    linker: &mut Linker<State<P>>,
) -> Result<(), crate::rt::Error> {
    let m = "sora:app/proc@0.2.0";
    linker.func_wrap(
        m,
        "run",
        |mut c: Cx<'_, P>, nptr: i32, nlen: i32, aptr: i32, n: i32, ret: i32| {
            require(&mut c, Capability::Proc)?;
            let name = read_string(&mut c, nptr, nlen)?;
            let args = read_args(&mut c, aptr, n)?;
            let r = c.data_mut().platform.proc_run(&name, &args);
            write_result(
                &mut c,
                ret,
                r.as_ref().map(|()| &[][..]).map_err(String::as_str),
            )
        },
    )?;
    linker.func_wrap(
        m,
        "spawn",
        |mut c: Cx<'_, P>,
         nptr: i32,
         nlen: i32,
         aptr: i32,
         n: i32,
         eptr: i32,
         en: i32,
         ret: i32| {
            require(&mut c, Capability::Proc)?;
            let name = read_string(&mut c, nptr, nlen)?;
            let args = read_args(&mut c, aptr, n)?;
            let max = sora_host_common::ipc::MAX_ENDS;
            if en < 0 || en as usize > max {
                return Err(crate::rt::err("pontas demais"));
            }
            if en > 0 {
                require(&mut c, Capability::Ipc)?;
            }
            let raw = read_bytes(&mut c, eptr, en * 4, max * 4)?;
            let ends: Vec<u32> = raw
                .chunks_exact(4)
                .map(|b| u32::from_le_bytes(b.try_into().unwrap()))
                .collect();
            let r = c.data_mut().platform.proc_spawn(&name, &args, &ends);
            let ok = r.as_ref().map(|id| id.to_le_bytes());
            write_result(
                &mut c,
                ret,
                ok.as_ref().map(|b| &b[..]).map_err(|e| e.as_str()),
            )
        },
    )?;
    // spawn-io(nome, args, pontas, io{stdin, stdout, stderr: option<u32>}) -> result<u32, string>
    linker.func_wrap(
        m,
        "spawn-io",
        |mut c: Cx<'_, P>,
         nptr: i32,
         nlen: i32,
         aptr: i32,
         n: i32,
         eptr: i32,
         en: i32,
         it: i32,
         iv: i32,
         ot: i32,
         ov: i32,
         et: i32,
         ev: i32,
         ret: i32| {
            require(&mut c, Capability::Proc)?;
            let name = read_string(&mut c, nptr, nlen)?;
            let args = read_args(&mut c, aptr, n)?;
            let max = sora_host_common::ipc::MAX_ENDS;
            if en < 0 || en as usize > max {
                return Err(crate::rt::err("pontas demais"));
            }
            let raw = read_bytes(&mut c, eptr, en * 4, max * 4)?;
            let mut ends: Vec<u32> = Vec::new();
            let mut mask = 0u8;
            for (bit, (tag, val)) in [(it, iv), (ot, ov), (et, ev)].into_iter().enumerate() {
                if tag != 0 {
                    mask |= 1 << bit;
                    ends.push(val as u32);
                }
            }
            ends.extend(
                raw.chunks_exact(4)
                    .map(|b| u32::from_le_bytes(b.try_into().unwrap())),
            );
            if !ends.is_empty() {
                require(&mut c, Capability::Ipc)?;
            }
            if ends.len() > max {
                return Err(crate::rt::err("pontas demais"));
            }
            let r = c.data_mut().platform.proc_spawn_io(&name, &args, &ends, mask);
            let ok = r.as_ref().map(|id| id.to_le_bytes());
            write_result(
                &mut c,
                ret,
                ok.as_ref().map(|b| &b[..]).map_err(|e| e.as_str()),
            )
        },
    )?;
    linker.func_wrap(
        m,
        "wait",
        |mut c: Cx<'_, P>, pid: i32, timeout: i32, ret: i32| {
            require(&mut c, Capability::Proc)?;
            let r = c.data_mut().platform.proc_wait(pid as u32, timeout as u32);
            let mut rec = [0u8; 16];
            if let Some(res) = r {
                rec[0] = 1;
                if let Err(msg) = res {
                    let (p, l) = write_string(&mut c, &msg)?;
                    rec[4] = 1;
                    rec[8..12].copy_from_slice(&p.to_le_bytes());
                    rec[12..16].copy_from_slice(&l.to_le_bytes());
                }
            }
            write_bytes(&mut c, ret, &rec)
        },
    )?;
    linker.func_wrap(
        m,
        "wait-code",
        |mut c: Cx<'_, P>, pid: i32, timeout: i32, ret: i32| {
            require(&mut c, Capability::Proc)?;
            let r = c.data_mut().platform.proc_wait(pid as u32, timeout as u32);
            // option<exit-status>: tag @0, code @4, option<string> (tag @8, ptr @12, len @16).
            let mut rec = [0u8; 20];
            if let Some(res) = r {
                rec[0] = 1;
                rec[4] = sora_host_common::proc::exit_code(&res);
                if let Err(msg) = res {
                    let (p, l) = write_string(&mut c, &msg)?;
                    rec[8] = 1;
                    rec[12..16].copy_from_slice(&p.to_le_bytes());
                    rec[16..20].copy_from_slice(&l.to_le_bytes());
                }
            }
            write_bytes(&mut c, ret, &rec)
        },
    )?;
    // kill(job) -> result<_, string> / kill-pid(pid) -> result<_, string> (I0)
    linker.func_wrap(m, "kill", |mut c: Cx<'_, P>, job: i32, ret: i32| {
        require(&mut c, Capability::Proc)?;
        let r = c.data_mut().platform.proc_kill(job as u32);
        write_result(
            &mut c,
            ret,
            r.as_ref().map(|()| &[][..]).map_err(String::as_str),
        )
    })?;
    linker.func_wrap(m, "kill-pid", |mut c: Cx<'_, P>, pid: i32, ret: i32| {
        require(&mut c, Capability::ProcAdmin)?;
        let r = c.data_mut().platform.proc_kill_pid(pid as u32);
        write_result(
            &mut c,
            ret,
            r.as_ref().map(|()| &[][..]).map_err(String::as_str),
        )
    })?;
    linker.func_wrap(m, "list-apps", |mut c: Cx<'_, P>, ret: i32| {
        require(&mut c, Capability::Proc)?;
        let names = c.data_mut().platform.proc_list();
        let refs: Vec<&str> = names.iter().map(String::as_str).collect();
        let list = write_string_list(&mut c, &refs, 1)?;
        write_pair(&mut c, ret, list)
    })?;
    Ok(())
}
