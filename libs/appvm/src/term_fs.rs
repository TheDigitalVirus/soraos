//! `sora:app/term` e `sora:app/fs` (A2a) pela ABI canônica, à mão.
//!
//! Layouts de retorno (ponteiro de retorno `ret`):
//! - `tuple<u32, u32>`: 8 bytes.
//! - `option<string>`: disc u8 @0, ptr @4, len @8.
//! - `result<list<u8>, string>`: disc @0; ok: (ptr, len) @4; err: string @4.
//! - `dir-entry { name: string, is-dir: bool, size: u64 }`: 24 bytes, alinhado
//!   a 8 — name @0, is-dir @8, size @16.

use alloc::format;
use alloc::string::ToString;
use alloc::vec::Vec;

use sora_host_common::Capability;
use sora_host_common::fs::MAX_FILE;
use crate::rt::Linker;

use crate::{
    Cx, Platform, State, alloc, read_bytes, read_string, require, write_bytes, write_list,
    write_result, write_string,
};

fn module(name: &str) -> alloc::string::String {
    format!("sora:app/{name}@0.2.0")
}

fn pair(a: i32, b: i32) -> [u8; 8] {
    let mut rec = [0u8; 8];
    rec[..4].copy_from_slice(&a.to_le_bytes());
    rec[4..].copy_from_slice(&b.to_le_bytes());
    rec
}

