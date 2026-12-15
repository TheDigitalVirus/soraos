mod common;

use common::*;
use sora_tls::{Config, Stream, entropy};

fn setup() {
    entropy::set_source(urandom);
}

fn connect(port: u16, cfg: &Config, host: &str) -> Result<Stream<Tcp>, sora_tls::Error> {
    let s = std::net::TcpStream::connect(("127.0.0.1", port)).unwrap();
    Stream::connect(Tcp(s), cfg, host)
}

#[test]
fn echo_over_tls13() {
    setup();
    let p = pki(&["localhost"]);
    let (port, h) = serve_once(&p, b"pong\n".to_vec(), &[&rustls::version::TLS13]);
    let cfg = Config::new(&[&p.ca_der], now).unwrap();
    let mut s = connect(port, &cfg, "localhost").unwrap();
    s.write_all(b"ping\n").unwrap();
    let mut got = Vec::new();
    loop {
        let r = s.read().unwrap();
        if r.is_empty() {
            break;
        }
        got.extend_from_slice(&r);
    }
    assert_eq!(got, b"pong\n");
    s.close();
    assert_eq!(h.join().unwrap(), b"ping\n");
}

#[test]
fn big_payload_both_ways() {
    setup();
    let p = pki(&["localhost"]);
    let reply: Vec<u8> = (0..200_000u32).map(|i| (i % 251) as u8).collect();
    let (port, h) = serve_once(&p, reply.clone(), &[&rustls::version::TLS13]);
    let cfg = Config::new(&[&p.ca_der], now).unwrap();
    let mut s = connect(port, &cfg, "localhost").unwrap();
    let mut req = vec![b'x'; 100_000];
    req.push(b'\n');
    s.write_all(&req).unwrap();
    let mut got = Vec::new();
    loop {
        let r = s.read().unwrap();
        if r.is_empty() {
            break;
        }
        got.extend_from_slice(&r);
    }
    assert_eq!(got, reply);
    assert_eq!(h.join().unwrap(), req);
}

#[test]
fn wrong_hostname_is_rejected() {
    setup();
    let p = pki(&["localhost"]);
    let (port, _h) = serve_once(&p, Vec::new(), &[&rustls::version::TLS13]);
    let cfg = Config::new(&[&p.ca_der], now).unwrap();
    let e = connect(port, &cfg, "outro.exemplo").err().expect("nome errado deve falhar");
    assert!(e.0.contains("TLS"), "{e}");
}

#[test]
fn untrusted_ca_is_rejected() {
    setup();
    let p = pki(&["localhost"]);
    let other = pki(&["localhost"]);
    let (port, _h) = serve_once(&p, Vec::new(), &[&rustls::version::TLS13]);
    let cfg = Config::new(&[&other.ca_der], now).unwrap();
    assert!(connect(port, &cfg, "localhost").is_err());
}

#[test]
fn expired_or_future_clock_is_rejected() {
    setup();
    let p = pki(&["localhost"]);
    let (port, _h) = serve_once(&p, Vec::new(), &[&rustls::version::TLS13]);
    // relógio no ano 2200: o certificado do rcgen (válido até 4096) passa, então usa 1970
    let cfg = Config::new(&[&p.ca_der], || 1000).unwrap();
    assert!(connect(port, &cfg, "localhost").is_err());
}

#[test]
fn tls12_only_server_is_rejected() {
    setup();
    let p = pki(&["localhost"]);
    let (port, _h) = serve_once(&p, Vec::new(), &[&rustls::version::TLS12]);
    let cfg = Config::new(&[&p.ca_der], now).unwrap();
    assert!(connect(port, &cfg, "localhost").is_err());
}

#[test]
fn server_closing_mid_handshake_is_an_error() {
    setup();
    let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = l.local_addr().unwrap().port();
    let h = std::thread::spawn(move || drop(l.accept().unwrap()));
    let p = pki(&["localhost"]);
    let cfg = Config::new(&[&p.ca_der], now).unwrap();
    assert!(connect(port, &cfg, "localhost").is_err());
    h.join().unwrap();
}

#[test]
fn config_without_roots_or_with_garbage_fails() {
    assert!(Config::new(&[], now).is_err());
    assert!(Config::new(&[b"nao e um certificado"], now).is_err());
}
