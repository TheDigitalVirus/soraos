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
    /// Raízes de confiança do sistema para o TLS (formato `roots.bin` do `sora-tls`).
    fn trust_roots(&mut self) -> Result<Vec<u8>, String> {
        Err("este sistema não tem raízes de confiança para o TLS".to_string())
    }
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

/// Formato de fio da syscall `net` (Core): o runtime de ring 3 ([`Remote`]) codifica cada chamada
/// do trait [`Net`] num pedido, e o kernel decodifica e executa com [`serve`] sobre a pilha de
/// verdade. Pedido: `op u8` + operandos (inteiros LE; texto e bytes com prefixo de tamanho:
/// `u16` para texto, `u32` para bytes). Resposta (em caso de sucesso): `u32` LE para
/// identificadores/contagens, texto cru para `resolve`, bytes crus para `tcp-recv`.
pub mod wire {
    use super::*;

    pub const LINK: u8 = 1;
    pub const RESOLVE: u8 = 2;
    pub const PING: u8 = 3;
    pub const TCP_CONNECT: u8 = 4;
    pub const TCP_LISTEN: u8 = 5;
    pub const TCP_ACCEPT: u8 = 6;
    pub const TCP_SEND: u8 = 7;
    pub const TCP_RECV: u8 = 8;
    pub const UDP_BIND: u8 = 9;
    pub const UDP_SEND_TO: u8 = 10;
    pub const UDP_RECV_FROM: u8 = 11;
    pub const CLOSE: u8 = 12;
    pub const TRUST_ROOTS: u8 = 13;

    fn put_str(out: &mut Vec<u8>, s: &str) {
        let n = s.len().min(u16::MAX as usize);
        out.extend_from_slice(&(n as u16).to_le_bytes());
        out.extend_from_slice(&s.as_bytes()[..n]);
    }

    fn put_bytes(out: &mut Vec<u8>, b: &[u8]) {
        out.extend_from_slice(&(b.len() as u32).to_le_bytes());
        out.extend_from_slice(b);
    }

