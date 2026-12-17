//! TLS dos gates (U5c): CA de teste, servidores HTTPS no host e `roots.bin`.
//!
//! - `roots.bin` (formato de `sora_tls::roots`) = âncoras do bundle Mozilla (`webpki-roots`) e,
//!   **só nas imagens assinadas com a chave de teste**, a CA de teste. Imagem de produção
//!   (`SORA_SYSIMG_SEED` definido) nunca leva a CA de teste. Nada disso é commitado.
//! - Servidores HTTPS (rustls + ring) em 127.0.0.1, vistos pelo guest como `10.0.2.2`:
//!   `TLS_OK_PORT` (certificado da CA de teste para 10.0.2.2), `TLS_BAD_CA_PORT` (CA desconhecida)
//!   e `TLS_BAD_NAME_PORT` (CA de teste, mas o nome é outro). Todos servem `ola.txt` e afins.

use std::net::{IpAddr, Ipv4Addr, TcpListener};
use std::path::PathBuf;
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use rcgen::{BasicConstraints, CertificateParams, DnType, IsCa, KeyPair, SanType};
use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer};

pub const TLS_OK_PORT: u16 = 47127;
pub const TLS_BAD_CA_PORT: u16 = 47128;
pub const TLS_BAD_NAME_PORT: u16 = 47130;

struct Ca {
    der: Vec<u8>,
    cert: rcgen::Certificate,
    key: KeyPair,
}

fn new_ca(name: &str) -> Ca {
    let key = KeyPair::generate().expect("chave da CA de teste");
    let mut p = CertificateParams::new(Vec::<String>::new()).expect("parâmetros da CA");
    p.distinguished_name.push(DnType::CommonName, name);
    p.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
    let cert = p.self_signed(&key).expect("CA autoassinada");
    Ca { der: cert.der().to_vec(), cert, key }
}

/// Certificado de folha para o IP `10.0.2.2` ou para um nome DNS, assinado por `ca`.
fn leaf(ca: &Ca, san: SanType) -> (Vec<u8>, Vec<u8>) {
    let key = KeyPair::generate().expect("chave do servidor");
    let mut p = CertificateParams::new(Vec::<String>::new()).expect("parâmetros do servidor");
    p.subject_alt_names = vec![san];
    let cert = p.signed_by(&key, &ca.cert, &ca.key).expect("certificado do servidor");
    (cert.der().to_vec(), key.serialize_der())
}

struct Pki {
    trusted: Ca,
    stranger: Ca,
}

/// A PKI de teste é única por processo: a imagem (`roots.bin`) e os servidores têm de concordar.
fn pki() -> &'static Pki {
    static PKI: OnceLock<Pki> = OnceLock::new();
    PKI.get_or_init(|| Pki { trusted: new_ca("SORAOS teste CA"), stranger: new_ca("CA desconhecida") })
}

fn anchor(der: &[u8]) -> rustls::pki_types::TrustAnchor<'static> {
    let cert = CertificateDer::from(der.to_vec());
    webpki::anchor_from_trusted_cert(&cert).expect("âncora da CA").to_owned()
}

/// `roots.bin` da imagem.
pub fn roots_bin() -> Vec<u8> {
    let mut anchors: Vec<_> = webpki_roots::TLS_SERVER_ROOTS.iter().cloned().collect();
    // Só imagens assinadas com a chave de teste do repositório levam a CA de teste.
    if std::env::var_os("SORA_SYSIMG_SEED").is_none() {
        anchors.push(anchor(&pki().trusted.der));
    }
    sora_tls::roots::encode(&anchors)
}

fn host_ip() -> SanType {
    SanType::IpAddress(IpAddr::V4(Ipv4Addr::new(10, 0, 2, 2)))
}

fn start(port: u16, ca: &Ca, san: SanType, dir: PathBuf) {
    let (cert, key) = leaf(ca, san);
    let cfg = rustls::ServerConfig::builder_with_provider(Arc::new(rustls::crypto::ring::default_provider()))
        .with_protocol_versions(&[&rustls::version::TLS13])
        .expect("versões TLS")
        .with_no_client_auth()
        .with_single_cert(vec![CertificateDer::from(cert)], PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(key)))
        .expect("certificado do servidor");
    let cfg = Arc::new(cfg);
    match TcpListener::bind(("127.0.0.1", port)) {
        Ok(listener) => {
            std::thread::spawn(move || {
                for tcp in listener.incoming().flatten() {
                    let (cfg, dir) = (cfg.clone(), dir.clone());
                    std::thread::spawn(move || {
                        let _ = tcp.set_read_timeout(Some(Duration::from_secs(10)));
                        let Ok(conn) = rustls::ServerConnection::new(cfg) else { return };
                        let mut tls = rustls::StreamOwned::new(conn, tcp);
                        crate::netserve::answer(&mut tls, &dir);
                        tls.conn.send_close_notify();
                        let _ = std::io::Write::flush(&mut tls);
                    });
                }
            });
        }
        Err(e) => eprintln!(
            "xtask: aviso: servidor HTTPS em 127.0.0.1:{port} indisponível ({e}); os gates TLS vão falhar"
        ),
    }
}

/// Sobe (uma vez por processo) os servidores HTTPS de teste, servindo os arquivos de `dir`.
pub fn start_servers(dir: PathBuf) {
    static STARTED: std::sync::Once = std::sync::Once::new();
    STARTED.call_once(|| {
        let p = pki();
        start(TLS_OK_PORT, &p.trusted, host_ip(), dir.clone());
        start(TLS_BAD_CA_PORT, &p.stranger, host_ip(), dir.clone());
        start(TLS_BAD_NAME_PORT, &p.trusted, SanType::DnsName("outro.exemplo".try_into().expect("nome")), dir);
    });
}
