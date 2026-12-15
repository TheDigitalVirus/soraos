//! `sora:app/pkg` (I4b, ADR-037) pela ABI canônica, à mão.
//!
//! - `index(data: list<u8>) -> result<string, string>` e `install(name, data) -> result<string, string>`:
//!   disc @0, string (ptr, len) @4 (tanto no ok quanto no erro).
//! - `installed() -> string`: (ptr, len) em `ret` (8 bytes).
//! - `remove(name) -> result<_, string>`: como em `fs.mkdir`.

use alloc::string::String;

use crate::rt::Linker;
use sora_host_common::Capability;

use crate::{Cx, Platform, State, read_bytes, read_string, require, write_bytes, write_result, write_string};

/// Maior pacote aceito (cabeçalho + manifesto + componente, com folga).
const MAX_PKG_DATA: usize = 34 * 1024 * 1024;

pub(crate) fn text_result<P>(c: &mut Cx<'_, P>, ret: i32, r: Result<String, String>) -> Result<(), crate::rt::Error> {
    match r {
        Ok(text) => {
            let (p, l) = write_string(c, &text)?;
            let mut payload = [0u8; 8];
            payload[..4].copy_from_slice(&p.to_le_bytes());
            payload[4..].copy_from_slice(&l.to_le_bytes());
            write_result(c, ret, Ok(&payload))
        }
        Err(e) => write_result(c, ret, Err(&e)),
    }
}

pub(crate) fn add_to_linker<P: Platform + 'static>(
    linker: &mut Linker<State<P>>,
) -> Result<(), crate::rt::Error> {
    let m = "sora:app/pkg@0.2.0";
    linker.func_wrap(m, "index", |mut c: Cx<'_, P>, ptr: i32, len: i32, ret: i32| {
        require(&mut c, Capability::Pkg)?;
        let data = read_bytes(&mut c, ptr, len, MAX_PKG_DATA)?;
        let r = c.data_mut().platform.pkg_index(&data);
        text_result(&mut c, ret, r)
    })?;
    linker.func_wrap(
        m,
        "install",
        |mut c: Cx<'_, P>, nptr: i32, nlen: i32, dptr: i32, dlen: i32, ret: i32| {
            require(&mut c, Capability::Pkg)?;
            let name = read_string(&mut c, nptr, nlen)?;
            let data = read_bytes(&mut c, dptr, dlen, MAX_PKG_DATA)?;
            let r = c.data_mut().platform.pkg_install(&name, &data);
            text_result(&mut c, ret, r)
        },
    )?;
    linker.func_wrap(m, "installed", |mut c: Cx<'_, P>, ret: i32| {
        require(&mut c, Capability::Pkg)?;
        let text = c.data_mut().platform.pkg_list();
        let (p, l) = write_string(&mut c, &text)?;
        let mut rec = [0u8; 8];
        rec[..4].copy_from_slice(&p.to_le_bytes());
        rec[4..].copy_from_slice(&l.to_le_bytes());
        write_bytes(&mut c, ret, &rec)
    })?;
    linker.func_wrap(m, "remove", |mut c: Cx<'_, P>, ptr: i32, len: i32, ret: i32| {
        require(&mut c, Capability::Pkg)?;
        let name = read_string(&mut c, ptr, len)?;
        let r = c.data_mut().platform.pkg_remove(&name);
        write_result(&mut c, ret, r.as_ref().map(|()| &[][..]).map_err(|e| e.as_str()))
    })?;
    Ok(())
}
