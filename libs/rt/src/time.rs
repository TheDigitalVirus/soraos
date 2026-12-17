//! Relógios.

use core::time::Duration;

use sora_abi::syscall::{SYS_CLOCK_MONOTONIC, SYS_CLOCK_WALL};

use crate::error::{Result, check};
use crate::sys::syscall;

/// Um ponto do relógio monotônico (desde o boot).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Instant(u64);

impl Instant {
    /// Agora.
    pub fn now() -> Instant {
        // SAFETY: ponteiro 0 = não escrever a resolução.
        Instant(unsafe { syscall(SYS_CLOCK_MONOTONIC, [0; 5]) }.max(0) as u64)
    }

    /// Tempo desde `earlier` (zero se `earlier` é posterior).
    pub fn duration_since(self, earlier: Instant) -> Duration {
        Duration::from_nanos(self.0.saturating_sub(earlier.0))
    }

    /// Tempo desde este ponto.
    pub fn elapsed(self) -> Duration {
        Instant::now().duration_since(self)
    }
}

/// Tempo desde 1970-01-01 UTC.
pub fn unix_time() -> Result<Duration> {
    let mut rec = [0u8; 12];
    // SAFETY: o kernel escreve 12 bytes em `rec`.
    check(unsafe { syscall(SYS_CLOCK_WALL, [rec.as_mut_ptr() as u64, 0, 0, 0, 0]) })?;
    let mut secs = [0u8; 8];
    secs.copy_from_slice(&rec[..8]);
    let nanos = u32::from_le_bytes([rec[8], rec[9], rec[10], rec[11]]);
    Ok(Duration::new(u64::from_le_bytes(secs), nanos.min(999_999_999)))
}
