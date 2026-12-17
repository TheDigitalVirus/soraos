//! `sora:app/power` (ADR-042) pela ABI canônica, à mão: `off() -> result<_, string>` (como o
//! `pkg.remove`, sem argumentos).

use sora_host_common::Capability;

use crate::rt::Linker;
use crate::{Cx, Platform, State, require, write_result};

pub(crate) fn add_to_linker<P: Platform + 'static>(
    linker: &mut Linker<State<P>>,
) -> Result<(), crate::rt::Error> {
    linker.func_wrap("sora:app/power@0.2.0", "off", |mut c: Cx<'_, P>, ret: i32| {
        require(&mut c, Capability::Power)?;
        let r = c.data_mut().platform.power_off();
        write_result(&mut c, ret, r.as_ref().map(|()| &[][..]).map_err(|e| e.as_str()))
    })?;
    Ok(())
}
