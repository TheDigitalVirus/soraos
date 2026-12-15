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

/// Gerador determinístico (SHA-256 em modo contador). `strong` só vale depois de uma semente de
/// hardware (`RDRAND`) ou de `mix` com entropia real (virtio-rng): é o que o `fill_secure` exige.
pub struct Generator {
    key: [u8; 32],
    counter: u64,
    strong: bool,
}

/// O gerador não tem entropia de hardware: o aleatório "seguro" falha fechado.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NoEntropy;

impl Generator {
    /// Gerador fraco (só TSC/RTC); `fill_secure` recusa até um `mix`.
    pub fn weak(seed: [u8; 32]) -> Self {
        Self { key: seed, counter: 0, strong: false }
    }

    /// Mistura entropia real na chave e marca o gerador como forte.
    pub fn mix(&mut self, entropy: &[u8]) {
        self.counter += 1;
        self.key = Sha256::new()
            .chain_update(b"SORAOS rng mix")
            .chain_update(self.key)
            .chain_update(self.counter.to_le_bytes())
            .chain_update(entropy)
            .finalize()
            .into();
        self.strong = true;
    }

    pub fn is_strong(&self) -> bool {
        self.strong
    }

    /// Preenche `buf` sem exigir entropia de hardware (`wasi:random/insecure`, jitter etc.).
    pub fn fill(&mut self, buf: &mut [u8]) {
        for chunk in buf.chunks_mut(32) {
            self.counter += 1;
            let block: [u8; 32] = Sha256::new()
                .chain_update(self.key)
                .chain_update(self.counter.to_le_bytes())
                .finalize()
                .into();
            chunk.copy_from_slice(&block[..chunk.len()]);
        }
        // Troca de chave: saídas antigas não podem ser recalculadas.
        self.counter += 1;
        self.key = Sha256::new()
            .chain_update(self.key)
            .chain_update(b"rekey")
            .chain_update(self.counter.to_le_bytes())
            .finalize()
            .into();
    }

    /// Como `fill`, mas **falha fechado**: sem entropia de hardware não devolve nada (o `buf`
    /// fica zerado). É a fonte das chaves e nonces do TLS.
    pub fn fill_secure(&mut self, buf: &mut [u8]) -> Result<(), NoEntropy> {
        if !self.strong {
            buf.fill(0);
            return Err(NoEntropy);
        }
        self.fill(buf);
        Ok(())
    }
}

static RNG: IrqMutex<Option<Generator>> = IrqMutex::new(None);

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
    let mut g = Generator::weak(h.finalize().into());
    g.strong = source == Source::Rdrand;
    without_interrupts(|| *RNG.lock() = Some(g));
    source
}

/// Preenche `buf` (sem exigir hardware). `false` se o gerador ainda não foi iniciado.
pub fn fill(buf: &mut [u8]) -> bool {
    without_interrupts(|| match RNG.lock().as_mut() {
        Some(g) => {
            g.fill(buf);
            true
        }
        None => false,
    })
}

/// Preenche `buf` só se o gerador tem entropia de hardware; senão `buf` fica zerado.
pub fn fill_secure(buf: &mut [u8]) -> Result<(), NoEntropy> {
    without_interrupts(|| match RNG.lock().as_mut() {
        Some(g) => g.fill_secure(buf),
        None => {
            buf.fill(0);
            Err(NoEntropy)
        }
    })
}

/// Mistura entropia (do virtio-rng) no gerador global.
pub fn mix(entropy: &[u8]) {
    without_interrupts(|| {
        if let Some(g) = RNG.lock().as_mut() {
            g.mix(entropy);
        }
    });
}

/// O gerador global tem entropia de hardware?
pub fn is_strong() -> bool {
    without_interrupts(|| RNG.lock().as_ref().is_some_and(Generator::is_strong))
}
