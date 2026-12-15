//! Lógica de host compartilhada entre a Linux Edition e o SORAOS Core.
//!
//! Este crate é `no_std` + `alloc` para compilar dentro do kernel Core e
//! também no `sorad` (Linux). Nada aqui pode depender de sistema operacional.

#![no_std]
#![forbid(unsafe_code)]

extern crate alloc;
#[cfg(any(test, feature = "std"))]
extern crate std;

pub mod fs;
pub mod gfx;
pub mod handle;
pub mod http;
pub mod i18n;
pub mod ipc;
pub mod keys;
pub mod manifest;
pub mod net;
pub mod proc;
pub mod settings;
pub mod sysinfo;
pub mod storage;
pub mod update;
pub mod stdio;
pub mod wasi;
pub mod wasifs;
pub mod wm;

pub use manifest::{Capability, Manifest, ManifestError};

/// Versão da ABI `sora:app` implementada por este host.
pub const ABI_VERSION: &str = "0.2.0";

/// Verifica se um app que declara `required` pode rodar num host com `ABI_VERSION`.
///
/// Regra (semver, fase 0.x): major e minor precisam ser iguais.
pub fn abi_compatible(required: &str) -> bool {
    fn major_minor(v: &str) -> Option<(&str, &str)> {
        let mut it = v.split('.');
        Some((it.next()?, it.next()?))
    }
    match (major_minor(required), major_minor(ABI_VERSION)) {
        (Some(a), Some(b)) => a == b,
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn abi_compat() {
        assert!(abi_compatible("0.2.0"));
        assert!(abi_compatible("0.2.7"));
        assert!(
            !abi_compatible("0.1.0"),
            "0.1 → 0.2 quebrou a ABI (ADR-009)"
        );
        assert!(!abi_compatible("0.3.0"));
        assert!(!abi_compatible("lixo"));
    }
}
