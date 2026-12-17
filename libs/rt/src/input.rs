//! Eventos de entrada (exige a capability `input`, ou ser o processo de exibição após [`grab`]).

use sora_abi::INPUT_EVENT_LEN;
use sora_abi::syscall::{SYS_INPUT_GRAB, SYS_INPUT_POLL, SYS_INPUT_WAIT};

use crate::error::{Error, Result, check};
use crate::sys::syscall;

/// Evento cru do kernel (`kind` segue o `EventKind` do kernel).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Event {
    /// Tipo.
    pub kind: u32,
    /// Superfície (0 na entrada bruta).
    pub surface: u32,
    /// Tecla ou botão.
    pub code: u32,
    /// Coordenada ou rolagem horizontal.
    pub x: i32,
    /// Coordenada ou rolagem vertical.
    pub y: i32,
}

impl Event {
    /// Decodifica os cinco `u32` little-endian.
    pub fn decode(b: &[u8; INPUT_EVENT_LEN]) -> Event {
        let u = |i: usize| u32::from_le_bytes([b[i], b[i + 1], b[i + 2], b[i + 3]]);
        Event { kind: u(0), surface: u(4), code: u(8), x: u(12) as i32, y: u(16) as i32 }
    }
}

fn next(n: u64, timeout_ms: u32) -> Result<Option<Event>> {
    let mut b = [0u8; INPUT_EVENT_LEN];
    // SAFETY: o kernel escreve um evento em `b`.
    let r = unsafe { syscall(n, [b.as_mut_ptr() as u64, timeout_ms as u64, 0, 0, 0]) };
    match r {
        1 => Ok(Some(Event::decode(&b))),
        0 => Ok(None),
        r => Err(Error::last(r)),
    }
}

/// Próximo evento, sem bloquear.
pub fn poll() -> Result<Option<Event>> {
    next(SYS_INPUT_POLL, 0)
}

/// Dorme até um evento ou `timeout_ms`.
pub fn wait(timeout_ms: u32) -> Result<Option<Event>> {
    next(SYS_INPUT_WAIT, timeout_ms)
}

/// Passa a receber toda a entrada bruta (só processo de exibição).
pub fn grab() -> Result<()> {
    // SAFETY: sem argumentos.
    check(unsafe { syscall(SYS_INPUT_GRAB, [0; 5]) }).map(|_| ())
}
