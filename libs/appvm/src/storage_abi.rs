//! `sora:app/storage` (A3a) pela ABI canônica, à mão.
//!
//! - `disks() -> list<disk-info>`: cada `disk-info` tem 32 bytes, alinhado a 8:
//!   id u32 @0, name (ptr, len) @4, sectors u64 @16, read-only u8 @24.
//! - `read(disk: u32, lba: u64, count: u32) -> result<list<u8>, string>`.
//! - `write(disk: u32, lba: u64, data: list<u8>) -> result<_, string>` (I5c; `storage` + `disk-write`).

use alloc::vec::Vec;

use sora_host_common::Capability;
use crate::rt::Linker;

use crate::wasi::write_pair;
use crate::{
    Cx, Platform, State, alloc, read_bytes, require, write_bytes, write_list, write_result,
    write_string,
};

pub(crate) fn add_to_linker<P: Platform + 'static>(
    linker: &mut Linker<State<P>>,
) -> Result<(), crate::rt::Error> {
    let m = "sora:app/storage@0.2.0";
    linker.func_wrap(m, "disks", |mut c: Cx<'_, P>, ret: i32| {
        require(&mut c, Capability::Storage)?;
        let disks = c.data_mut().platform.storage_disks();
        let mut rec = Vec::with_capacity(disks.len() * 32);
        for d in &disks {
            let (p, l) = write_string(&mut c, &d.name)?;
            let mut item = [0u8; 32];
            item[0..4].copy_from_slice(&d.id.to_le_bytes());
            item[4..8].copy_from_slice(&p.to_le_bytes());
            item[8..12].copy_from_slice(&l.to_le_bytes());
            item[16..24].copy_from_slice(&d.sectors.to_le_bytes());
            item[24] = u8::from(d.read_only);
            rec.extend_from_slice(&item);
        }
        let arr = alloc(&mut c, 8, rec.len() as i32)?;
        write_bytes(&mut c, arr, &rec)?;
        write_pair(&mut c, ret, (arr, disks.len() as i32))
    })?;
    linker.func_wrap(
        m,
        "read",
        |mut c: Cx<'_, P>, disk: i32, lba: i64, count: i32, ret: i32| {
            require(&mut c, Capability::Storage)?;
            match c
                .data_mut()
                .platform
                .storage_read(disk as u32, lba as u64, count as u32)
            {
                Ok(data) => {
                    let (p, l) = write_list(&mut c, &data)?;
                    let mut pl = [0u8; 8];
                    pl[..4].copy_from_slice(&p.to_le_bytes());
                    pl[4..].copy_from_slice(&l.to_le_bytes());
                    write_result(&mut c, ret, Ok(&pl))
                }
                Err(e) => write_result(&mut c, ret, Err(&e)),
            }
        },
    )?;
    linker.func_wrap(
        m,
        "write",
        |mut c: Cx<'_, P>, disk: i32, lba: i64, ptr: i32, len: i32, ret: i32| {
            require(&mut c, Capability::Storage)?;
            require(&mut c, Capability::DiskWrite)?;
            let data = read_bytes(&mut c, ptr, len, MAX_WRITE)?;
            let r = c.data_mut().platform.storage_write(disk as u32, lba as u64, &data);
            write_result(&mut c, ret, r.as_ref().map(|()| &[][..]).map_err(|e| e.as_str()))
        },
    )?;
    Ok(())
}

/// Acima disto o app tem um trap; entre 128 KiB e isto, `check_write` responde "quantidade inválida".
const MAX_WRITE: usize = 1 << 20;