    /// Leitor de operandos; qualquer falta de bytes vira erro.
    pub struct Reader<'a>(&'a [u8]);

    impl<'a> Reader<'a> {
        fn take(&mut self, n: usize) -> Result<&'a [u8], String> {
            if self.0.len() < n {
                return Err("pedido de rede truncado".to_string());
            }
            let (a, b) = self.0.split_at(n);
            self.0 = b;
            Ok(a)
        }
        pub fn u8(&mut self) -> Result<u8, String> {
            Ok(self.take(1)?[0])
        }
        pub fn u16(&mut self) -> Result<u16, String> {
            Ok(u16::from_le_bytes(self.take(2)?.try_into().unwrap()))
        }
        pub fn u32(&mut self) -> Result<u32, String> {
            Ok(u32::from_le_bytes(self.take(4)?.try_into().unwrap()))
        }
        pub fn str(&mut self) -> Result<String, String> {
            let n = self.u16()? as usize;
            String::from_utf8(self.take(n)?.to_vec()).map_err(|_| "texto inválido no pedido de rede".to_string())
        }
        pub fn bytes(&mut self) -> Result<&'a [u8], String> {
            let n = self.u32()? as usize;
            self.take(n)
        }
        pub fn rest(&mut self) -> &'a [u8] {
            core::mem::take(&mut self.0)
        }
    }

    /// Roda um pedido codificado em `net`; devolve a resposta codificada.
    pub fn serve(net: &mut dyn Net, req: &[u8]) -> Result<Vec<u8>, String> {
        let mut r = Reader(req);
        let u32r = |v: u32| Ok(v.to_le_bytes().to_vec());
        match r.u8()? {
            LINK => {
                let l = net.link()?;
                let mut o = Vec::new();
                o.push(u8::from(l.up));
                for s in [&l.address, &l.gateway, &l.dns, &l.mac] {
                    put_str(&mut o, s);
                }
                Ok(o)
            }
            RESOLVE => {
                let (n, t) = (r.str()?, r.u32()?);
                Ok(net.resolve(&n, t)?.into_bytes())
            }
            PING => {
                let (h, t) = (r.str()?, r.u32()?);
                u32r(net.ping(&h, t)?)
            }
            TCP_CONNECT => {
                let (h, p, t) = (r.str()?, r.u16()?, r.u32()?);
                u32r(net.tcp_connect(&h, p, t)?)
            }
            TCP_LISTEN => {
                let p = r.u16()?;
                u32r(net.tcp_listen(p)?)
            }
            TCP_ACCEPT => {
                let (l, t) = (r.u32()?, r.u32()?);
                u32r(net.tcp_accept(l, t)?)
            }
            TCP_SEND => {
                let s = r.u32()?;
                u32r(net.tcp_send(s, r.bytes()?)?)
            }
            TCP_RECV => {
                let (s, m, t) = (r.u32()?, r.u32()?, r.u32()?);
                net.tcp_recv(s, m, t)
            }
            UDP_BIND => {
                let p = r.u16()?;
                u32r(net.udp_bind(p)?)
            }
            UDP_SEND_TO => {
                let (s, h, p) = (r.u32()?, r.str()?, r.u16()?);
                u32r(net.udp_send_to(s, &h, p, r.bytes()?)?)
            }
            UDP_RECV_FROM => {
                let (s, m, t) = (r.u32()?, r.u32()?, r.u32()?);
                let d = net.udp_recv_from(s, m, t)?;
                let mut o = Vec::new();
                put_str(&mut o, &d.from);
                o.extend_from_slice(&d.port.to_le_bytes());
                o.extend_from_slice(&d.data);
                Ok(o)
            }
            CLOSE => {
                let s = r.u32()?;
                net.close(s);
                Ok(Vec::new())
            }
            TRUST_ROOTS => net.trust_roots(),
            op => Err(format!("operação de rede {op} desconhecida")),
        }
    }

    /// Lado do app: implementa [`Net`] mandando cada chamada por `call` (a syscall).
    pub struct Remote<F: FnMut(&[u8]) -> Result<Vec<u8>, String>>(pub F);

    fn num(b: Vec<u8>) -> Result<u32, String> {
        Ok(u32::from_le_bytes(b.get(..4).ok_or("resposta de rede curta")?.try_into().unwrap()))
    }

    impl<F: FnMut(&[u8]) -> Result<Vec<u8>, String>> Remote<F> {
        fn req(&mut self, op: u8, build: impl FnOnce(&mut Vec<u8>)) -> Result<Vec<u8>, String> {
            let mut o = alloc::vec![op];
            build(&mut o);
            (self.0)(&o)
        }
    }

    impl<F: FnMut(&[u8]) -> Result<Vec<u8>, String>> Net for Remote<F> {
        fn link(&mut self) -> Result<Link, String> {
            let b = self.req(LINK, |_| {})?;
            let mut r = Reader(&b);
            Ok(Link { up: r.u8()? != 0, address: r.str()?, gateway: r.str()?, dns: r.str()?, mac: r.str()? })
        }
        fn resolve(&mut self, name: &str, t: u32) -> Result<String, String> {
            let b = self.req(RESOLVE, |o| {
                put_str(o, name);
                o.extend_from_slice(&t.to_le_bytes());
            })?;
            String::from_utf8(b).map_err(|_| "resposta de rede inválida".to_string())
        }
        fn ping(&mut self, host: &str, t: u32) -> Result<u32, String> {
            num(self.req(PING, |o| {
                put_str(o, host);
                o.extend_from_slice(&t.to_le_bytes());
            })?)
        }
        fn tcp_connect(&mut self, host: &str, port: u16, t: u32) -> Result<u32, String> {
            num(self.req(TCP_CONNECT, |o| {
                put_str(o, host);
                o.extend_from_slice(&port.to_le_bytes());
                o.extend_from_slice(&t.to_le_bytes());
            })?)
        }
        fn tcp_listen(&mut self, port: u16) -> Result<u32, String> {
            num(self.req(TCP_LISTEN, |o| o.extend_from_slice(&port.to_le_bytes()))?)
        }
        fn tcp_accept(&mut self, l: u32, t: u32) -> Result<u32, String> {
            num(self.req(TCP_ACCEPT, |o| {
                o.extend_from_slice(&l.to_le_bytes());
                o.extend_from_slice(&t.to_le_bytes());
            })?)
        }
        fn tcp_send(&mut self, s: u32, d: &[u8]) -> Result<u32, String> {
            num(self.req(TCP_SEND, |o| {
                o.extend_from_slice(&s.to_le_bytes());
                put_bytes(o, &d[..d.len().min(MAX_IO)]);
            })?)
        }
        fn tcp_recv(&mut self, s: u32, max: u32, t: u32) -> Result<Vec<u8>, String> {
            self.req(TCP_RECV, |o| {
                for v in [s, max, t] {
                    o.extend_from_slice(&v.to_le_bytes());
                }
            })
        }
        fn udp_bind(&mut self, port: u16) -> Result<u32, String> {
            num(self.req(UDP_BIND, |o| o.extend_from_slice(&port.to_le_bytes()))?)
        }
        fn udp_send_to(&mut self, s: u32, host: &str, port: u16, d: &[u8]) -> Result<u32, String> {
            num(self.req(UDP_SEND_TO, |o| {
                o.extend_from_slice(&s.to_le_bytes());
                put_str(o, host);
                o.extend_from_slice(&port.to_le_bytes());
                put_bytes(o, &d[..d.len().min(MAX_IO)]);
            })?)
        }
        fn udp_recv_from(&mut self, s: u32, max: u32, t: u32) -> Result<Datagram, String> {
            let b = self.req(UDP_RECV_FROM, |o| {
                for v in [s, max, t] {
                    o.extend_from_slice(&v.to_le_bytes());
                }
            })?;
            let mut r = Reader(&b);
            let from = r.str()?;
            let port = r.u16()?;
            Ok(Datagram { from, port, data: r.rest().to_vec() })
        }
        fn close(&mut self, s: u32) {
            let _ = self.req(CLOSE, |o| o.extend_from_slice(&s.to_le_bytes()));
        }
        fn trust_roots(&mut self) -> Result<Vec<u8>, String> {
            self.req(TRUST_ROOTS, |_| {})
        }
    }
}

