//! Arquivos `tar` e `zip` para o `tar` e o `unzip` do SORAOS (U3), `no_std` + `alloc`.
//!
//! - [`tar`]: leitura de ustar, pax e GNU (nomes longos, tamanhos base-256) e escrita ustar/pax.
//! - [`zip`]: leitura de zip com zip64, métodos *stored* e *deflate*.
//! - [`safe`]: as regras de **extração segura**; todo nome vindo de um arquivo passa por
//!   [`safe::clean`] antes de virar caminho: sem `..`, sem caminho absoluto, sem letra de unidade,
//!   sem `\`, sem NUL. Links (simbólicos e físicos) nunca são criados.
//!
//! Tudo trabalha sobre bytes em memória; quem chama decide o limite de tamanho.

#![no_std]

extern crate alloc;

pub mod safe;
pub mod tar;
pub mod zip;

/// Erro de formato, de segurança ou de limite.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Error(pub &'static str);

impl core::fmt::Display for Error {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str(self.0)
    }
}

pub type Result<T> = core::result::Result<T, Error>;

#[cfg(test)]
extern crate std;
