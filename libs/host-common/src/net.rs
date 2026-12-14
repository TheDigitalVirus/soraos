//! `sora:app/net` (ADR-032): o contrato de rede que as duas edições cumprem, mais um loopback em
//! memória ([`Loop`]) para testes e para o `Headless`.

use alloc::collections::{BTreeMap, VecDeque};
use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec::Vec;

/// Maior pedaço de dados trocado por chamada (`send`/`recv`).
pub const MAX_IO: usize = 64 * 1024;

/// Mensagem de prazo vencido.
pub const TIMEOUT: &str = "tempo esgotado";

/// Mensagem de quando o host não oferece rede.
pub fn not_available() -> String {
    "rede indisponível neste sistema".to_string()
}

/// Estado da interface (`link-info`).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Link {
    pub up: bool,
    pub address: String,
    pub gateway: String,
    pub dns: String,
    pub mac: String,
}

/// Datagrama UDP recebido.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Datagram {
    pub from: String,
    pub port: u16,
    pub data: Vec<u8>,
}

/// O que uma plataforma oferece aos apps com a capability `net`.
pub trait Net {
    fn link(&mut self) -> Result<Link, String>;
    fn resolve(&mut self, name: &str, timeout_ms: u32) -> Result<String, String>;
    fn ping(&mut self, host: &str, timeout_ms: u32) -> Result<u32, String>;
    fn tcp_connect(&mut self, host: &str, port: u16, timeout_ms: u32) -> Result<u32, String>;
    fn tcp_listen(&mut self, port: u16) -> Result<u32, String>;
    fn tcp_accept(&mut self, listener: u32, timeout_ms: u32) -> Result<u32, String>;
    fn tcp_send(&mut self, sock: u32, data: &[u8]) -> Result<u32, String>;
    /// Vazio = fim do fluxo.
    fn tcp_recv(&mut self, sock: u32, max: u32, timeout_ms: u32) -> Result<Vec<u8>, String>;
    fn udp_bind(&mut self, port: u16) -> Result<u32, String>;
    fn udp_send_to(&mut self, sock: u32, host: &str, port: u16, data: &[u8]) -> Result<u32, String>;
    fn udp_recv_from(&mut self, sock: u32, max: u32, timeout_ms: u32) -> Result<Datagram, String>;
    fn close(&mut self, sock: u32);
}

/// Lê `a.b.c.d` (cada parte 0..=255, sem zeros à esquerda estranhos).
pub fn parse_ipv4(s: &str) -> Option<[u8; 4]> {
    let mut out = [0u8; 4];
    let mut n = 0;
    for part in s.split('.') {
        if n == 4 || part.is_empty() || part.len() > 3 || !part.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        out[n] = part.parse().ok()?;
        n += 1;
    }
    (n == 4).then_some(out)
}

/// `[a, b, c, d]` → `a.b.c.d`.
pub fn fmt_ipv4(a: [u8; 4]) -> String {
    format!("{}.{}.{}.{}", a[0], a[1], a[2], a[3])
}

enum Sock {
    Listener { port: u16, pending: VecDeque<u32> },
    Tcp { peer: Option<u32>, rx: VecDeque<u8>, peer_closed: bool },
    Udp { port: u16, queue: VecDeque<Datagram> },
}

/// Rede só de loopback (`127.0.0.1`/`localhost`), em memória e de uma thread só: uma chamada que
/// precisaria esperar devolve `tempo esgotado` na hora.
#[derive(Default)]
pub struct Loop {
    socks: BTreeMap<u32, Sock>,
    next: u32,
}

fn is_local(host: &str) -> bool {
    host == "localhost" || parse_ipv4(host).is_some_and(|a| a[0] == 127)
}

impl Loop {
    pub fn new() -> Self {
        Self { socks: BTreeMap::new(), next: 1 }
    }

    fn add(&mut self, s: Sock) -> u32 {
        let id = self.next;
        self.next += 1;
        self.socks.insert(id, s);
        id
    }

    fn port_taken(&self, port: u16) -> bool {
        self.socks.values().any(|s| matches!(s, Sock::Listener { port: p, .. } | Sock::Udp { port: p, .. } if *p == port))
    }
}

impl Net for Loop {
    fn link(&mut self) -> Result<Link, String> {
        Ok(Link { up: true, address: "127.0.0.1/8".into(), gateway: String::new(), dns: String::new(), mac: "00:00:00:00:00:00".into() })
    }

