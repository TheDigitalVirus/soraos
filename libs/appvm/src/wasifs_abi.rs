//! `wasi:filesystem` (types e preopens) pela ABI canônica, à mão (U0d, ADR-028).
//!
//! Regras e erros em `sora_host_common::wasifs`; aqui só o fio. Exige a capability `fs`. O que a
//! ABI do SORAOS não tem (links simbólicos, tempos, hash de metadados) responde `unsupported`.

use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

use sora_host_common::Capability;
use sora_host_common::wasi::VERSION;
use sora_host_common::wasifs::{self, UNSUPPORTED};

use crate::rt::Linker;
use crate::{Cx, Platform, State, read_string, write_bytes, write_list, write_string};

type Res = Result<(), crate::rt::Error>;

fn module(name: &str) -> String {
    format!("{name}@{VERSION}")
}

fn fs_cap<P>(c: &mut Cx<'_, P>) -> Res {
    crate::require(c, Capability::Fs)
}

/// `result<_, error-code>`: 2 bytes.
fn put_unit<P>(c: &mut Cx<'_, P>, ret: i32, r: Result<(), u8>) -> Res {
    let mut rec = [0u8; 2];
    if let Err(e) = r {
        rec = [1, e];
    }
    write_bytes(c, ret, &rec)
}

/// `result<u8-ou-u32, error-code>` de 8 bytes (tag @0, valor u32 @4).
fn put_u32<P>(c: &mut Cx<'_, P>, ret: i32, r: Result<u32, u8>) -> Res {
    let mut rec = [0u8; 8];
    match r {
        Ok(v) => rec[4..8].copy_from_slice(&v.to_le_bytes()),
        Err(e) => {
            rec[0] = 1;
            rec[4] = e;
        }
    }
    write_bytes(c, ret, &rec)
}

fn put_byte<P>(c: &mut Cx<'_, P>, ret: i32, r: Result<u8, u8>) -> Res {
    let rec = match r {
        Ok(v) => [0, v],
        Err(e) => [1, e],
    };
    write_bytes(c, ret, &rec)
}

fn put_stat<P>(c: &mut Cx<'_, P>, ret: i32, r: Result<wasifs::Stat, u8>) -> Res {
    // result<descriptor-stat, error-code>: tag @0; record @8 (type @8, link-count @16,
    // size @24, três option<datetime> none @32, @56, @80); 104 bytes.
    let mut rec = [0u8; 104];
    match r {
        Ok(st) => {
            rec[8] = st.kind;
            rec[16..24].copy_from_slice(&1u64.to_le_bytes());
            rec[24..32].copy_from_slice(&st.size.to_le_bytes());
            if st.mtime > 0 {
                // data-modification-timestamp: option<datetime> @56 (tag), segundos @64, ns @72.
                rec[56] = 1;
                rec[64..72].copy_from_slice(&st.mtime.to_le_bytes());
            }
        }
        Err(e) => {
            rec[0] = 1;
            rec[8] = e;
        }
    }
    write_bytes(c, ret, &rec)
}

fn unsupported_unit<P>(c: &mut Cx<'_, P>, ret: i32) -> Res {
    put_unit(c, ret, Err(UNSUPPORTED))
}

macro_rules! files {
    ($c:expr) => {{
        let st = $c.data_mut();
        (&mut st.wasi_files, &mut st.platform)
    }};
}

