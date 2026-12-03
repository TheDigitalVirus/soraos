//! Gates: marcadores na serial verificados pelo `cargo xtask gates`.
//!
//! Formato (uma linha cada):
//!   GATE <nome> ok
//!   GATE <nome> FAIL: <motivo>
//!   GATES DONE
//!
//! A lista esperada fica em `core/gates.txt`.

use crate::kprintln;
use crate::qemu::{self, ExitCode};

static mut FAILED: bool = false;

pub fn pass(name: &str) {
    kprintln!("GATE {name} ok");
}

pub fn fail(name: &str, reason: &str) {
    kprintln!("GATE {name} FAIL: {reason}");
    // SAFETY: monoprocessador, sem interrupções (fase C0).
    unsafe { FAILED = true };
}

/// Encerra o boot de verificação e sai do QEMU com o código apropriado.
pub fn done() -> ! {
    kprintln!("GATES DONE");
    // SAFETY: idem acima.
    let failed = unsafe { FAILED };
    qemu::exit(if failed {
        ExitCode::Failed
    } else {
        ExitCode::Success
    });
}
