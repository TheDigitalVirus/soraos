//! `sora:app/wm` (A4b) pela ABI canônica, à mão.
//!
//! - `windows() -> list<window>`: (ptr, n) em `ret`; cada `window` tem 24
//!   bytes: id @0, app (ptr @4, len @8), title (ptr @12, len @16), focused @20.
//! - `focus(id) -> result<_, string>`: (id, ret).
//! - `screen-size() -> tuple<u32, u32>`: 8 bytes em `ret`.
//! - `desktop() -> result<u32, string>`: 12 bytes em `ret`.

use alloc::string::String;
use alloc::vec::Vec;

use sora_host_common::Capability;
use crate::rt::Linker;

use crate::wasi::write_pair;
use crate::{Cx, Platform, State, alloc, require, write_bytes, write_result, write_string};

pub(crate) fn add_to_linker<P: Platform + 'static>(
    linker: &mut Linker<State<P>>,
) -> Result<(), crate::rt::Error> {
    let m = "sora:app/wm@0.2.0";
    linker.func_wrap(m, "windows", |mut c: Cx<'_, P>, ret: i32| {
        require(&mut c, Capability::Wm)?;
        let wins = c.data_mut().platform.wm_windows();
        let mut recs: Vec<u8> = Vec::with_capacity(wins.len() * 24);
        for w in &wins {
            let (ap, al) = write_string(&mut c, &w.app)?;
            let (tp, tl) = write_string(&mut c, &w.title)?;
            let mut r = [0u8; 24];
            r[0..4].copy_from_slice(&w.id.to_le_bytes());
            r[4..8].copy_from_slice(&ap.to_le_bytes());
            r[8..12].copy_from_slice(&al.to_le_bytes());
            r[12..16].copy_from_slice(&tp.to_le_bytes());
            r[16..20].copy_from_slice(&tl.to_le_bytes());
            r[20] = w.focused as u8;
            recs.extend_from_slice(&r);
        }
        let arr = alloc(&mut c, 4, recs.len() as i32)?;
        write_bytes(&mut c, arr, &recs)?;
        write_pair(&mut c, ret, (arr, wins.len() as i32))
    })?;
    linker.func_wrap(m, "focus", |mut c: Cx<'_, P>, id: i32, ret: i32| {
        require(&mut c, Capability::Wm)?;
        let r = c.data_mut().platform.wm_focus(id as u32);
        write_result(
            &mut c,
            ret,
            r.as_ref().map(|()| &[][..]).map_err(|e| e.as_str()),
        )
    })?;
    linker.func_wrap(m, "screen-size", |mut c: Cx<'_, P>, ret: i32| {
        require(&mut c, Capability::Wm)?;
        let (w, h) = c.data_mut().platform.wm_screen();
        let mut b = [0u8; 8];
        b[..4].copy_from_slice(&w.to_le_bytes());
        b[4..].copy_from_slice(&h.to_le_bytes());
        write_bytes(&mut c, ret, &b)
    })?;
    linker.func_wrap(m, "desktop", |mut c: Cx<'_, P>, ret: i32| {
        require(&mut c, Capability::Wm)?;
        let r: Result<u32, String> = c.data_mut().platform.wm_desktop();
        let ok = r.as_ref().map(|id| id.to_le_bytes());
        write_result(
            &mut c,
            ret,
            ok.as_ref().map(|b| &b[..]).map_err(|e| e.as_str()),
        )
    })?;
    Ok(())
}