    fn resolve(&mut self, name: &str, _timeout_ms: u32) -> Result<String, String> {
        if name == "localhost" {
            return Ok("127.0.0.1".into());
        }
        match parse_ipv4(name) {
            Some(a) => Ok(fmt_ipv4(a)),
            None => Err(format!("não foi possível resolver '{name}'")),
        }
    }

    fn ping(&mut self, host: &str, _timeout_ms: u32) -> Result<u32, String> {
        if is_local(host) { Ok(0) } else { Err(TIMEOUT.to_string()) }
    }

    fn tcp_connect(&mut self, host: &str, port: u16, _timeout_ms: u32) -> Result<u32, String> {
        if !is_local(host) {
            return Err("rede inacessível".to_string());
        }
        let lid = self
            .socks
            .iter()
            .find(|(_, s)| matches!(s, Sock::Listener { port: p, .. } if *p == port))
            .map(|(&id, _)| id)
            .ok_or_else(|| "conexão recusada".to_string())?;
        let a = self.add(Sock::Tcp { peer: None, rx: VecDeque::new(), peer_closed: false });
        let b = self.add(Sock::Tcp { peer: Some(a), rx: VecDeque::new(), peer_closed: false });
        if let Some(Sock::Tcp { peer, .. }) = self.socks.get_mut(&a) {
            *peer = Some(b);
        }
        if let Some(Sock::Listener { pending, .. }) = self.socks.get_mut(&lid) {
            pending.push_back(b);
        }
        Ok(a)
    }

    fn tcp_listen(&mut self, port: u16) -> Result<u32, String> {
        if port == 0 || self.port_taken(port) {
            return Err(format!("porta {port} indisponível"));
        }
        Ok(self.add(Sock::Listener { port, pending: VecDeque::new() }))
    }

    fn tcp_accept(&mut self, listener: u32, _timeout_ms: u32) -> Result<u32, String> {
        match self.socks.get_mut(&listener) {
            Some(Sock::Listener { pending, .. }) => pending.pop_front().ok_or_else(|| TIMEOUT.to_string()),
            _ => Err("não é um socket de escuta".to_string()),
        }
    }

    fn tcp_send(&mut self, sock: u32, data: &[u8]) -> Result<u32, String> {
        let data = &data[..data.len().min(MAX_IO)];
        let Some(Sock::Tcp { peer: Some(p), .. }) = self.socks.get(&sock) else {
            return Err("não é um socket TCP conectado".to_string());
        };
        let p = *p;
        match self.socks.get_mut(&p) {
            Some(Sock::Tcp { rx, .. }) => {
                rx.extend(data);
                Ok(data.len() as u32)
            }
            _ => Err("conexão encerrada pelo outro lado".to_string()),
        }
    }

    fn tcp_recv(&mut self, sock: u32, max: u32, _timeout_ms: u32) -> Result<Vec<u8>, String> {
        let max = (max as usize).min(MAX_IO);
        let peer_gone = match self.socks.get(&sock) {
            Some(Sock::Tcp { peer: Some(p), .. }) => !self.socks.contains_key(p),
            Some(Sock::Tcp { peer: None, .. }) => true,
            _ => return Err("não é um socket TCP conectado".to_string()),
        };
        let Some(Sock::Tcp { rx, peer_closed, .. }) = self.socks.get_mut(&sock) else { unreachable!() };
        if rx.is_empty() {
            return if peer_gone || *peer_closed { Ok(Vec::new()) } else { Err(TIMEOUT.to_string()) };
        }
        let n = rx.len().min(max);
        Ok(rx.drain(..n).collect())
    }

    fn udp_bind(&mut self, port: u16) -> Result<u32, String> {
        if port == 0 || self.port_taken(port) {
            return Err(format!("porta {port} indisponível"));
        }
        Ok(self.add(Sock::Udp { port, queue: VecDeque::new() }))
    }

    fn udp_send_to(&mut self, sock: u32, host: &str, port: u16, data: &[u8]) -> Result<u32, String> {
        let Some(Sock::Udp { port: from_port, .. }) = self.socks.get(&sock) else {
            return Err("não é um socket UDP".to_string());
        };
        let from_port = *from_port;
        if !is_local(host) {
            return Err("rede inacessível".to_string());
        }
        let data = data[..data.len().min(MAX_IO)].to_vec();
        let n = data.len() as u32;
        // sem ninguém na porta, o datagrama some (UDP não avisa)
        for s in self.socks.values_mut() {
            if let Sock::Udp { port: p, queue } = s {
                if *p == port {
                    queue.push_back(Datagram { from: "127.0.0.1".into(), port: from_port, data: data.clone() });
                    break;
                }
            }
        }
        Ok(n)
    }

