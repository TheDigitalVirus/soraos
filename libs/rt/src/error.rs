//! Erro de syscall: o código devolvido em `rax` e a mensagem de `last_error`.

use alloc::string::String;
use core::fmt;

use sora_abi::syscall::SYS_LAST_ERROR;

use crate::sys::syscall;

/// Falha de uma syscall.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Error {
    /// Valor negativo de [`sora_abi::err`].
    pub code: i64,
    /// Texto do kernel; vazio se o erro nasceu na própria lib.
    pub message: String,
}

/// Resultado das chamadas desta lib.
pub type Result<T> = core::result::Result<T, Error>;

impl Error {
    /// Erro gerado pela lib, sem syscall.
    pub fn new(code: i64, message: &str) -> Error {
        Error { code, message: String::from(message) }
    }

    /// Lê a mensagem do último erro do kernel.
    pub(crate) fn last(code: i64) -> Error {
        let mut buf = [0u8; 512];
        // SAFETY: o kernel escreve no máximo `buf.len()` bytes em `buf`.
        let n = unsafe { syscall(SYS_LAST_ERROR, [buf.as_mut_ptr() as u64, buf.len() as u64, 0, 0, 0]) };
        let n = (n.max(0) as usize).min(buf.len());
        Error { code, message: String::from_utf8_lossy(&buf[..n]).into_owned() }
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.message.is_empty() {
            write!(f, "erro {}", self.code)
        } else {
            write!(f, "{} (erro {})", self.message, self.code)
        }
    }
}

/// Negativo vira [`Error`]; o resto passa.
pub(crate) fn check(r: i64) -> Result<u64> {
    if r < 0 { Err(Error::last(r)) } else { Ok(r as u64) }
}
