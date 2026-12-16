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

/// Linha do tempo do boot: o instante (TSC bruto) de cada gate e de cada marco (`mark`).
const MAX_STAMPS: usize = 128;
const NAME_LEN: usize = 28;

struct Stamps {
    n: usize,
    tsc: [u64; MAX_STAMPS],
    name: [[u8; NAME_LEN]; MAX_STAMPS],
}

static STAMPS: spin::Mutex<Stamps> =
    spin::Mutex::new(Stamps { n: 0, tsc: [0; MAX_STAMPS], name: [[0; NAME_LEN]; MAX_STAMPS] });

fn stamp(name: &str) {
    let tsc = crate::time::rdtsc_raw();
    let mut s = STAMPS.lock();
    let i = s.n;
    if i < MAX_STAMPS {
        let b = name.as_bytes();
        let len = b.len().min(NAME_LEN);
        s.name[i] = [0; NAME_LEN];
        s.name[i][..len].copy_from_slice(&b[..len]);
        s.tsc[i] = tsc;
        s.n += 1;
    }
}

/// Marco de tempo do boot que não é um gate (aparece em `report`).
pub fn mark(name: &str) {
    stamp(name);
}

/// Imprime a linha do tempo do boot: o intervalo de cada etapa (só as de 20 ms ou mais) e o total.
/// Só mede de verdade depois da calibração do TSC (`time::init`).
pub fn report() {
    let hz = crate::time::tsc_hz();
    if hz == 0 {
        return;
    }
    let s = STAMPS.lock();
    if s.n == 0 {
        return;
    }
    let ms = |c: u64| (c as u128 * 1000 / hz as u128) as u64;
    kprintln!("[boot] linha do tempo (intervalo desde a etapa anterior; só as de 20 ms ou mais):");
    for i in 1..s.n {
        let d = ms(s.tsc[i].saturating_sub(s.tsc[i - 1]));
        if d >= 20 {
            let len = s.name[i].iter().position(|&c| c == 0).unwrap_or(NAME_LEN);
            let n = core::str::from_utf8(&s.name[i][..len]).unwrap_or("?");
            kprintln!("[boot] {d:>6} ms  {n}  (aos {} ms)", ms(s.tsc[i].saturating_sub(s.tsc[0])));
        }
    }
    kprintln!("[boot] total até a última etapa: {} ms", ms(s.tsc[s.n - 1].saturating_sub(s.tsc[0])));
}

pub fn pass(name: &str) {
    stamp(name);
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
