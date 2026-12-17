//! Em um processo à parte: sem fonte de entropia (ou com a fonte falhando) o handshake nem começa.
mod common;

use common::*;
use sora_tls::{Config, Stream, entropy};

#[test]
fn no_entropy_means_no_handshake() {
    let p = pki(&["localhost"]);
    let (port, _h) = serve_once(&p, Vec::new(), &[&rustls::version::TLS13]);
    let cfg = Config::new(&[&p.ca_der], now).unwrap();
    // fonte que sempre falha (como a syscall `random` sem hardware)
    entropy::set_source(|_| false);
    let s = std::net::TcpStream::connect(("127.0.0.1", port)).unwrap();
    let e = Stream::connect(Tcp(s), &cfg, "localhost").err().expect("sem entropia não conecta");
    assert!(e.0.contains("TLS"), "{e}");
}
