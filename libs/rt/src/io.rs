//! Registro do kernel, terminal e fluxos padrão.

use alloc::string::String;
use alloc::vec::Vec;
use core::fmt;

use sora_abi::err::{EOF, STDIO_UNBOUND};
use sora_abi::limits::{LOG_MAX, TERM_WRITE_MAX};
use sora_abi::syscall::*;

use crate::error::{Error, Result, check};
use crate::sys::syscall;

/// Buffer fixo para formatar sem alocar; o excesso é cortado em um limite de caractere.
pub struct FixedBuf<const N: usize> {
    buf: [u8; N],
    len: usize,
}

impl<const N: usize> FixedBuf<N> {
    /// Vazio.
    pub const fn new() -> Self {
        FixedBuf { buf: [0; N], len: 0 }
    }

    /// O texto acumulado.
    pub fn as_str(&self) -> &str {
        core::str::from_utf8(&self.buf[..self.len]).unwrap_or("")
    }
}

impl<const N: usize> Default for FixedBuf<N> {
    fn default() -> Self {
        Self::new()
    }
}

impl<const N: usize> fmt::Write for FixedBuf<N> {
    fn write_str(&mut self, s: &str) -> fmt::Result {
        let n = floor_boundary(s, N - self.len);
        self.buf[self.len..self.len + n].copy_from_slice(&s.as_bytes()[..n]);
        self.len += n;
        if n == s.len() { Ok(()) } else { Err(fmt::Error) }
    }
}

/// Maior índice `<= max` que é limite de caractere.
fn floor_boundary(s: &str, max: usize) -> usize {
    let mut n = max.min(s.len());
    while !s.is_char_boundary(n) {
        n -= 1;
    }
    n
}

/// Envia `s` em pedaços de até `max` bytes, sem partir caracteres.
fn chunked(mut s: &str, max: usize, mut f: impl FnMut(&str)) {
    while !s.is_empty() {
        let n = floor_boundary(s, max);
        f(&s[..n]);
        s = &s[n..];
    }
}

/// Escreve no registro do kernel.
pub fn log(msg: &str) {
    chunked(msg, LOG_MAX, |part| {
        // SAFETY: o kernel lê `part.len()` bytes de `part`.
        unsafe { syscall(SYS_LOG, [part.as_ptr() as u64, part.len() as u64, 0, 0, 0]) };
    });
}

/// Fluxo de saída.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stream {
    /// Saída padrão.
    Out = 1,
    /// Saída de erro.
    Err = 2,
}

/// Escreve no terminal.
pub fn term_write(text: &str) {
    chunked(text, TERM_WRITE_MAX, |part| {
        // SAFETY: o kernel lê `part.len()` bytes de `part`.
        unsafe { syscall(SYS_TERM_WRITE, [part.as_ptr() as u64, part.len() as u64, 0, 0, 0]) };
    });
}

/// Escreve no pipe ligado ao fluxo; sem pipe, no terminal.
pub fn write(stream: Stream, data: &[u8]) -> Result<()> {
    for (i, part) in data.chunks(sora_host_common::ipc::MAX_MSG).enumerate() {
        // SAFETY: o kernel lê `part.len()` bytes de `part`.
        let r = unsafe {
            syscall(SYS_STDIO_WRITE, [stream as u64, part.as_ptr() as u64, part.len() as u64, 0, 0])
        };
        match r {
            0 => {}
            STDIO_UNBOUND if i == 0 => {
                term_write(&String::from_utf8_lossy(data));
                return Ok(());
            }
            r => return Err(Error::last(r)),
        }
    }
    Ok(())
}

/// Leitura da entrada padrão.
#[derive(Debug, PartialEq, Eq)]
pub enum Input {
    /// Bytes (vazio se não há nada e a leitura não bloqueia).
    Data(Vec<u8>),
    /// Fim do fluxo.
    Eof,
    /// Não há pipe: use [`read_line`].
    Unbound,
}

/// Lê da entrada padrão ligada a um pipe.
pub fn read(block: bool) -> Result<Input> {
    // SAFETY: só um número.
    match unsafe { syscall(SYS_STDIO_READ, [block as u64, 0, 0, 0, 0]) } {
        STDIO_UNBOUND => Ok(Input::Unbound),
        EOF => Ok(Input::Eof),
        n if n >= 0 => Ok(Input::Data(take_reply(n as usize))),
        r => Err(Error::last(r)),
    }
}

/// Lê uma linha do terminal; `None` no fim da entrada.
pub fn read_line() -> Result<Option<String>> {
    let mut buf = alloc::vec![0u8; 4096];
    // SAFETY: o kernel escreve no máximo `buf.len()` bytes.
    let r = unsafe { syscall(SYS_TERM_READ_LINE, [buf.as_mut_ptr() as u64, buf.len() as u64, 0, 0, 0]) };
    if r == EOF {
        return Ok(None);
    }
    let n = check(r)? as usize;
    buf.truncate(n);
    Ok(Some(String::from_utf8_lossy(&buf).into_owned()))
}

/// Colunas e linhas do terminal.
pub fn term_size() -> (u32, u32) {
    // SAFETY: sem argumentos.
    let v = unsafe { syscall(SYS_TERM_SIZE, [0; 5]) }.max(0) as u64;
    ((v >> 32) as u32, v as u32)
}

/// Busca a resposta de `n` bytes deixada pela syscall anterior.
pub(crate) fn take_reply(n: usize) -> Vec<u8> {
    let mut reply = alloc::vec![0u8; n];
    if n > 0 {
        // SAFETY: o kernel escreve no máximo `reply.len()` bytes.
        let got = unsafe { syscall(SYS_FS_REPLY, [reply.as_mut_ptr() as u64, n as u64, 0, 0, 0]) };
        reply.truncate(got.max(0) as usize);
    }
    reply
}

#[doc(hidden)]
pub fn _print(stream: Stream, args: fmt::Arguments<'_>) {
    let s = alloc::fmt::format(args);
    let _ = write(stream, s.as_bytes());
}

/// Como o da `std`: saída padrão (pipe ou terminal).
#[macro_export]
macro_rules! print {
    ($($t:tt)*) => { $crate::io::_print($crate::io::Stream::Out, format_args!($($t)*)) };
}

/// Como o da `std`.
#[macro_export]
macro_rules! println {
    () => { $crate::print!("\n") };
    ($($t:tt)*) => { $crate::print!("{}\n", format_args!($($t)*)) };
}

/// Como o da `std`: saída de erro.
#[macro_export]
macro_rules! eprintln {
    ($($t:tt)*) => {
        $crate::io::_print($crate::io::Stream::Err, format_args!("{}\n", format_args!($($t)*)))
    };
}