#[cfg(test)]
mod wire_tests {
    use super::wire::{Remote, serve};
    use super::*;

    #[test]
    fn remote_over_serve_matches_loop() {
        let mut backend = Loop::new();
        let mut n = Remote(|req: &[u8]| serve(&mut backend, req));
        assert!(n.link().unwrap().up);
        assert_eq!(n.resolve("localhost", 0).unwrap(), "127.0.0.1");
        let l = n.tcp_listen(9000).unwrap();
        let c = n.tcp_connect("127.0.0.1", 9000, 10).unwrap();
        let s = n.tcp_accept(l, 10).unwrap();
        assert_eq!(n.tcp_send(c, b"abc").unwrap(), 3);
        assert_eq!(n.tcp_recv(s, 10, 10).unwrap(), b"abc");
        assert_eq!(n.tcp_recv(s, 10, 10).unwrap_err(), TIMEOUT);
        n.close(c);
        assert_eq!(n.tcp_recv(s, 10, 10).unwrap(), b"");
        let a = n.udp_bind(9001).unwrap();
        let b = n.udp_bind(9002).unwrap();
        n.udp_send_to(a, "127.0.0.1", 9002, b"xy").unwrap();
        let d = n.udp_recv_from(b, 10, 10).unwrap();
        assert_eq!((d.from.as_str(), d.port, d.data.as_slice()), ("127.0.0.1", 9001, &b"xy"[..]));
        assert_eq!(n.ping("127.0.0.1", 10).unwrap(), 0);
    }

    #[test]
    fn serve_rejects_garbage() {
        let mut l = Loop::new();
        assert!(serve(&mut l, &[]).is_err());
        assert!(serve(&mut l, &[99]).is_err());
        assert!(serve(&mut l, &[wire::TCP_SEND, 1, 0]).is_err());
        assert!(serve(&mut l, &[wire::RESOLVE, 5, 0, b'a']).is_err());
    }
}
