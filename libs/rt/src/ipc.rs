//! Canais de IPC: mensagens de bytes e objetos do kernel.

use alloc::vec::Vec;

use sora_abi::err::IPC_NONE;
use sora_abi::syscall::*;

use crate::error::{Error, Result, check};
use crate::handle::Handle;
use crate::io::take_reply;
use crate::sys::syscall;

/// Uma ponta de canal; fechada no drop.
#[derive(Debug)]
pub struct Channel(u32);

/// O que [`Channel::recv`] encontrou.
#[derive(Debug, PartialEq, Eq)]
pub enum Received {
    /// Nada no prazo.
    Nothing,
    /// Uma mensagem.
    Data(Vec<u8>),
}

fn call(n: u64, a: [u64; 5]) -> i64 {
    // SAFETY: usado só com argumentos numéricos ou ponteiros de fatias vivas, com o tamanho certo.
    unsafe { syscall(n, a) }
}

impl Channel {
    /// Cria um canal e devolve as duas pontas.
    pub fn pair() -> Result<(Channel, Channel)> {
        let v = check(call(SYS_IPC_CHANNEL, [0; 5]))?;
        Ok((Channel((v >> 32) as u32), Channel(v as u32)))
    }

    /// Assume a posse de uma ponta crua.
    pub fn from_raw(end: u32) -> Channel {
        Channel(end)
    }

    /// Pontas herdadas do criador.
    pub fn inherited() -> Result<Vec<Channel>> {
        let n = check(call(SYS_IPC_INHERITED, [0; 5]))?;
        let raw = take_reply(n as usize);
        Ok(raw.chunks_exact(4).map(|b| Channel(u32::from_le_bytes([b[0], b[1], b[2], b[3]]))).collect())
    }

    /// O número da ponta.
    pub fn raw(&self) -> u32 {
        self.0
    }

    /// Envia uma mensagem (até 64 KiB).
    pub fn send(&self, msg: &[u8]) -> Result<()> {
        check(call(SYS_IPC_SEND, [self.0 as u64, msg.as_ptr() as u64, msg.len() as u64, 0, 0])).map(|_| ())
    }

    /// Recebe, esperando até `timeout_ms`. Se a próxima da fila for um objeto, o kernel devolve
    /// erro e é preciso usar [`Channel::recv_object`].
    pub fn recv(&self, timeout_ms: u32) -> Result<Received> {
        match call(SYS_IPC_RECV, [self.0 as u64, timeout_ms as u64, 0, 0, 0]) {
            IPC_NONE => Ok(Received::Nothing),
            n if n >= 0 => Ok(Received::Data(take_reply(n as usize))),
            r => Err(Error::last(r)),
        }
    }

    /// Envia um objeto; o outro lado recebe `direitos & mask` (exige TRANSFER).
    pub fn send_object(&self, handle: &Handle, mask: u32) -> Result<()> {
        check(call(SYS_IPC_SEND_OBJECT, [self.0 as u64, handle.raw(), mask as u64, 0, 0])).map(|_| ())
    }

    /// Recebe um objeto; `None` se nada chegou no prazo.
    pub fn recv_object(&self, timeout_ms: u32) -> Result<Option<Handle>> {
        match call(SYS_IPC_RECV_OBJECT, [self.0 as u64, timeout_ms as u64, 0, 0, 0]) {
            IPC_NONE => Ok(None),
            h => check(h).map(|h| Some(Handle::from_raw(h))),
        }
    }
}

impl Drop for Channel {
    fn drop(&mut self) {
        call(SYS_IPC_CLOSE, [self.0 as u64, 0, 0, 0, 0]);
    }
}
