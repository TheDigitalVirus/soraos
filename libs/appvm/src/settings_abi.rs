//! `sora:app/settings` pela ABI canônica, à mão.
//!
//! - `get(key: string) -> string`: o resultado (ptr, len) vai em `ret` (8 bytes).
//! - `set(key, value) -> result<_, string>`: como em `fs.mkdir` (disc @0; erro: string @4).

use sora_host_common::Capability;
use crate::rt::Linker;

use crate::{Cx, Platform, State, read_string, require, write_bytes, write_result, write_string};

pub(crate) fn add_to_linker<P: Platform + 'static>(
    linker: &mut Linker<State<P>>,
) -> Result<(), crate::rt::Error> {
    let m = "sora:app/settings@0.2.0";
    linker.func_wrap(m, "get", |mut c: Cx<'_, P>, kptr: i32, klen: i32, ret: i32| {
        require(&mut c, Capability::Settings)?;
        let key = read_string(&mut c, kptr, klen)?;
        let value = c.data_mut().platform.settings_get(&key);
        let (p, l) = write_string(&mut c, &value)?;
        let mut rec = [0u8; 8];
        rec[..4].copy_from_slice(&p.to_le_bytes());
        rec[4..].copy_from_slice(&l.to_le_bytes());
        write_bytes(&mut c, ret, &rec)
    })?;
    linker.func_wrap(
        m,
        "set",
        |mut c: Cx<'_, P>, kptr: i32, klen: i32, vptr: i32, vlen: i32, ret: i32| {
            require(&mut c, Capability::Settings)?;
            let key = read_string(&mut c, kptr, klen)?;
            let value = read_string(&mut c, vptr, vlen)?;
            let r = c.data_mut().platform.settings_set(&key, &value);
            write_result(&mut c, ret, r.as_ref().map(|()| &[][..]).map_err(|e| e.as_str()))
        },
    )?;
    Ok(())
}
