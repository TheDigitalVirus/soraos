//! `sora:app/update` (C9b) pela ABI canônica, à mão.
//!
//! As duas funções devolvem `result<record, string>` por ponteiro de retorno.
//! Os records têm `u64`, então tudo é alinhado a 8: discriminante em @0 e a
//! carga em @8.
//! - `boot-status` (32 bytes): slot (ptr, len) @0, generation u64 @8,
//!   fell-back u8 @16, staged u64 @24 → resultado com 40 bytes.
//! - `installed` (24 bytes): slot (ptr, len) @0, generation u64 @8,
//!   files u32 @16 → resultado com 32 bytes.
//! - Erro: string (ptr, len) @8.

use alloc::string::String;
use sora_host_common::Capability;
use sora_host_common::update::slot_name;
use crate::rt::Linker;

use crate::pkg_abi::text_result;
use crate::{Cx, Platform, State, read_bytes, read_string, require, write_bytes, write_result, write_string};

/// Maior imagem aceita de uma vez pelo `image-write` (um pedaço).
const MAX_CHUNK: usize = 8 * 1024 * 1024;

/// Grava `result<T, string>` com carga alinhada a 8 (`T` com `size` bytes).
fn write_result8<P>(
    c: &mut Cx<'_, P>,
    ret: i32,
    size: usize,
    r: Result<&[u8], &str>,
) -> Result<(), crate::rt::Error> {
    let mut rec = alloc::vec![0u8; 8 + size];
    match r {
        Ok(payload) => rec[8..8 + payload.len()].copy_from_slice(payload),
        Err(msg) => {
            let (p, l) = write_string(c, msg)?;
            rec[0] = 1;
            rec[8..12].copy_from_slice(&p.to_le_bytes());
            rec[12..16].copy_from_slice(&l.to_le_bytes());
        }
    }
    write_bytes(c, ret, &rec)
}

/// Maior índice assinado aceito.
const MAX_INDEX: usize = 64 * 1024;

fn installed_result<P>(
    c: &mut Cx<'_, P>,
    ret: i32,
    r: Result<sora_host_common::update::Installed, String>,
) -> Result<(), crate::rt::Error> {
    match r {
        Ok(i) => {
            let (p, l) = write_string(c, slot_name(i.slot))?;
            let mut rec = [0u8; 24];
            rec[0..4].copy_from_slice(&p.to_le_bytes());
            rec[4..8].copy_from_slice(&l.to_le_bytes());
            rec[8..16].copy_from_slice(&i.generation.to_le_bytes());
            rec[16..20].copy_from_slice(&i.files.to_le_bytes());
            write_result8(c, ret, 24, Ok(&rec))
        }
        Err(e) => write_result8(c, ret, 24, Err(&e)),
    }
}

pub(crate) fn add_to_linker<P: Platform + 'static>(
    linker: &mut Linker<State<P>>,
) -> Result<(), crate::rt::Error> {
    let m = "sora:app/update@0.2.0";
    linker.func_wrap(m, "status", |mut c: Cx<'_, P>, ret: i32| {
        require(&mut c, Capability::Update)?;
        match c.data_mut().platform.update_status() {
            Ok(s) => {
                let (p, l) = write_string(&mut c, slot_name(s.slot))?;
                let mut rec = [0u8; 32];
                rec[0..4].copy_from_slice(&p.to_le_bytes());
                rec[4..8].copy_from_slice(&l.to_le_bytes());
                rec[8..16].copy_from_slice(&s.generation.to_le_bytes());
                rec[16] = u8::from(s.fell_back);
                rec[24..32].copy_from_slice(&s.staged.to_le_bytes());
                write_result8(&mut c, ret, 32, Ok(&rec))
            }
            Err(e) => write_result8(&mut c, ret, 32, Err(&e)),
        }
    })?;
    linker.func_wrap(
        m,
        "install",
        |mut c: Cx<'_, P>, ptr: i32, len: i32, ret: i32| {
            require(&mut c, Capability::Update)?;
            let url = read_string(&mut c, ptr, len)?;
            let r = c.data_mut().platform.update_install(&url);
            installed_result(&mut c, ret, r)
        },
    )?;
    linker.func_wrap(
        m,
        "check",
        |mut c: Cx<'_, P>, cptr: i32, clen: i32, dptr: i32, dlen: i32, ret: i32| {
            require(&mut c, Capability::Update)?;
            let channel = read_string(&mut c, cptr, clen)?;
            let data = read_bytes(&mut c, dptr, dlen, MAX_INDEX)?;
            let r = c.data_mut().platform.update_check(&channel, &data);
            text_result(&mut c, ret, r)
        },
    )?;
    linker.func_wrap(
        m,
        "files",
        |mut c: Cx<'_, P>, cptr: i32, clen: i32, dptr: i32, dlen: i32, ret: i32| {
            require(&mut c, Capability::Update)?;
            let channel = read_string(&mut c, cptr, clen)?;
            let data = read_bytes(&mut c, dptr, dlen, MAX_INDEX)?;
            let r = c.data_mut().platform.update_files(&channel, &data);
            text_result(&mut c, ret, r)
        },
    )?;
    linker.func_wrap(m, "image-begin", |mut c: Cx<'_, P>, size: i64, ret: i32| {
        require(&mut c, Capability::Update)?;
        let r = c.data_mut().platform.update_image_begin(size as u64);
        write_result(&mut c, ret, r.as_ref().map(|()| &[][..]).map_err(|e| e.as_str()))
    })?;
    linker.func_wrap(m, "image-write", |mut c: Cx<'_, P>, ptr: i32, len: i32, ret: i32| {
        require(&mut c, Capability::Update)?;
        let data = read_bytes(&mut c, ptr, len, MAX_CHUNK)?;
        let r = c.data_mut().platform.update_image_write(&data);
        write_result(&mut c, ret, r.as_ref().map(|()| &[][..]).map_err(|e| e.as_str()))
    })?;
    linker.func_wrap(m, "image-commit", |mut c: Cx<'_, P>, ret: i32| {
        require(&mut c, Capability::Update)?;
        let r = c.data_mut().platform.update_image_commit();
        installed_result(&mut c, ret, r)
    })?;
    Ok(())
}
