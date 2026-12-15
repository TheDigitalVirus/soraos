//! `sora:app/net` (ADR-032) na Linux Edition: `std::net` com prazos. Os sockets são do app e
//! fecham quando ele termina (o `AppState` é descartado).

use std::collections::BTreeMap;
use std::io::{ErrorKind, Read, Write};
use std::net::{
    IpAddr, Ipv4Addr, SocketAddr, SocketAddrV4, TcpListener, TcpStream, ToSocketAddrs, UdpSocket,
};
use std::time::{Duration, Instant};

use sora_host_common::Capability;
use sora_host_common::net::{Datagram, Link, MAX_IO, Net, TIMEOUT, parse_ipv4};

use crate::AppState;
use crate::sora::app::net as wit;

const IFACE: &str = "sora:app/net";

enum Sock {
    Listener(TcpListener),
    Tcp(TcpStream),
    Udp(UdpSocket),
}

/// Sockets abertos por um app.
#[derive(Default)]
pub struct StdNet {
    socks: BTreeMap<u32, Sock>,
    next: u32,
}

fn dur(ms: u32) -> Option<Duration> {
    // `set_*_timeout(Some(0))` é erro; 0 = "não esperar" vira 1 ms.
    Some(Duration::from_millis(u64::from(ms.max(1))))
}

fn msg(e: &std::io::Error) -> String {
    match e.kind() {
        ErrorKind::WouldBlock | ErrorKind::TimedOut => TIMEOUT.to_string(),
        ErrorKind::ConnectionRefused => "conexão recusada".to_string(),
        ErrorKind::ConnectionReset | ErrorKind::ConnectionAborted | ErrorKind::BrokenPipe => {
            "conexão encerrada pelo outro lado".to_string()
        }
        ErrorKind::AddrInUse => "porta já está em uso".to_string(),
        ErrorKind::AddrNotAvailable | ErrorKind::PermissionDenied => "endereço indisponível".to_string(),
        ErrorKind::NetworkUnreachable | ErrorKind::HostUnreachable => "rede inacessível".to_string(),
        _ => e.to_string(),
    }
}

fn v4(host: &str, timeout_ms: u32) -> Result<Ipv4Addr, String> {
    if let Some(a) = parse_ipv4(host) {
        return Ok(Ipv4Addr::from(a));
    }
    let _ = timeout_ms; // `getaddrinfo` não aceita prazo
    (host, 0)
        .to_socket_addrs()
        .map_err(|_| format!("não foi possível resolver '{host}'"))?
        .find_map(|a| match a.ip() {
            IpAddr::V4(v) => Some(v),
            IpAddr::V6(_) => None,
        })
        .ok_or_else(|| format!("'{host}' não tem endereço IPv4"))
}

impl StdNet {
    fn add(&mut self, s: Sock) -> u32 {
        self.next += 1;
        self.socks.insert(self.next, s);
        self.next
    }
}

impl Net for StdNet {
    fn link(&mut self) -> Result<Link, String> {
        // A Linux Edition usa a rede do hospedeiro: só dá para dizer que existe.
        Ok(Link { up: true, address: String::new(), gateway: String::new(), dns: String::new(), mac: String::new() })
    }

    fn resolve(&mut self, name: &str, t: u32) -> Result<String, String> {
        v4(name, t).map(|a| a.to_string())
    }

    fn ping(&mut self, host: &str, t: u32) -> Result<u32, String> {
        // ICMP exige privilégio; o eco do hospedeiro é medido por uma conexão TCP ao
        // porto 7 → qualquer resposta (inclusive recusa) prova que o destino responde.
        let ip = v4(host, t)?;
        let start = Instant::now();
        match TcpStream::connect_timeout(&SocketAddr::V4(SocketAddrV4::new(ip, 7)), dur(t).unwrap()) {
            Ok(_) => {}
            Err(e) if e.kind() == ErrorKind::ConnectionRefused => {}
            Err(e) => return Err(msg(&e)),
        }
        Ok(start.elapsed().as_millis() as u32)
    }

    fn tcp_connect(&mut self, host: &str, port: u16, t: u32) -> Result<u32, String> {
        let ip = v4(host, t)?;
        let s = TcpStream::connect_timeout(&SocketAddr::V4(SocketAddrV4::new(ip, port)), dur(t).unwrap())
            .map_err(|e| msg(&e))?;
        let _ = s.set_nodelay(true);
        Ok(self.add(Sock::Tcp(s)))
    }

    fn tcp_listen(&mut self, port: u16) -> Result<u32, String> {
        let l = TcpListener::bind((Ipv4Addr::UNSPECIFIED, port)).map_err(|e| msg(&e))?;
        l.set_nonblocking(true).map_err(|e| msg(&e))?;
        Ok(self.add(Sock::Listener(l)))
    }

    fn tcp_accept(&mut self, id: u32, t: u32) -> Result<u32, String> {
        let Some(Sock::Listener(l)) = self.socks.get(&id) else {
            return Err("não é um socket de escuta".to_string());
        };
        let end = Instant::now() + Duration::from_millis(u64::from(t));
        loop {
            match l.accept() {
                Ok((s, _)) => {
                    s.set_nonblocking(false).map_err(|e| msg(&e))?;
                    let _ = s.set_nodelay(true);
                    return Ok(self.add(Sock::Tcp(s)));
                }
                Err(e) if e.kind() == ErrorKind::WouldBlock => {
                    if Instant::now() >= end {
                        return Err(TIMEOUT.to_string());
                    }
                    std::thread::sleep(Duration::from_millis(2));
                }
                Err(e) => return Err(msg(&e)),
            }
        }
    }

