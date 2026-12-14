//! `sora:app/ipc` (A4a) pela ABI canônica, à mão.
//!
//! - `channel() -> result<tuple<u32, u32>, string>`: 12 bytes em `ret`.
//! - `send(end, msg: list<u8>) -> result<_, string>`: (end, ptr, len, ret).
//! - `recv(end, timeout-ms) -> result<option<list<u8>>, string>`: 16 bytes em
//!   `ret` — disc do result @0; ok: disc da option @4, lista @8/@12; err:
//!   string @4/@8.
//! - `send-handle(end, h, rights) -> result<_, string>`: (end, h, rights, ret) (H1, passo 3).
//! - `recv-handle(end, timeout-ms) -> result<option<u32>, string>`: 12 bytes em `ret` — disc @0;
//!   ok: disc da option @4, handle @8; err: string @4/@8.
//! - `send-surface(end, surface, rights) -> result<_, string>` e
//!   `recv-surface(end, timeout-ms) -> result<option<u32>, string>`: como `send-handle` /
//!   `recv-handle` (H1, passo 4; só no Core).
//! - `close(end)`.
//! - `inherited() -> list<u32>`: (ptr, n) em `ret`.

use alloc::string::String;
use alloc::vec::Vec;

use sora_host_common::Capability;
use sora_host_common::ipc::MAX_MSG;
use crate::rt::Linker;

use crate::wasi::write_pair;
use crate::{
    Cx, Platform, State, alloc, read_bytes, require, write_bytes, write_list, write_result,
    write_string,
};

