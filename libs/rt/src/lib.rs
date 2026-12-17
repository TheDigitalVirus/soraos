//! `sora-rt` — runtime de user-space dos processos **nativos** de ring 3 do SORAOS Core (x86_64).
//!
//! Apps WASM não usam este crate (falam a ABI `sora:app`, via `libs/sdk`). Ele é para os poucos
//! binários nativos da sysimg assinada, como o `compd`.
//!
//! | módulo | o quê |
//! |---|---|
//! | [`sys`] | syscalls cruas (`int 0x80`) |
//! | [`error`] | [`Error`] e [`Result`] |
//! | [`process`] | sair, pid, ceder, iniciar e esperar apps, entrada anexada pelo kernel |
//! | [`io`] | `print!`/`println!`, registro do kernel, terminal, fluxos padrão |
//! | [`ipc`] | [`ipc::Channel`]: mensagens e objetos entre processos |
//! | [`handle`] | [`handle::Handle`] (fecha no drop) e [`handle::Mapping`] (desmapeia no drop) |
//! | [`fs`] | arquivos da pasta pessoal e diretório de trabalho |
//! | [`time`] | relógios monotônico e de parede |
//! | [`random`] | aleatório do kernel (falha fechado) |
//! | [`display`] | framebuffer (só processo de exibição) |
//! | [`input`] | eventos de entrada |
//! | [`msg`] | codificador/decodificador little-endian para protocolos |
//! | [`lineedit`] | editor de linha (máquina de estados pura) |
//!
//! Um programa:
//!
//! ```ignore
//! #![no_std]
//! #![no_main]
//! sora_rt::entry!(main);
//! fn main() -> i64 {
//!     sora_rt::println!("pid {}", sora_rt::process::pid());
//!     0
//! }
//! ```
//!
//! O alocador global e o tratador de pânico só entram no alvo sem sistema (`target_os = "none"`).
//! No host as syscalls devolvem `ENOSYS` (nos testes, um kernel simulado), para a lib ser testável.
//!
//! Partes adaptadas do `vibe-rt` (vibeOS, MIT): ver `README.md`.
#![no_std]

extern crate alloc;
#[cfg(test)]
extern crate std;

pub mod display;
pub mod error;
pub mod fs;
pub mod handle;
#[cfg(target_os = "none")]
mod heap;
pub mod input;
pub mod io;
pub mod ipc;
pub mod lineedit;
pub mod msg;
pub mod process;
pub mod random;
mod start;
pub mod sys;
pub mod time;

pub use error::{Error, Result};
pub use sora_abi as abi;

#[cfg(test)]
mod tests;
