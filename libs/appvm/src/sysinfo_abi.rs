//! `sora:app/sysinfo` pela ABI canônica, à mão (ADR-026).
//!
//! Layouts (offsets): `entry` {name@0, is-dir@8, size@16, mtime@24} = 32 bytes; `volume`
//! {total@0, free@8, read-only@16} = 24; `proc-info` {name@0, pid@8, state@12, threads@16,
//! cpu-permille@20, memory@24} = 32; `stats` = 72 (oito `u64` e dois `u32`).

use alloc::vec::Vec;

use sora_host_common::Capability;

use crate::rt::Linker;
use crate::{Cx, Platform, State, alloc, read_string, require, write_bytes, write_result, write_string};

fn pair(a: i32, b: i32) -> [u8; 8] {
    let mut o = [0u8; 8];
    o[..4].copy_from_slice(&a.to_le_bytes());
    o[4..].copy_from_slice(&b.to_le_bytes());
    o
}

pub(crate) fn add_to_linker<P: Platform + 'static>(
    linker: &mut Linker<State<P>>,
) -> Result<(), crate::rt::Error> {
    let m = "sora:app/sysinfo@0.2.0";

    linker.func_wrap(m, "list", |mut c: Cx<'_, P>, ptr: i32, len: i32, ret: i32| {
        require(&mut c, Capability::Sysinfo)?;
        let path = read_string(&mut c, ptr, len)?;
        match c.data_mut().platform.vfs_list(&path) {
            Ok(entries) => {
                let mut rec = Vec::with_capacity(entries.len() * 32);
                for e in &entries {
                    let (p, l) = write_string(&mut c, &e.name)?;
                    let mut item = [0u8; 32];
                    item[..8].copy_from_slice(&pair(p, l));
                    item[8] = u8::from(e.is_dir);
                    item[16..24].copy_from_slice(&e.size.to_le_bytes());
                    item[24..].copy_from_slice(&e.mtime.to_le_bytes());
                    rec.extend_from_slice(&item);
                }
                let arr = alloc(&mut c, 8, rec.len() as i32)?;
                write_bytes(&mut c, arr, &rec)?;
                write_result(&mut c, ret, Ok(&pair(arr, entries.len() as i32)))
            }
            Err(e) => write_result(&mut c, ret, Err(&e)),
        }
    })?;

    linker.func_wrap(m, "volume-info", |mut c: Cx<'_, P>, ptr: i32, len: i32, ret: i32| {
        require(&mut c, Capability::Sysinfo)?;
        let path = read_string(&mut c, ptr, len)?;
        // result<volume, string>: disc @0, payload @8 (alinhamento 8).
        let mut rec = [0u8; 32];
        match c.data_mut().platform.vfs_volume(&path) {
            Ok(v) => {
                rec[8..16].copy_from_slice(&v.total.to_le_bytes());
                rec[16..24].copy_from_slice(&v.free.to_le_bytes());
                rec[24] = u8::from(v.read_only);
            }
            Err(e) => {
                let (p, l) = write_string(&mut c, &e)?;
                rec[0] = 1;
                rec[8..16].copy_from_slice(&pair(p, l));
            }
        }
        write_bytes(&mut c, ret, &rec)
    })?;

    linker.func_wrap(
        m,
        "rename",
        |mut c: Cx<'_, P>, fp: i32, fl: i32, tp: i32, tl: i32, ret: i32| {
            require(&mut c, Capability::Sysinfo)?;
            let from = read_string(&mut c, fp, fl)?;
            let to = read_string(&mut c, tp, tl)?;
            let r = c.data_mut().platform.vfs_rename(&from, &to);
            write_result(&mut c, ret, r.as_ref().map(|()| &[][..]).map_err(|e| e.as_str()))
        },
    )?;

    linker.func_wrap(m, "snapshot", |mut c: Cx<'_, P>, ret: i32| {
        require(&mut c, Capability::Sysinfo)?;
        let s = c.data_mut().platform.sys_stats();
        let mut rec = [0u8; 72];
        for (i, v) in [s.uptime_ms, s.mem_total, s.mem_apps, s.mem_kernel, s.mem_free, s.net_rx, s.net_tx, s.switches]
            .iter()
            .enumerate()
        {
            rec[i * 8..i * 8 + 8].copy_from_slice(&v.to_le_bytes());
        }
        rec[64..68].copy_from_slice(&s.cpus.to_le_bytes());
        rec[68..72].copy_from_slice(&s.cpu_permille.to_le_bytes());
        write_bytes(&mut c, ret, &rec)
    })?;

    linker.func_wrap(m, "procs", |mut c: Cx<'_, P>, ret: i32| {
        require(&mut c, Capability::Sysinfo)?;
        let procs = c.data_mut().platform.sys_procs();
        let mut rec = Vec::with_capacity(procs.len() * 32);
        for p in &procs {
            let (ptr, l) = write_string(&mut c, &p.name)?;
            let mut item = [0u8; 32];
            item[..8].copy_from_slice(&pair(ptr, l));
            item[8..12].copy_from_slice(&p.pid.to_le_bytes());
            item[12] = p.state;
            item[16..20].copy_from_slice(&p.threads.to_le_bytes());
            item[20..24].copy_from_slice(&p.cpu_permille.to_le_bytes());
            item[24..].copy_from_slice(&p.memory.to_le_bytes());
            rec.extend_from_slice(&item);
        }
        let arr = alloc(&mut c, 8, rec.len() as i32)?;
        write_bytes(&mut c, arr, &rec)?;
        write_bytes(&mut c, ret, &pair(arr, procs.len() as i32))
    })?;
    Ok(())
}
