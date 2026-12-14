//! Fluxos de entrada e saída padrão (U0, ADR-028), iguais nas duas edições.
//!
//! `wasi:cli/stdin`, `stdout` e `stderr` devolvem handles de `wasi:io/streams`. Os números de handle são fixos
//! (um por fluxo); soltar um handle não faz nada. Sem ligação (pipe), a saída e o erro vão ao terminal e a entrada
//! vem do terminal, linha a linha; todos exigem a capability `term`.

use alloc::collections::VecDeque;
use alloc::string::String;
use alloc::vec::Vec;

/// Handle do `input-stream` da entrada padrão.
pub const STDIN: u32 = 1;
/// Handle do `output-stream` da saída padrão.
pub const STDOUT: u32 = 2;
/// Handle do `output-stream` do fluxo de erro.
pub const STDERR: u32 = 3;

/// Quanto `check-write` autoriza de uma vez (e o maior `write` aceito sem `blocking-`).
pub const MAX_WRITE: u64 = 4096;
/// Maior pedido de `read`/`blocking-read` atendido de uma vez.
pub const MAX_READ: u64 = 64 * 1024;
/// Maior pedaço escrito por `blocking-write-and-flush` (o app não tem mais memória que isso).
pub const MAX_BLOCKING_WRITE: usize = 16 * 1024 * 1024;

/// Mensagem de trap para o que o WASI tem e a ABI do SORAOS não (pollables, `skip`, `splice`, `write-zeroes`).
pub const UNSUPPORTED: &str = "operação de fluxo não suportada pela ABI do SORAOS (U0, ADR-028)";

/// Entrada padrão: bytes ainda não lidos e se a fonte acabou.
#[derive(Debug, Default)]
pub struct Stdin {
    buf: VecDeque<u8>,
    eof: bool,
}

/// Resultado de uma leitura.
#[derive(Debug, PartialEq, Eq)]
pub enum Read {
    /// Bytes lidos; vazio = nada disponível agora (só em `read` sem bloqueio).
    Data(Vec<u8>),
    /// A fonte acabou e não há mais bytes: `stream-error::closed`.
    Closed,
}

impl Stdin {
    /// Há bytes prontos?
    pub fn has_data(&self) -> bool {
        !self.buf.is_empty()
    }

    /// A fonte acabou (e o buffer pode ainda ter bytes)?
    pub fn at_eof(&self) -> bool {
        self.eof
    }

    /// Alimenta com uma linha do terminal (acrescenta `\n`); `None` = fim da entrada.
    pub fn feed_line(&mut self, line: Option<String>) {
        match line {
            Some(l) => {
                self.buf.extend(l.as_bytes());
                self.buf.push_back(b'\n');
            }
            None => self.eof = true,
        }
    }

    /// Alimenta com bytes (de um pipe); `last` marca o fim.
    pub fn feed(&mut self, data: &[u8], last: bool) {
        self.buf.extend(data);
        if last {
            self.eof = true;
        }
    }

    /// Lê até `max` bytes (no máximo [`MAX_READ`]) do que já está no buffer.
    pub fn take(&mut self, max: u64) -> Read {
        let n = (max.min(MAX_READ) as usize).min(self.buf.len());
        if n == 0 {
            return if self.eof && self.buf.is_empty() {
                Read::Closed
            } else {
                Read::Data(Vec::new())
            };
        }
        Read::Data(self.buf.drain(..n).collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_is_not_closed_until_eof() {
        let mut s = Stdin::default();
        assert_eq!(s.take(10), Read::Data(Vec::new()));
        s.feed_line(None);
        assert_eq!(s.take(10), Read::Closed);
    }

    #[test]
    fn lines_get_a_newline_and_split_by_size() {
        let mut s = Stdin::default();
        s.feed_line(Some("abcdef".into()));
        assert_eq!(s.take(4), Read::Data(b"abcd".to_vec()));
        assert_eq!(s.take(100), Read::Data(b"ef\n".to_vec()));
        s.feed_line(None);
        assert_eq!(s.take(100), Read::Closed);
    }

    #[test]
    fn bytes_stay_after_eof() {
        let mut s = Stdin::default();
        s.feed(b"xy", true);
        assert_eq!(s.take(1), Read::Data(b"x".to_vec()));
        assert_eq!(s.take(9), Read::Data(b"y".to_vec()));
        assert_eq!(s.take(9), Read::Closed);
    }

    #[test]
    fn read_is_capped() {
        let mut s = Stdin::default();
        s.feed(&alloc::vec![7u8; (MAX_READ as usize) + 10], false);
        let Read::Data(d) = s.take(u64::MAX) else { panic!() };
        assert_eq!(d.len(), MAX_READ as usize);
    }
}