pub(crate) fn add_to_linker<P: Platform + 'static>(
    linker: &mut Linker<State<P>>,
) -> Result<(), crate::rt::Error> {
    let m = "sora:app/ipc@0.2.0";
    linker.func_wrap(m, "channel", |mut c: Cx<'_, P>, ret: i32| {
        require(&mut c, Capability::Ipc)?;
        let r = c.data_mut().platform.ipc_channel();
        let ok = r.as_ref().map(|(a, b)| {
            let mut p = [0u8; 8];
            p[..4].copy_from_slice(&a.to_le_bytes());
            p[4..].copy_from_slice(&b.to_le_bytes());
            p
        });
        write_result(
            &mut c,
            ret,
            ok.as_ref().map(|p| &p[..]).map_err(|e| e.as_str()),
        )
    })?;
    linker.func_wrap(
        m,
        "send",
        |mut c: Cx<'_, P>, end: i32, ptr: i32, len: i32, ret: i32| {
            require(&mut c, Capability::Ipc)?;
            // Uma mensagem grande demais vira erro da ABI, não trap.
            let r = if len as u32 as usize > MAX_MSG {
                c.data_mut()
                    .platform
                    .ipc_send(end as u32, &alloc::vec![0; MAX_MSG + 1])
            } else {
                let msg = read_bytes(&mut c, ptr, len, MAX_MSG)?;
                c.data_mut().platform.ipc_send(end as u32, &msg)
            };
            write_result(
                &mut c,
                ret,
                r.as_ref().map(|()| &[][..]).map_err(String::as_str),
            )
        },
    )?;
    linker.func_wrap(
        m,
        "recv",
        |mut c: Cx<'_, P>, end: i32, timeout: i32, ret: i32| {
            require(&mut c, Capability::Ipc)?;
            let r = c.data_mut().platform.ipc_recv(end as u32, timeout as u32);
            let mut rec = [0u8; 16];
            match r {
                Ok(Some(msg)) => {
                    let (p, l) = write_list(&mut c, &msg)?;
                    rec[4] = 1;
                    rec[8..12].copy_from_slice(&p.to_le_bytes());
                    rec[12..16].copy_from_slice(&l.to_le_bytes());
                }
                Ok(None) => {}
                Err(e) => {
                    let (p, l) = write_string(&mut c, &e)?;
                    rec[0] = 1;
                    rec[4..8].copy_from_slice(&p.to_le_bytes());
                    rec[8..12].copy_from_slice(&l.to_le_bytes());
                }
            }
            write_bytes(&mut c, ret, &rec)
        },
    )?;
    linker.func_wrap(
        m,
        "send-handle",
        |mut c: Cx<'_, P>, end: i32, h: i32, rights: i32, ret: i32| {
            require(&mut c, Capability::Ipc)?;
            require(&mut c, Capability::Fs)?;
            let st = c.data_mut();
            let r = match st.files.export(h as u32, rights as u32) {
                Ok(g) => st.platform.ipc_send_grant(end as u32, g),
                Err(e) => Err(e),
            };
            write_result(
                &mut c,
                ret,
                r.as_ref().map(|()| &[][..]).map_err(String::as_str),
            )
        },
    )?;
    linker.func_wrap(
        m,
        "recv-handle",
        |mut c: Cx<'_, P>, end: i32, timeout: i32, ret: i32| {
            require(&mut c, Capability::Ipc)?;
            require(&mut c, Capability::Fs)?;
            let st = c.data_mut();
            let r = match st.platform.ipc_recv_grant(end as u32, timeout as u32) {
                Ok(Some(g)) => st.files.import(g).map(Some),
                Ok(None) => Ok(None),
                Err(e) => Err(e),
            };
            let mut rec = [0u8; 12];
            match r {
                Ok(Some(h)) => {
                    rec[4] = 1;
                    rec[8..12].copy_from_slice(&h.to_le_bytes());
                }
                Ok(None) => {}
                Err(e) => {
                    let (p, l) = write_string(&mut c, &e)?;
                    rec[0] = 1;
                    rec[4..8].copy_from_slice(&p.to_le_bytes());
                    rec[8..12].copy_from_slice(&l.to_le_bytes());
                }
            }
            write_bytes(&mut c, ret, &rec)
        },
    )?;
    linker.func_wrap(
        m,
        "send-surface",
        |mut c: Cx<'_, P>, end: i32, surface: i32, rights: i32, ret: i32| {
            require(&mut c, Capability::Ipc)?;
            require(&mut c, Capability::Gfx)?;
            let r = c
                .data_mut()
                .platform
                .ipc_send_surface(end as u32, surface as u32, rights as u32);
            write_result(
                &mut c,
                ret,
                r.as_ref().map(|()| &[][..]).map_err(String::as_str),
            )
        },
    )?;
    linker.func_wrap(
        m,
        "recv-surface",
        |mut c: Cx<'_, P>, end: i32, timeout: i32, ret: i32| {
            require(&mut c, Capability::Ipc)?;
            require(&mut c, Capability::Gfx)?;
            let r = c
                .data_mut()
                .platform
                .ipc_recv_surface(end as u32, timeout as u32);
            let mut rec = [0u8; 12];
            match r {
                Ok(Some(id)) => {
                    rec[4] = 1;
                    rec[8..12].copy_from_slice(&id.to_le_bytes());
                }
                Ok(None) => {}
                Err(e) => {
                    let (p, l) = write_string(&mut c, &e)?;
                    rec[0] = 1;
                    rec[4..8].copy_from_slice(&p.to_le_bytes());
                    rec[8..12].copy_from_slice(&l.to_le_bytes());
                }
            }
            write_bytes(&mut c, ret, &rec)
        },
    )?;
    linker.func_wrap(m, "close", |mut c: Cx<'_, P>, end: i32| {
        require(&mut c, Capability::Ipc)?;
        c.data_mut().platform.ipc_close(end as u32);
        Ok(())
    })?;
    linker.func_wrap(m, "inherited", |mut c: Cx<'_, P>, ret: i32| {
        require(&mut c, Capability::Ipc)?;
        let ends = c.data_mut().platform.ipc_inherited();
        let bytes: Vec<u8> = ends.iter().flat_map(|e| e.to_le_bytes()).collect();
        let arr = alloc(&mut c, 4, bytes.len() as i32)?;
        write_bytes(&mut c, arr, &bytes)?;
        write_pair(&mut c, ret, (arr, ends.len() as i32))
    })?;
    Ok(())
}
