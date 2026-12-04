//! `sora:app/proc` (A2b) pela ABI canônica, à mão.
//!
//! - `run(name: string, args: list<string>) -> result<_, string>`: parâmetros
//!   achatados (name ptr, len, args ptr, n, ret); `args` é um vetor de (ptr, len).
//! - `list-apps() -> list<string>`: (ptr, n) em `ret`.

use alloc::string::String;
use alloc::vec::Vec;

use sora_host_common::Capability;
use sora_host_common::proc::MAX_ARGS;
use wasmi::Linker;

use crate::wasi::{write_pair, write_string_list};
use crate::{Cx, Platform, State, read_bytes, read_string, require, write_result};

pub(crate) fn add_to_linker<P: Platform + 'static>(
    linker: &mut Linker<State<P>>,
) -> Result<(), wasmi::Error> {
    let m = "sora:app/proc@0.2.0";
    linker.func_wrap(
        m,
        "run",
        |mut c: Cx<'_, P>, nptr: i32, nlen: i32, aptr: i32, n: i32, ret: i32| {
            require(&mut c, Capability::Proc)?;
            let name = read_string(&c, nptr, nlen)?;
            if n < 0 || n as usize > MAX_ARGS {
                return Err(wasmi::Error::new("argumentos demais"));
            }
            let raw = read_bytes(&c, aptr, n * 8, MAX_ARGS * 8)?;
            let mut args = Vec::with_capacity(n as usize);
            for pair in raw.chunks_exact(8) {
                let p = i32::from_le_bytes(pair[..4].try_into().unwrap());
                let l = i32::from_le_bytes(pair[4..].try_into().unwrap());
                args.push(read_string(&c, p, l)?);
            }
            let r = c.data_mut().platform.proc_run(&name, &args);
            write_result(
                &mut c,
                ret,
                r.as_ref().map(|()| &[][..]).map_err(String::as_str),
            )
        },
    )?;
    linker.func_wrap(m, "list-apps", |mut c: Cx<'_, P>, ret: i32| {
        require(&mut c, Capability::Proc)?;
        let names = c.data_mut().platform.proc_list();
        let refs: Vec<&str> = names.iter().map(String::as_str).collect();
        let list = write_string_list(&mut c, &refs, 1)?;
        write_pair(&mut c, ret, list)
    })?;
    Ok(())
}