    fn tcp_send(&mut self, id: u32, data: &[u8]) -> Result<u32, String> {
        let Some(Sock::Tcp(s)) = self.socks.get_mut(&id) else {
            return Err("não é um socket TCP conectado".to_string());
        };
        let data = &data[..data.len().min(MAX_IO)];
        s.set_write_timeout(dur(30_000)).map_err(|e| msg(&e))?;
        s.write_all(data).map_err(|e| msg(&e))?;
        Ok(data.len() as u32)
    }

    fn tcp_recv(&mut self, id: u32, max: u32, t: u32) -> Result<Vec<u8>, String> {
        let Some(Sock::Tcp(s)) = self.socks.get_mut(&id) else {
            return Err("não é um socket TCP conectado".to_string());
        };
        s.set_read_timeout(dur(t)).map_err(|e| msg(&e))?;
        let mut buf = vec![0u8; (max as usize).clamp(1, MAX_IO)];
        let n = s.read(&mut buf).map_err(|e| msg(&e))?;
        buf.truncate(n);
        Ok(buf)
    }

    fn udp_bind(&mut self, port: u16) -> Result<u32, String> {
        let u = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, port)).map_err(|e| msg(&e))?;
        Ok(self.add(Sock::Udp(u)))
    }

    fn udp_send_to(&mut self, id: u32, host: &str, port: u16, data: &[u8]) -> Result<u32, String> {
        let ip = v4(host, 0)?;
        let Some(Sock::Udp(u)) = self.socks.get(&id) else {
            return Err("não é um socket UDP".to_string());
        };
        let data = &data[..data.len().min(MAX_IO)];
        u.send_to(data, (ip, port)).map_err(|e| msg(&e))?;
        Ok(data.len() as u32)
    }

    fn udp_recv_from(&mut self, id: u32, max: u32, t: u32) -> Result<Datagram, String> {
        let Some(Sock::Udp(u)) = self.socks.get(&id) else {
            return Err("não é um socket UDP".to_string());
        };
        u.set_read_timeout(dur(t)).map_err(|e| msg(&e))?;
        let mut buf = vec![0u8; MAX_IO];
        let (n, from) = u.recv_from(&mut buf).map_err(|e| msg(&e))?;
        buf.truncate(n.min(max as usize));
        Ok(Datagram { from: from.ip().to_string(), port: from.port(), data: buf })
    }

    fn close(&mut self, id: u32) {
        self.socks.remove(&id);
    }

    /// `roots.bin` de `SORA_ROOTS_BIN`, ou `/etc/ssl/sora-roots.bin` (gerado pelo xtask).
    fn trust_roots(&mut self) -> Result<Vec<u8>, String> {
        let path = std::env::var("SORA_ROOTS_BIN").unwrap_or_else(|_| "/etc/ssl/sora-roots.bin".to_string());
        std::fs::read(&path).map_err(|e| format!("sem raízes de confiança ({path}: {e})"))
    }
}

impl AppState {
    fn net_call<T>(&mut self, f: impl FnOnce(&mut StdNet) -> Result<T, String>) -> wasmtime::Result<Result<T, String>> {
        self.require(Capability::Net, IFACE)?;
        Ok(f(&mut self.net))
    }
}

impl wit::Host for AppState {
    fn link(&mut self) -> wasmtime::Result<Result<wit::LinkInfo, String>> {
        self.net_call(|n| {
            n.link().map(|l| wit::LinkInfo { up: l.up, address: l.address, gateway: l.gateway, dns: l.dns, mac: l.mac })
        })
    }
    fn resolve(&mut self, name: String, t: u32) -> wasmtime::Result<Result<String, String>> {
        self.net_call(|n| n.resolve(&name, t))
    }
    fn ping(&mut self, host: String, t: u32) -> wasmtime::Result<Result<u32, String>> {
        self.net_call(|n| n.ping(&host, t))
    }
    fn tcp_connect(&mut self, host: String, port: u16, t: u32) -> wasmtime::Result<Result<u32, String>> {
        self.net_call(|n| n.tcp_connect(&host, port, t))
    }
    fn tcp_listen(&mut self, port: u16) -> wasmtime::Result<Result<u32, String>> {
        self.net_call(|n| n.tcp_listen(port))
    }
    fn tcp_accept(&mut self, l: u32, t: u32) -> wasmtime::Result<Result<u32, String>> {
        self.net_call(|n| n.tcp_accept(l, t))
    }
    fn tcp_send(&mut self, s: u32, data: Vec<u8>) -> wasmtime::Result<Result<u32, String>> {
        self.net_call(|n| n.tcp_send(s, &data))
    }
    fn tcp_recv(&mut self, s: u32, max: u32, t: u32) -> wasmtime::Result<Result<Vec<u8>, String>> {
        self.net_call(|n| n.tcp_recv(s, max, t))
    }
    fn udp_bind(&mut self, port: u16) -> wasmtime::Result<Result<u32, String>> {
        self.net_call(|n| n.udp_bind(port))
    }
    fn udp_send_to(&mut self, s: u32, host: String, port: u16, data: Vec<u8>) -> wasmtime::Result<Result<u32, String>> {
        self.net_call(|n| n.udp_send_to(s, &host, port, &data))
    }
    fn udp_recv_from(&mut self, s: u32, max: u32, t: u32) -> wasmtime::Result<Result<wit::Datagram, String>> {
        self.net_call(|n| {
            n.udp_recv_from(s, max, t).map(|d| wit::Datagram { source: d.from, port: d.port, data: d.data })
        })
    }
    fn close(&mut self, s: u32) -> wasmtime::Result<()> {
        self.require(Capability::Net, IFACE)?;
        self.net.close(s);
        Ok(())
    }
    fn trust_roots(&mut self) -> wasmtime::Result<Result<Vec<u8>, String>> {
        self.net_call(|n| n.trust_roots())
    }
}
