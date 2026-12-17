#![allow(deprecated)]
//! Cada suíte, cada grupo de troca de chaves e cada tipo de chave de certificado, contra um
//! servidor rustls/ring que só oferece aquela combinação.
mod common;

use common::*;
use rustls::crypto::ring::{cipher_suite, kx_group};
use sora_tls::{Config, Stream, entropy};

fn roundtrip(p: &Pki, provider: rustls::crypto::CryptoProvider) {
    entropy::set_source(urandom);
    let (port, h) = serve_with(p, b"ok\n".to_vec(), &[&rustls::version::TLS13], provider);
    let cfg = Config::new(&[&p.ca_der], now).unwrap();
    let sock = std::net::TcpStream::connect(("127.0.0.1", port)).unwrap();
    let mut s = Stream::connect(Tcp(sock), &cfg, "localhost").unwrap();
    s.write_all(b"oi\n").unwrap();
    let mut got = Vec::new();
    loop {
        let r = s.read().unwrap();
        if r.is_empty() {
            break;
        }
        got.extend_from_slice(&r);
    }
    assert_eq!(got, b"ok\n");
    assert_eq!(h.join().unwrap(), b"oi\n");
}

fn only(suite: rustls::SupportedCipherSuite, group: &'static dyn rustls::crypto::SupportedKxGroup) -> rustls::crypto::CryptoProvider {
    let mut p = rustls::crypto::ring::default_provider();
    p.cipher_suites = vec![suite];
    p.kx_groups = vec![group];
    p
}

#[test]
fn every_suite_and_group() {
    let p = pki(&["localhost"]);
    let suites = [
        cipher_suite::TLS13_AES_128_GCM_SHA256,
        cipher_suite::TLS13_AES_256_GCM_SHA384,
        cipher_suite::TLS13_CHACHA20_POLY1305_SHA256,
    ];
    let groups: [&'static dyn rustls::crypto::SupportedKxGroup; 3] = [kx_group::X25519, kx_group::SECP256R1, kx_group::SECP384R1];
    for s in suites {
        for g in groups {
            roundtrip(&p, only(s, g));
        }
    }
}

#[test]
fn certificate_key_types() {
    for alg in [&rcgen::PKCS_ECDSA_P256_SHA256, &rcgen::PKCS_ECDSA_P384_SHA384, &rcgen::PKCS_ED25519] {
        let p = pki_alg(&["localhost"], alg);
        roundtrip(&p, rustls::crypto::ring::default_provider());
    }
}

/// Cadeia RSA (CA e folha RSA-2048 com PKCS#1 v1.5 na cadeia e PSS no handshake).
#[test]
fn rsa_certificate_chain() {
    let p = pki_rsa(&["localhost"]);
    roundtrip(&p, rustls::crypto::ring::default_provider());
}
