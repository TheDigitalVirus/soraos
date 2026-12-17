//! Fonte de entropia do TLS: **falha fechado**.
//!
//! O app registra (`set_source`) uma função que preenche bytes com aleatório de hardware e devolve
//! `false` se não houver (a syscall `random` do Core já falha fechado). Sem fonte registrada ou
//! com falha, nenhuma chave efêmera é gerada e o handshake não começa.

use rand_core::{CryptoRng, Error, RngCore};
use spin::Once;

/// Preenche o buffer inteiro com aleatório forte; `false` se não conseguiu.
pub type Source = fn(&mut [u8]) -> bool;

static SOURCE: Once<Source> = Once::new();

/// Registra a fonte (a primeira chamada vale; as seguintes são ignoradas).
pub fn set_source(f: Source) {
    SOURCE.call_once(|| f);
}

/// Pede `buf.len()` bytes à fonte registrada.
pub fn fill(buf: &mut [u8]) -> bool {
    SOURCE.get().is_some_and(|f| f(buf))
}

/// Gerador que serve bytes de um bloco **já obtido** da fonte: o `RngCore` dos crates de curvas é
/// infalível, então a falha da fonte é tratada antes (em `Seeded::new`) e nunca no meio da conta.
pub(crate) struct Seeded {
    buf: [u8; 512],
    pos: usize,
}

impl Seeded {
    pub(crate) fn new() -> Option<Self> {
        let mut buf = [0u8; 512];
        fill(&mut buf).then_some(Self { buf, pos: 0 })
    }
}

impl RngCore for Seeded {
    fn next_u32(&mut self) -> u32 {
        let mut b = [0u8; 4];
        self.fill_bytes(&mut b);
        u32::from_le_bytes(b)
    }

    fn next_u64(&mut self) -> u64 {
        let mut b = [0u8; 8];
        self.fill_bytes(&mut b);
        u64::from_le_bytes(b)
    }

    fn fill_bytes(&mut self, dest: &mut [u8]) {
        // 512 bytes sobram para uma chave efêmera (a amostragem por rejeição consome ~48 no máximo).
        let end = self.pos + dest.len();
        assert!(end <= self.buf.len(), "entropia pré-obtida esgotada");
        dest.copy_from_slice(&self.buf[self.pos..end]);
        self.buf[self.pos..end].fill(0);
        self.pos = end;
    }

    fn try_fill_bytes(&mut self, dest: &mut [u8]) -> Result<(), Error> {
        self.fill_bytes(dest);
        Ok(())
    }
}

impl CryptoRng for Seeded {}

impl Drop for Seeded {
    fn drop(&mut self) {
        self.buf.fill(0);
    }
}
