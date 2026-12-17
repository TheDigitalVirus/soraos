//! Aleatório do gerador do kernel. Sem entropia de hardware ele devolve erro (falha fechado).

use sora_abi::limits::RANDOM_MAX;
use sora_abi::syscall::SYS_RANDOM;

use crate::error::{Result, check};
use crate::sys::syscall;

/// Preenche `buf`.
pub fn fill(buf: &mut [u8]) -> Result<()> {
    for part in buf.chunks_mut(RANDOM_MAX) {
        // SAFETY: o kernel escreve `part.len()` bytes em `part`.
        check(unsafe { syscall(SYS_RANDOM, [part.as_mut_ptr() as u64, part.len() as u64, 0, 0, 0]) })?;
    }
    Ok(())
}

/// Um `u64` aleatório.
pub fn u64() -> Result<u64> {
    let mut b = [0u8; 8];
    fill(&mut b)?;
    Ok(u64::from_le_bytes(b))
}
