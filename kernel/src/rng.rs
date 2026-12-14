//! Gerador aleatório do kernel (fonte de `wasi:random`).
//!
//! Semente: `RDSEED`/`RDRAND` quando a CPU tem (no QEMU, `-cpu ...,+rdrand`),
//! misturada com TSC e RTC. Saída: SHA-256 em modo contador sobre uma chave de
//! 256 bits; a chave é trocada depois de cada pedido (sigilo futuro: quem
//! descobrir a chave atual não reconstrói saídas antigas). Sem `RDRAND`, a
//! semente vem só de TSC/RTC — fraca; o gate mostra a fonte.

use crate::sync::IrqMutex;
use core::arch::x86_64::__cpuid;

use sha2::{Digest, Sha256};
use x86_64::instructions::interrupts::without_interrupts;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Source {
    Rdrand,
    /// Só TSC + RTC (sem instrução de hardware).
    Weak,
}

struct Rng {
    key: [u8; 32],
    counter: u64,
}

static RNG: IrqMutex<Option<Rng>> = IrqMutex::new(None);

fn has_rdrand() -> bool {
    #[allow(unused_unsafe)]
    // SAFETY: CPUID não tem efeitos colaterais.
    let leaf1 = unsafe { __cpuid(1) };
    leaf1.ecx & (1 << 30) != 0
}

/// Um `RDRAND` (até 10 tentativas, como recomenda a Intel).
fn rdrand() -> Option<u64> {
    for _ in 0..10 {
        let v: u64;
        let ok: u8;
        // SAFETY: só chamado quando o CPUID anuncia RDRAND.
        unsafe {
            core::arch::asm!("rdrand {v}", "setc {ok}", v = out(reg) v, ok = out(reg_byte) ok,
                options(nomem, nostack));
        }
        if ok == 1 {
            return Some(v);
        }
    }
    None
}

pub fn init(rtc_seconds: u64) -> Source {
    let mut h = Sha256::new();
    h.update(b"SORAOS rng v1");
    let source =
        if has_rdrand() && (0..8).all(|_| rdrand().map(|v| h.update(v.to_le_bytes())).is_some()) {
            Source::Rdrand
        } else {
            Source::Weak
        };
    // SAFETY: `rdtsc` só lê o contador.
    let tsc = unsafe { core::arch::x86_64::_rdtsc() };
    h.update(tsc.to_le_bytes());
    h.update(rtc_seconds.to_le_bytes());
    let key = h.finalize().into();
    without_interrupts(|| *RNG.lock() = Some(Rng { key, counter: 0 }));
    source
}

/// Preenche `buf`. `false` se o gerador ainda não foi iniciado.
pub fn fill(buf: &mut [u8]) -> bool {
    without_interrupts(|| {
        let mut g = RNG.lock();
        let Some(r) = g.as_mut() else {
            return false;
        };
        for chunk in buf.chunks_mut(32) {
            r.counter += 1;
            let block: [u8; 32] = Sha256::new()
                .chain_update(r.key)
                .chain_update(r.counter.to_le_bytes())
                .finalize()
                .into();
            chunk.copy_from_slice(&block[..chunk.len()]);
        }
        // Troca de chave: saídas antigas não podem ser recalculadas.
        r.counter += 1;
        r.key = Sha256::new()
            .chain_update(r.key)
            .chain_update(b"rekey")
            .chain_update(r.counter.to_le_bytes())
            .finalize()
            .into();
        true
    })
}