pub(crate) fn add_to_linker<P: Platform + 'static>(linker: &mut Linker<State<P>>) -> Result<(), crate::rt::Error> {
    let ty = module("wasi:filesystem/types");

    linker.func_wrap(&ty, "[resource-drop]descriptor", |mut c: Cx<'_, P>, h: i32| {
        c.data_mut().wasi_files.drop_resource(h as u32);
    })?;
    linker.func_wrap(&ty, "[resource-drop]directory-entry-stream", |mut c: Cx<'_, P>, h: i32| {
        c.data_mut().wasi_files.drop_resource(h as u32);
    })?;
    // Nunca criamos um `error` de `wasi:io` por falha de arquivo.
    linker.func_wrap(&ty, "filesystem-error-code", |mut c: Cx<'_, P>, _e: i32, ret: i32| {
        write_bytes(&mut c, ret, &[0, 0])
    })?;

    linker.func_wrap(&ty, "[method]descriptor.read-via-stream", |mut c: Cx<'_, P>, h: i32, off: i64, ret: i32| {
        fs_cap(&mut c)?;
        let r = c.data_mut().wasi_files.read_via_stream(h as u32, off as u64);
        put_u32(&mut c, ret, r)
    })?;
    linker.func_wrap(&ty, "[method]descriptor.write-via-stream", |mut c: Cx<'_, P>, h: i32, off: i64, ret: i32| {
        fs_cap(&mut c)?;
        let r = c.data_mut().wasi_files.write_via_stream(h as u32, Some(off as u64));
        put_u32(&mut c, ret, r)
    })?;
    linker.func_wrap(&ty, "[method]descriptor.append-via-stream", |mut c: Cx<'_, P>, h: i32, ret: i32| {
        fs_cap(&mut c)?;
        let r = c.data_mut().wasi_files.write_via_stream(h as u32, None);
        put_u32(&mut c, ret, r)
    })?;
    linker.func_wrap(&ty, "[method]descriptor.get-type", |mut c: Cx<'_, P>, h: i32, ret: i32| {
        fs_cap(&mut c)?;
        let r = c.data().wasi_files.get_type(h as u32);
        put_byte(&mut c, ret, r)
    })?;
    linker.func_wrap(&ty, "[method]descriptor.get-flags", |mut c: Cx<'_, P>, h: i32, ret: i32| {
        fs_cap(&mut c)?;
        let r = c.data().wasi_files.get_flags(h as u32).map(|f| f as u8);
        put_byte(&mut c, ret, r)
    })?;
    linker.func_wrap(&ty, "[method]descriptor.stat", |mut c: Cx<'_, P>, h: i32, ret: i32| {
        fs_cap(&mut c)?;
        let (f, p) = files!(c);
        let r = f.stat(p, h as u32);
        put_stat(&mut c, ret, r)
    })?;
    linker.func_wrap(
        &ty,
        "[method]descriptor.stat-at",
        |mut c: Cx<'_, P>, h: i32, _flags: i32, pptr: i32, plen: i32, ret: i32| {
            fs_cap(&mut c)?;
            let path = read_string(&mut c, pptr, plen)?;
            let (f, p) = files!(c);
            let r = f.stat_at(p, h as u32, &path);
            put_stat(&mut c, ret, r)
        },
    )?;
    linker.func_wrap(
        &ty,
        "[method]descriptor.open-at",
        |mut c: Cx<'_, P>, h: i32, _pf: i32, pptr: i32, plen: i32, of: i32, df: i32, ret: i32| {
            fs_cap(&mut c)?;
            let path = read_string(&mut c, pptr, plen)?;
            let (f, p) = files!(c);
            let r = f.open_at(p, h as u32, &path, of as u32, df as u32);
            put_u32(&mut c, ret, r)
        },
    )?;
    linker.func_wrap(&ty, "[method]descriptor.read-directory", |mut c: Cx<'_, P>, h: i32, ret: i32| {
        fs_cap(&mut c)?;
        let (f, p) = files!(c);
        let r = f.read_directory(p, h as u32);
        put_u32(&mut c, ret, r)
    })?;
    // result<option<directory-entry>, error-code>: 20 bytes (tag @0; option tag @4;
    // entry: type @8, nome ptr @12, len @16).
    linker.func_wrap(
        &ty,
        "[method]directory-entry-stream.read-directory-entry",
        |mut c: Cx<'_, P>, h: i32, ret: i32| {
            fs_cap(&mut c)?;
            let mut rec = [0u8; 20];
            match c.data_mut().wasi_files.next_entry(h as u32) {
                Ok(Some((kind, name))) => {
                    let (ptr, len) = write_string(&mut c, &name)?;
                    rec[4] = 1;
                    rec[8] = kind;
                    rec[12..16].copy_from_slice(&ptr.to_le_bytes());
                    rec[16..20].copy_from_slice(&len.to_le_bytes());
                }
                Ok(None) => {}
                Err(e) => {
                    rec[0] = 1;
                    rec[4] = e;
                }
            }
            write_bytes(&mut c, ret, &rec)
        },
    )?;
    linker.func_wrap(
        &ty,
        "[method]descriptor.create-directory-at",
        |mut c: Cx<'_, P>, h: i32, pptr: i32, plen: i32, ret: i32| {
            fs_cap(&mut c)?;
            let path = read_string(&mut c, pptr, plen)?;
            let (f, p) = files!(c);
            let r = f.create_directory_at(p, h as u32, &path);
            put_unit(&mut c, ret, r)
        },
    )?;
    linker.func_wrap(
        &ty,
        "[method]descriptor.remove-directory-at",
        |mut c: Cx<'_, P>, h: i32, pptr: i32, plen: i32, ret: i32| {
            fs_cap(&mut c)?;
            let path = read_string(&mut c, pptr, plen)?;
            let (f, p) = files!(c);
            let r = f.remove_directory_at(p, h as u32, &path);
            put_unit(&mut c, ret, r)
        },
    )?;
    linker.func_wrap(
        &ty,
        "[method]descriptor.unlink-file-at",
        |mut c: Cx<'_, P>, h: i32, pptr: i32, plen: i32, ret: i32| {
            fs_cap(&mut c)?;
            let path = read_string(&mut c, pptr, plen)?;
            let (f, p) = files!(c);
            let r = f.unlink_file_at(p, h as u32, &path);
            put_unit(&mut c, ret, r)
        },
    )?;
    linker.func_wrap(
        &ty,
        "[method]descriptor.rename-at",
        |mut c: Cx<'_, P>, h: i32, optr: i32, olen: i32, nh: i32, nptr: i32, nlen: i32, ret: i32| {
            fs_cap(&mut c)?;
            let old = read_string(&mut c, optr, olen)?;
            let new = read_string(&mut c, nptr, nlen)?;
            let (f, p) = files!(c);
            let r = f.rename_at(p, h as u32, &old, nh as u32, &new);
            put_unit(&mut c, ret, r)
        },
    )?;
    // read: result<tuple<list<u8>, bool>, error-code>: 16 bytes (tag @0; ptr @4, len @8, eof @12).
    linker.func_wrap(
        &ty,
        "[method]descriptor.read",
        |mut c: Cx<'_, P>, h: i32, len: i64, off: i64, ret: i32| {
            fs_cap(&mut c)?;
            let (f, p) = files!(c);
            let r = f.read(p, h as u32, (len as u64).min(sora_host_common::fs::MAX_FILE as u64), off as u64);
            let mut rec = [0u8; 16];
            match r {
                Ok((data, eof)) => {
                    let (ptr, n) = write_list(&mut c, &data)?;
                    rec[4..8].copy_from_slice(&ptr.to_le_bytes());
                    rec[8..12].copy_from_slice(&n.to_le_bytes());
                    rec[12] = u8::from(eof);
                }
                Err(e) => {
                    rec[0] = 1;
                    rec[4] = e;
                }
            }
            write_bytes(&mut c, ret, &rec)
        },
    )?;
    // write: result<filesize, error-code>: 16 bytes (tag @0; valor u64 @8; erro u8 @8).
    linker.func_wrap(
        &ty,
        "[method]descriptor.write",
        |mut c: Cx<'_, P>, h: i32, ptr: i32, len: i32, off: i64, ret: i32| {
            fs_cap(&mut c)?;
            let data = crate::read_bytes(&mut c, ptr, len, sora_host_common::fs::MAX_FILE)?;
            let (f, p) = files!(c);
            let r = f.write(p, h as u32, &data, off as u64);
            let mut rec = [0u8; 16];
            match r {
                Ok(n) => rec[8..16].copy_from_slice(&n.to_le_bytes()),
                Err(e) => {
                    rec[0] = 1;
                    rec[8] = e;
                }
            }
            write_bytes(&mut c, ret, &rec)
        },
    )?;
    linker.func_wrap(&ty, "[method]descriptor.set-size", |mut c: Cx<'_, P>, h: i32, size: i64, ret: i32| {
        fs_cap(&mut c)?;
        let (f, p) = files!(c);
        let r = f.set_size(p, h as u32, size as u64);
        put_unit(&mut c, ret, r)
    })?;
    for name in ["sync", "sync-data"] {
        linker.func_wrap(&ty, &format!("[method]descriptor.{name}"), |mut c: Cx<'_, P>, h: i32, ret: i32| {
            fs_cap(&mut c)?;
            let r = c.data().wasi_files.get_type(h as u32).map(|_| ());
            put_unit(&mut c, ret, r)
        })?;
    }
    linker.func_wrap(
        &ty,
        "[method]descriptor.advise",
        |mut c: Cx<'_, P>, h: i32, _off: i64, _len: i64, _adv: i32, ret: i32| {
            fs_cap(&mut c)?;
            let r = c.data().wasi_files.get_type(h as u32).map(|_| ());
            put_unit(&mut c, ret, r)
        },
    )?;
    linker.func_wrap(
        &ty,
        "[method]descriptor.is-same-object",
        |mut c: Cx<'_, P>, a: i32, b: i32| -> Result<i32, crate::rt::Error> {
            fs_cap(&mut c)?;
            Ok(i32::from(c.data().wasi_files.same(a as u32, b as u32)))
        },
    )?;

    // O que a ABI não tem: `unsupported`.
    linker.func_wrap(
        &ty,
        "[method]descriptor.set-times",
        |mut c: Cx<'_, P>, _h: i32, _: i32, _: i64, _: i32, _: i32, _: i64, _: i32, ret: i32| {
            fs_cap(&mut c)?;
            unsupported_unit(&mut c, ret)
        },
    )?;
    linker.func_wrap(
        &ty,
        "[method]descriptor.set-times-at",
        |mut c: Cx<'_, P>, _h: i32, _f: i32, _p: i32, _l: i32, _: i32, _: i64, _: i32, _: i32, _: i64, _: i32, ret: i32| {
            fs_cap(&mut c)?;
            unsupported_unit(&mut c, ret)
        },
    )?;
    linker.func_wrap(
        &ty,
        "[method]descriptor.link-at",
        |mut c: Cx<'_, P>, _h: i32, _f: i32, _p: i32, _l: i32, _n: i32, _np: i32, _nl: i32, ret: i32| {
            fs_cap(&mut c)?;
            unsupported_unit(&mut c, ret)
        },
    )?;
    linker.func_wrap(
        &ty,
        "[method]descriptor.readlink-at",
        |mut c: Cx<'_, P>, _h: i32, _p: i32, _l: i32, ret: i32| {
            fs_cap(&mut c)?;
            write_bytes(&mut c, ret, &[1, UNSUPPORTED, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0])
        },
    )?;
    linker.func_wrap(
        &ty,
        "[method]descriptor.symlink-at",
        |mut c: Cx<'_, P>, _h: i32, _p: i32, _l: i32, _np: i32, _nl: i32, ret: i32| {
            fs_cap(&mut c)?;
            unsupported_unit(&mut c, ret)
        },
    )?;
    linker.func_wrap(&ty, "[method]descriptor.metadata-hash", |mut c: Cx<'_, P>, _h: i32, ret: i32| {
        fs_cap(&mut c)?;
        let mut rec = [0u8; 24];
        rec[0] = 1;
        rec[8] = UNSUPPORTED;
        write_bytes(&mut c, ret, &rec)
    })?;
    linker.func_wrap(
        &ty,
        "[method]descriptor.metadata-hash-at",
        |mut c: Cx<'_, P>, _h: i32, _f: i32, _p: i32, _l: i32, ret: i32| {
            fs_cap(&mut c)?;
            let mut rec = [0u8; 24];
            rec[0] = 1;
            rec[8] = UNSUPPORTED;
            write_bytes(&mut c, ret, &rec)
        },
    )?;

    // `wasi:filesystem/preopens`: list<tuple<descriptor, string>> em `ret` (ptr @0, len @4).
    linker.func_wrap(
        &module("wasi:filesystem/preopens"),
        "get-directories",
        |mut c: Cx<'_, P>, ret: i32| {
            fs_cap(&mut c)?;
            let (nptr, nlen) = write_string(&mut c, wasifs::ROOT_NAME)?;
            let mut elem = Vec::with_capacity(12);
            elem.extend_from_slice(&wasifs::ROOT.to_le_bytes());
            elem.extend_from_slice(&nptr.to_le_bytes());
            elem.extend_from_slice(&nlen.to_le_bytes());
            let (lptr, _) = write_list(&mut c, &elem)?;
            let mut rec = [0u8; 8];
            rec[0..4].copy_from_slice(&lptr.to_le_bytes());
            rec[4..8].copy_from_slice(&1u32.to_le_bytes());
            write_bytes(&mut c, ret, &rec)
        },
    )?;
    Ok(())
}
