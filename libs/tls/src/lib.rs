//! Cliente TLS 1.3 do SORAOS (U5).
//!
//! - [`provider`]: `CryptoProvider` do rustls **só com TLS 1.3**, derivado do `rustls-rustcrypto`
//!   (MIT/Apache-2.0) e reduzido ao que um cliente precisa: AES-GCM e ChaCha20-Poly1305, X25519 e
//!   P-256/P-384, verificação ECDSA/Ed25519/RSA. Sem TLS 1.2, QUIC nem chaves privadas. O aleatório
//!   vem de [`entropy`] e **falha fechado**.
//! - [`Stream`]: cliente sobre a API *unbuffered* do rustls (que funciona sem `std`), independente
//!   de E/S: quem usa fornece um [`Transport`].
#![no_std]

extern crate alloc;

use alloc::sync::Arc;

use rustls::crypto::{CipherSuiteCommon, CryptoProvider, GetRandomFailed, KeyProvider, SecureRandom};
use rustls::{CipherSuite, SupportedCipherSuite, Tls13CipherSuite};

mod aead;
mod client;
pub mod entropy;
mod hash;
mod hmac;
mod kx;
pub mod roots;
mod verify;

pub use client::{Config, Error, Stream, Transport};
pub use rustls::pki_types;

#[derive(Debug)]
struct Provider;

impl SecureRandom for Provider {
    fn fill(&self, bytes: &mut [u8]) -> Result<(), GetRandomFailed> {
        if entropy::fill(bytes) { Ok(()) } else { Err(GetRandomFailed) }
    }
}

/// Cliente apenas: não há chave privada para carregar.
impl KeyProvider for Provider {
    fn load_private_key(
        &self,
        _: pki_types::PrivateKeyDer<'static>,
    ) -> Result<Arc<dyn rustls::sign::SigningKey>, rustls::Error> {
        Err(rustls::Error::General("sora-tls é só cliente: sem chaves privadas".into()))
    }
}

pub const TLS13_AES_128_GCM_SHA256: SupportedCipherSuite = SupportedCipherSuite::Tls13(&Tls13CipherSuite {
    common: CipherSuiteCommon {
        suite: CipherSuite::TLS13_AES_128_GCM_SHA256,
        hash_provider: hash::SHA256,
        confidentiality_limit: 1 << 23,
    },
    hkdf_provider: &rustls::crypto::tls13::HkdfUsingHmac(hmac::SHA256),
    aead_alg: &aead::gcm::Tls13Aes128Gcm,
    quic: None,
});

pub const TLS13_AES_256_GCM_SHA384: SupportedCipherSuite = SupportedCipherSuite::Tls13(&Tls13CipherSuite {
    common: CipherSuiteCommon {
        suite: CipherSuite::TLS13_AES_256_GCM_SHA384,
        hash_provider: hash::SHA384,
        confidentiality_limit: 1 << 23,
    },
    hkdf_provider: &rustls::crypto::tls13::HkdfUsingHmac(hmac::SHA384),
    aead_alg: &aead::gcm::Tls13Aes256Gcm,
    quic: None,
});

pub const TLS13_CHACHA20_POLY1305_SHA256: SupportedCipherSuite = SupportedCipherSuite::Tls13(&Tls13CipherSuite {
    common: CipherSuiteCommon {
        suite: CipherSuite::TLS13_CHACHA20_POLY1305_SHA256,
        hash_provider: hash::SHA256,
        confidentiality_limit: u64::MAX,
    },
    hkdf_provider: &rustls::crypto::tls13::HkdfUsingHmac(hmac::SHA256),
    aead_alg: &aead::chacha20::Chacha20Poly1305,
    quic: None,
});

static SUITES: [SupportedCipherSuite; 3] =
    [TLS13_AES_128_GCM_SHA256, TLS13_AES_256_GCM_SHA384, TLS13_CHACHA20_POLY1305_SHA256];

/// O provedor de criptografia do SORAOS (só TLS 1.3, só cliente).
pub fn provider() -> CryptoProvider {
    CryptoProvider {
        cipher_suites: SUITES.to_vec(),
        kx_groups: kx::ALL_KX_GROUPS.to_vec(),
        signature_verification_algorithms: verify::ALGORITHMS,
        secure_random: &Provider,
        key_provider: &Provider,
    }
}
