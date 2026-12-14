//! Gates: marcadores na serial verificados pelo `cargo xtask gates`.
//!
//! Formato (uma linha cada):
//!   GATE <nome> ok
//!   GATE <nome> FAIL: <motivo>
//!   GATES DONE
//!
//! A lista esperada fica em `kernel/gates.txt`. Ver `docs/testing.md`.

use core::sync::atomic::{AtomicBool, Ordering};

use crate::kprintln;
use crate::qemu::{self, ExitCode};

static FAILED: AtomicBool = AtomicBool::new(false);

pub fn pass(name: &str) {
    kprintln!("GATE {name} ok");
}

pub fn fail(name: &str, reason: &str) {
    kprintln!("GATE {name} FAIL: {reason}");
    FAILED.store(true, Ordering::SeqCst);
}

/// Algum gate falhou?
pub fn any_failed() -> bool {
    FAILED.load(Ordering::SeqCst)
}

/// Encerra o boot de verificação e sai do QEMU com o código apropriado.
pub fn done() -> ! {
    kprintln!("GATES DONE");
    let failed = any_failed();
    qemu::exit(if failed {
        ExitCode::Failed
    } else {
        ExitCode::Success
    });
}