pub(crate) fn add_to_linker<P: Platform + 'static>(
    linker: &mut Linker<State<P>>,
) -> Result<(), crate::rt::Error> {
    let term = module("term");
    linker.func_wrap(&term, "write", |mut c: Cx<'_, P>, ptr: i32, len: i32| {
        require(&mut c, Capability::Term)?;
        let text = read_string(&mut c, ptr, len)?;
        c.data_mut().platform.term_write(&text);
        Ok(())
    })?;
    linker.func_wrap(&term, "size", |mut c: Cx<'_, P>, ret: i32| {
        require(&mut c, Capability::Term)?;
        let (cols, rows) = c.data_mut().platform.term_size();
        write_bytes(&mut c, ret, &pair(cols as i32, rows as i32))
    })?;
    linker.func_wrap(&term, "read-line", |mut c: Cx<'_, P>, ret: i32| {
        require(&mut c, Capability::Term)?;
        let mut rec = [0u8; 12];
        if let Some(line) = c.data_mut().platform.term_read_line() {
            let (p, l) = write_string(&mut c, &line)?;
            rec[0] = 1;
            rec[4..].copy_from_slice(&pair(p, l));
        }
        write_bytes(&mut c, ret, &rec)
    })?;

    // option<key>: disc @0; key { code u8 @4, ch u32 @8, ctrl u8 @12 }
    linker.func_wrap(&term, "read-key", |mut c: Cx<'_, P>, ret: i32| {
        require(&mut c, Capability::Term)?;
        let mut rec = [0u8; 16];
        if let Some(k) = c.data_mut().platform.term_read_key() {
            rec[0] = 1;
            rec[4] = k.code as u8;
            rec[8..12].copy_from_slice(&(k.ch as u32).to_le_bytes());
            rec[12] = u8::from(k.ctrl);
        }
        write_bytes(&mut c, ret, &rec)
    })?;

    let fs = module("fs");
    linker.func_wrap(
        &fs,
        "read",
        |mut c: Cx<'_, P>, ptr: i32, len: i32, ret: i32| {
            require(&mut c, Capability::Fs)?;
            let path = read_string(&mut c, ptr, len)?;
            let path = sora_host_common::fs::resolve(&c.data().cwd, &path);
            match c.data_mut().platform.read(&path) {
                Ok(data) => {
                    let (p, l) = write_list(&mut c, &data)?;
                    write_result(&mut c, ret, Ok(&pair(p, l)))
                }
                Err(e) => write_result(&mut c, ret, Err(&e.to_string())),
            }
        },
    )?;
    linker.func_wrap(
        &fs,
        "write",
        |mut c: Cx<'_, P>, ptr: i32, len: i32, dptr: i32, dlen: i32, ret: i32| {
            require(&mut c, Capability::Fs)?;
            let path = read_string(&mut c, ptr, len)?;
            let path = sora_host_common::fs::resolve(&c.data().cwd, &path);
            let r = match read_bytes(&mut c, dptr, dlen, MAX_FILE) {
                Ok(data) => c
                    .data_mut()
                    .platform
                    .write(&path, &data)
                    .map_err(|e| e.to_string()),
                Err(_) => Err(sora_host_common::fs::FsError::TooLarge.to_string()),
            };
            write_result(
                &mut c,
                ret,
                r.as_ref().map(|()| &[][..]).map_err(|e| e.as_str()),
            )
        },
    )?;
    linker.func_wrap(
        &fs,
        "list-dir",
        |mut c: Cx<'_, P>, ptr: i32, len: i32, ret: i32| {
            require(&mut c, Capability::Fs)?;
            let path = read_string(&mut c, ptr, len)?;
            let path = sora_host_common::fs::resolve(&c.data().cwd, &path);
            match c.data_mut().platform.list(&path) {
                Ok(entries) => {
                    let mut rec = Vec::with_capacity(entries.len() * 24);
                    for e in &entries {
                        let (p, l) = write_string(&mut c, &e.name)?;
                        let mut item = [0u8; 24];
                        item[..8].copy_from_slice(&pair(p, l));
                        item[8] = u8::from(e.is_dir);
                        item[16..].copy_from_slice(&e.size.to_le_bytes());
                        rec.extend_from_slice(&item);
                    }
                    let arr = alloc(&mut c, 8, rec.len() as i32)?;
                    write_bytes(&mut c, arr, &rec)?;
                    write_result(&mut c, ret, Ok(&pair(arr, entries.len() as i32)))
                }
                Err(e) => write_result(&mut c, ret, Err(&e.to_string())),
            }
        },
    )?;
    for (name, op) in [("mkdir", 0u8), ("remove", 1)] {
        linker.func_wrap(
            &fs,
            name,
            move |mut c: Cx<'_, P>, ptr: i32, len: i32, ret: i32| {
                require(&mut c, Capability::Fs)?;
                let path = read_string(&mut c, ptr, len)?;
            let path = sora_host_common::fs::resolve(&c.data().cwd, &path);
                let p = &mut c.data_mut().platform;
                let r = if op == 0 {
                    p.mkdir(&path)
                } else {
                    p.remove(&path)
                };
                let r = r.map_err(|e| e.to_string());
                write_result(
                    &mut c,
                    ret,
                    r.as_ref().map(|()| &[][..]).map_err(|e| e.as_str()),
                )
            },
        )?;
    }

    // Diretório de trabalho (U0e): `chdir` confere que é uma pasta; os filhos herdam.
    linker.func_wrap(
        &fs,
        "chdir",
        |mut c: Cx<'_, P>, ptr: i32, len: i32, ret: i32| {
            require(&mut c, Capability::Fs)?;
            let path = read_string(&mut c, ptr, len)?;
            let path = sora_host_common::fs::resolve(&c.data().cwd, &path);
            let r = c.data_mut().platform.list(&path).map_err(|e| e.to_string());
            if r.is_ok() {
                let st = c.data_mut();
                st.cwd = path.clone();
                st.wasi_files.set_cwd(&path);
                st.platform.cwd_changed(&path);
            }
            write_result(&mut c, ret, r.as_ref().map(|_| &[][..]).map_err(|e| e.as_str()))
        },
    )?;
    linker.func_wrap(&fs, "getcwd", |mut c: Cx<'_, P>, ret: i32| {
        require(&mut c, Capability::Fs)?;
        let cwd = format!("/{}", c.data().cwd);
        let (p, l) = write_string(&mut c, &cwd)?;
        write_bytes(&mut c, ret, &pair(p, l))
    })?;

    // sora:app/handle (H1): handles de arquivo com direitos, sobre a pasta pessoal.
    let hd = module("handle");
    linker.func_wrap(
        &hd,
        "open",
        |mut c: Cx<'_, P>, ptr: i32, len: i32, rights: i32, create: i32, ret: i32| {
            require(&mut c, Capability::Fs)?;
            let path = read_string(&mut c, ptr, len)?;
            let path = sora_host_common::fs::resolve(&c.data().cwd, &path);
            let st = c.data_mut();
            let r = st
                .files
                .open(&mut st.platform, &path, rights as u32, create != 0);
            res_u32(&mut c, ret, r)
        },
    )?;
    linker.func_wrap(
        &hd,
        "read",
        |mut c: Cx<'_, P>, h: i32, off: i64, len: i32, ret: i32| {
            require(&mut c, Capability::Fs)?;
            let st = c.data_mut();
            match st.files.read(&mut st.platform, h as u32, off as u64, len as u32) {
                Ok(data) => {
                    let (p, l) = write_list(&mut c, &data)?;
                    write_result(&mut c, ret, Ok(&pair(p, l)))
                }
                Err(e) => write_result(&mut c, ret, Err(&e)),
            }
        },
    )?;
    linker.func_wrap(
        &hd,
        "write",
        |mut c: Cx<'_, P>, h: i32, off: i64, dptr: i32, dlen: i32, ret: i32| {
            require(&mut c, Capability::Fs)?;
            let r = match read_bytes(&mut c, dptr, dlen, MAX_FILE) {
                Ok(data) => {
                    let st = c.data_mut();
                    st.files.write(&mut st.platform, h as u32, off as u64, &data)
                }
                Err(_) => Err(sora_host_common::fs::FsError::TooLarge.to_string()),
            };
            res_u32(&mut c, ret, r)
        },
    )?;
    linker.func_wrap(&hd, "size", |mut c: Cx<'_, P>, h: i32, ret: i32| {
        require(&mut c, Capability::Fs)?;
        let st = c.data_mut();
        let r = st.files.size(&mut st.platform, h as u32);
        res_u32(&mut c, ret, r)
    })?;
    linker.func_wrap(&hd, "dup", |mut c: Cx<'_, P>, h: i32, rights: i32, ret: i32| {
        require(&mut c, Capability::Fs)?;
        let r = c.data_mut().files.dup(h as u32, rights as u32);
        res_u32(&mut c, ret, r)
    })?;
    linker.func_wrap(&hd, "close", |mut c: Cx<'_, P>, h: i32, ret: i32| {
        require(&mut c, Capability::Fs)?;
        let r = c.data_mut().files.close(h as u32);
        write_result(&mut c, ret, r.as_ref().map(|()| &[][..]).map_err(|e| e.as_str()))
    })?;
    Ok(())
}

/// `result<u32, string>` no layout canônico (disc @0, payload @4).
fn res_u32<P>(
    c: &mut Cx<'_, P>,
    ret: i32,
    r: Result<u32, alloc::string::String>,
) -> Result<(), crate::rt::Error> {
    match r {
        Ok(v) => write_result(c, ret, Ok(&v.to_le_bytes())),
        Err(e) => write_result(c, ret, Err(&e)),
    }
}
