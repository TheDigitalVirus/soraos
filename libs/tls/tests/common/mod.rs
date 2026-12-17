//! Servidor TLS de teste (rustls + ring) e transporte sobre `std::net`.
#![allow(dead_code, deprecated)]

use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::Arc;
use std::thread::JoinHandle;

use rcgen::{BasicConstraints, CertificateParams, DnType, IsCa, KeyPair};
use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer};
use sora_tls::Transport;

pub struct Pki {
    pub ca_der: Vec<u8>,
    pub leaf_der: Vec<u8>,
    pub leaf_key: Vec<u8>,
}

/// CA própria + certificado de folha para `names`.
pub fn pki(names: &[&str]) -> Pki {
    pki_alg(names, &rcgen::PKCS_ECDSA_P256_SHA256)
}

/// Como `pki`, com o algoritmo de assinatura do certificado da folha escolhido.
pub fn pki_alg(names: &[&str], alg: &'static rcgen::SignatureAlgorithm) -> Pki {
    pki_keys(names, KeyPair::generate().unwrap(), KeyPair::generate_for(alg).unwrap())
}

/// Chave RSA 2048 **só de teste** (fixture no repositório) para a CA e a folha.
pub fn pki_rsa(names: &[&str]) -> Pki {
    let pem = include_str!("../fixtures/rsa2048-test-only.pem");
    let k = || KeyPair::from_pem_and_sign_algo(pem, &rcgen::PKCS_RSA_SHA256).unwrap();
    pki_keys(names, k(), k())
}

fn pki_keys(names: &[&str], ca_key: KeyPair, leaf_key: KeyPair) -> Pki {
    let mut ca_params = CertificateParams::new(Vec::<String>::new()).unwrap();
    ca_params.distinguished_name.push(DnType::CommonName, "SORAOS teste CA");
    ca_params.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
    let ca = ca_params.self_signed(&ca_key).unwrap();
    let leaf_params = CertificateParams::new(names.iter().map(|s| s.to_string()).collect::<Vec<_>>()).unwrap();
    let leaf = leaf_params.signed_by(&leaf_key, &ca, &ca_key).unwrap();
    Pki {
        ca_der: ca.der().to_vec(),
        leaf_der: leaf.der().to_vec(),
        leaf_key: leaf_key.serialize_der(),
    }
}

/// Servidor que aceita **uma** conexão, lê até `\n` e responde `resposta`, com `close_notify`.
pub fn serve_once(p: &Pki, reply: Vec<u8>, versions: &[&'static rustls::SupportedProtocolVersion]) -> (u16, JoinHandle<Vec<u8>>) {
    serve_with(p, reply, versions, rustls::crypto::ring::default_provider())
}

/// Como `serve_once`, com o provedor (suítes e grupos) escolhido.
pub fn serve_with(
    p: &Pki,
    reply: Vec<u8>,
    versions: &[&'static rustls::SupportedProtocolVersion],
    provider: rustls::crypto::CryptoProvider,
) -> (u16, JoinHandle<Vec<u8>>) {
    let provider = Arc::new(provider);
    let cfg = rustls::ServerConfig::builder_with_provider(provider)
        .with_protocol_versions(versions)
        .unwrap()
        .with_no_client_auth()
        .with_single_cert(
            vec![CertificateDer::from(p.leaf_der.clone())],
            PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(p.leaf_key.clone())),
        )
        .unwrap();
    let cfg = Arc::new(cfg);
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = l.local_addr().unwrap().port();
    let h = std::thread::spawn(move || {
        let (mut sock, _) = l.accept().unwrap();
        let mut conn = rustls::ServerConnection::new(cfg).unwrap();
        let mut got = Vec::new();
        let mut tls = rustls::Stream::new(&mut conn, &mut sock);
        let mut buf = [0u8; 4096];
        while !got.ends_with(b"\n") {
            match tls.read(&mut buf) {
                Ok(0) | Err(_) => return got,
                Ok(n) => got.extend_from_slice(&buf[..n]),
            }
        }
        let _ = tls.write_all(&reply);
        tls.conn.send_close_notify();
        let _ = tls.flush();
        got
    });
    (port, h)
}

pub struct Tcp(pub TcpStream);

impl Transport for Tcp {
    fn send(&mut self, data: &[u8]) -> Result<(), String> {
        self.0.write_all(data).map_err(|e| e.to_string())
    }

    fn recv(&mut self, max: usize) -> Result<Vec<u8>, String> {
        let mut b = vec![0u8; max.min(16 * 1024)];
        let n = self.0.read(&mut b).map_err(|e| e.to_string())?;
        b.truncate(n);
        Ok(b)
    }
}

pub fn urandom(buf: &mut [u8]) -> bool {
    std::fs::File::open("/dev/urandom").and_then(|mut f| f.read_exact(buf)).is_ok()
}

pub fn now() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs()
}