    fn udp_recv_from(&mut self, sock: u32, max: u32, _timeout_ms: u32) -> Result<Datagram, String> {
        match self.socks.get_mut(&sock) {
            Some(Sock::Udp { queue, .. }) => {
                let mut d = queue.pop_front().ok_or_else(|| TIMEOUT.to_string())?;
                d.data.truncate((max as usize).min(MAX_IO));
                Ok(d)
            }
            _ => Err("não é um socket UDP".to_string()),
        }
    }

    fn close(&mut self, sock: u32) {
        let Some(s) = self.socks.remove(&sock) else { return };
        match s {
            Sock::Tcp { peer: Some(p), .. } => {
                if let Some(Sock::Tcp { peer_closed, .. }) = self.socks.get_mut(&p) {
                    *peer_closed = true;
                }
            }
            Sock::Listener { pending, .. } => {
                // conexões que ninguém aceitou caem
                for c in pending {
                    self.close(c);
                }
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ipv4_parsing() {
        assert_eq!(parse_ipv4("10.0.2.15"), Some([10, 0, 2, 15]));
        for bad in ["", "1.2.3", "1.2.3.4.5", "256.1.1.1", "a.b.c.d", "1..2.3", "1.2.3.-4", "1.2.3.4 "] {
            assert_eq!(parse_ipv4(bad), None, "{bad:?}");
        }
        assert_eq!(fmt_ipv4([127, 0, 0, 1]), "127.0.0.1");
    }

    #[test]
    fn tcp_roundtrip_and_eof() {
        let mut n = Loop::new();
        assert_eq!(n.tcp_connect("127.0.0.1", 80, 0).unwrap_err(), "conexão recusada");
        let l = n.tcp_listen(7000).unwrap();
        assert_eq!(n.tcp_accept(l, 0).unwrap_err(), TIMEOUT);
        let c = n.tcp_connect("localhost", 7000, 0).unwrap();
        let s = n.tcp_accept(l, 0).unwrap();
        assert_eq!(n.tcp_send(c, b"ola").unwrap(), 3);
        assert_eq!(n.tcp_recv(s, 100, 0).unwrap(), b"ola");
        assert_eq!(n.tcp_recv(s, 100, 0).unwrap_err(), TIMEOUT);
        n.tcp_send(s, b"resposta longa").unwrap();
        assert_eq!(n.tcp_recv(c, 4, 0).unwrap(), b"resp");
        assert_eq!(n.tcp_recv(c, 100, 0).unwrap(), b"osta longa");
        n.close(c);
        assert_eq!(n.tcp_recv(s, 100, 0).unwrap(), b""); // fim do fluxo
        assert!(n.tcp_send(s, b"x").is_err());
        n.close(s);
        assert!(n.tcp_recv(s, 1, 0).is_err()); // handle inválido
    }

    #[test]
    fn udp_and_ports() {
        let mut n = Loop::new();
        let a = n.udp_bind(5000).unwrap();
        let b = n.udp_bind(5001).unwrap();
        assert!(n.udp_bind(5000).is_err());
        assert!(n.tcp_listen(5001).is_err());
        n.udp_send_to(a, "127.0.0.1", 5001, b"ping").unwrap();
        let d = n.udp_recv_from(b, 2, 0).unwrap();
        assert_eq!((d.from.as_str(), d.port, d.data.as_slice()), ("127.0.0.1", 5000, &b"pi"[..]));
        assert_eq!(n.udp_recv_from(b, 10, 0).unwrap_err(), TIMEOUT);
        assert!(n.udp_send_to(a, "8.8.8.8", 53, b"x").is_err());
        n.close(b);
        assert!(n.udp_bind(5001).is_ok()); // a porta volta
    }

    #[test]
    fn resolve_and_ping() {
        let mut n = Loop::new();
        assert_eq!(n.resolve("localhost", 0).unwrap(), "127.0.0.1");
        assert_eq!(n.resolve("10.1.2.3", 0).unwrap(), "10.1.2.3");
        assert!(n.resolve("exemplo.com", 0).is_err());
        assert_eq!(n.ping("127.0.0.1", 100).unwrap(), 0);
        assert!(n.ping("1.1.1.1", 100).is_err());
        assert!(n.link().unwrap().up);
    }
}
