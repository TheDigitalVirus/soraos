//! Sockets para apps (U4b, ADR-032): a tabela de sockets de cada processo sobre a pilha smoltcp.
//!
//! O runtime de ring 3 manda cada chamada de `sora:app/net` pela syscall `net` (formato em
//! `host_common::net::wire`); o kernel executa com [`KernelNet`], que implementa [`Net`].
//! As chamadas bloqueantes dormem em ticks sem segurar nenhum lock (`TABLE` e `STACK` só são
//! tomados por instantes, sempre nessa ordem).

use alloc::collections::BTreeMap;
use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec;
use alloc::vec::Vec;
use core::net::Ipv4Addr;
use core::sync::atomic::{AtomicU32, Ordering};

use smoltcp::phy::ChecksumCapabilities;
use smoltcp::socket::{icmp, tcp, udp};
use smoltcp::iface::SocketHandle;
use smoltcp::wire::{Icmpv4Packet, Icmpv4Repr, IpAddress, IpEndpoint, IpListenEndpoint};
use sora_host_common::net::{Datagram, Link, MAX_IO, Net, TIMEOUT, fmt_ipv4, parse_ipv4};
use spin::Mutex;

use super::{STACK, ephemeral_port, http_err, poll, Error};
use crate::arch::apic;
use crate::sched;

/// Conexões pendentes que um socket de escuta aguenta ao mesmo tempo.
const BACKLOG: usize = 4;
const TCP_RX: usize = 32 * 1024;
const TCP_TX: usize = 16 * 1024;
/// Quanto `tcp-send` espera por espaço no buffer.
const SEND_WAIT_MS: u32 = 30_000;
/// Quanto um TCP fechado fica esperando o encerramento da conexão.
const LINGER_TICKS: u64 = 1000;

#[derive(Clone)]
enum Kind {
    Listener { port: u16, socks: Vec<SocketHandle> },
    Tcp(SocketHandle),
    Udp { handle: SocketHandle, port: u16 },
}

/// Raízes de confiança do TLS dentro da sysimg (`/etc/ssl/roots.bin` na árvore dos apps).
const ROOTS_PATH: &str = "/sys/etc/ssl/roots.bin";

static TABLE: Mutex<BTreeMap<u32, (usize, Kind)>> = Mutex::new(BTreeMap::new());
static NEXT_ID: AtomicU32 = AtomicU32::new(1);
static NEXT_PING: AtomicU32 = AtomicU32::new(1);

fn ticks_of(ms: u32) -> u64 {
    u64::from(ms).div_ceil(apic::TICK_MS)
}

/// Tenta `f` já e depois a cada tick, até `timeout_ms`. Nunca segura locks ao dormir.
fn wait_for<T>(timeout_ms: u32, mut f: impl FnMut() -> Option<T>) -> Option<T> {
    let deadline = apic::ticks() + ticks_of(timeout_ms);
    loop {
        poll();
        if let Some(v) = f() {
            return Some(v);
        }
        if apic::ticks() >= deadline {
            return None;
        }
        sched::sleep_ticks(1);
    }
}

fn with_stack<T>(f: impl FnOnce(&mut super::Stack) -> T) -> Result<T, String> {
    let mut g = STACK.lock();
    let s = g.as_mut().ok_or_else(|| http_err(Error::NoDevice))?;
    Ok(f(s))
}

fn configured() -> Result<(), String> {
    with_stack(|s| s.config.is_some()).and_then(|ok| {
        if ok { Ok(()) } else { Err(http_err(Error::NotConfigured)) }
    })
}

fn target(host: &str, timeout_ms: u32) -> Result<Ipv4Addr, String> {
    if let Some(a) = parse_ipv4(host) {
        return Ok(Ipv4Addr::from(a));
    }
    configured()?;
    super::resolve(host, ticks_of(timeout_ms.max(1000))).map_err(|e| match e {
        Error::Dns => format!("não foi possível resolver '{host}'"),
        e => http_err(e),
    })
}

fn tcp_new() -> tcp::Socket<'static> {
    tcp::Socket::new(tcp::SocketBuffer::new(vec![0; TCP_RX]), tcp::SocketBuffer::new(vec![0; TCP_TX]))
}

fn insert(owner: usize, k: Kind) -> u32 {
    let id = NEXT_ID.fetch_add(1, Ordering::Relaxed);
    TABLE.lock().insert(id, (owner, k));
    id
}

fn port_taken(port: u16) -> bool {
    TABLE.lock().values().any(|(_, k)| match k {
        Kind::Listener { port: p, .. } | Kind::Udp { port: p, .. } => *p == port,
        Kind::Tcp(_) => false,
    })
}

/// Sockets de um processo: implementa [`Net`] sobre a pilha do kernel.
pub struct KernelNet {
    pub owner: usize,
}

impl KernelNet {
    fn get(&self, id: u32) -> Result<Kind, String> {
        match TABLE.lock().get(&id) {
            Some((o, k)) if *o == self.owner => Ok(k.clone()),
            _ => Err("socket inválido".to_string()),
        }
    }

    fn tcp(&self, id: u32) -> Result<SocketHandle, String> {
        match self.get(id)? {
            Kind::Tcp(h) => Ok(h),
            _ => Err("não é um socket TCP conectado".to_string()),
        }
    }

    fn udp(&self, id: u32) -> Result<SocketHandle, String> {
        match self.get(id)? {
            Kind::Udp { handle, .. } => Ok(handle),
            _ => Err("não é um socket UDP".to_string()),
        }
    }
}

/// Fecha todos os sockets de `owner` (o processo terminou).
pub fn close_all(owner: usize) {
    let ids: Vec<u32> = TABLE.lock().iter().filter(|(_, (o, _))| *o == owner).map(|(i, _)| *i).collect();
    let mut n = KernelNet { owner };
    for id in ids {
        n.close(id);
    }
}

/// Quantos sockets o processo tem abertos (diagnóstico e gates).
pub fn open_count(owner: usize) -> usize {
    TABLE.lock().values().filter(|(o, _)| *o == owner).count()
}

/// Executa um pedido da syscall `net` (formato em `host_common::net::wire`).
pub fn serve(owner: usize, req: &[u8]) -> Result<Vec<u8>, String> {
    sora_host_common::net::wire::serve(&mut KernelNet { owner }, req)
}

impl Net for KernelNet {
    fn link(&mut self) -> Result<Link, String> {
        with_stack(|s| {
            let mac = s.mac.map(|b| format!("{b:02x}")).join(":");
            match s.config {
                Some(c) => Link {
                    up: true,
                    address: c.address.to_string(),
                    gateway: c.router.map(|r| r.to_string()).unwrap_or_default(),
                    dns: c.dns.map(|d| d.to_string()).unwrap_or_default(),
                    mac,
                },
                None => Link { up: false, mac, ..Link::default() },
            }
        })
    }

    fn resolve(&mut self, name: &str, timeout_ms: u32) -> Result<String, String> {
        target(name, timeout_ms).map(|a| fmt_ipv4(a.octets()))
    }

    fn ping(&mut self, host: &str, timeout_ms: u32) -> Result<u32, String> {
        let ip = target(host, timeout_ms)?;
        configured()?;
        let ident = (NEXT_PING.fetch_add(1, Ordering::Relaxed) & 0xffff) as u16;
        let handle = with_stack(|s| {
            let sock = icmp::Socket::new(
                icmp::PacketBuffer::new(vec![icmp::PacketMetadata::EMPTY; 2], vec![0; 512]),
                icmp::PacketBuffer::new(vec![icmp::PacketMetadata::EMPTY; 2], vec![0; 512]),
            );
            let h = s.sockets.add(sock);
            let _ = s.sockets.get_mut::<icmp::Socket>(h).bind(icmp::Endpoint::Ident(ident));
            h
        })?;
        let repr = Icmpv4Repr::EchoRequest { ident, seq_no: 1, data: b"SORAOS-PING-0123456789" };
        let sent = with_stack(|s| {
            let sock = s.sockets.get_mut::<icmp::Socket>(handle);
            match sock.send(repr.buffer_len(), IpAddress::Ipv4(ip)) {
                Ok(buf) => {
                    repr.emit(&mut Icmpv4Packet::new_unchecked(buf), &ChecksumCapabilities::default());
                    true
                }
                Err(_) => false,
            }
        });
        let t0 = apic::ticks();
        let result = match sent {
            Ok(true) => wait_for(timeout_ms, || {
                with_stack(|s| {
                    let sock = s.sockets.get_mut::<icmp::Socket>(handle);
                    while let Ok((data, _)) = sock.recv() {
                        let ok = Icmpv4Packet::new_checked(data)
                            .ok()
                            .and_then(|p| Icmpv4Repr::parse(&p, &ChecksumCapabilities::default()).ok())
                            .is_some_and(|r| matches!(r, Icmpv4Repr::EchoReply { ident: i, .. } if i == ident));
                        if ok {
                            return Some(());
                        }
                    }
                    None
                })
                .ok()
                .flatten()
            })
            .map(|()| ((apic::ticks() - t0) * apic::TICK_MS) as u32)
            .ok_or_else(|| TIMEOUT.to_string()),
            _ => Err("não foi possível enviar o eco".to_string()),
        };
        let _ = with_stack(|s| s.sockets.remove(handle));
        result
    }

    fn tcp_connect(&mut self, host: &str, port: u16, timeout_ms: u32) -> Result<u32, String> {
        let ip = target(host, timeout_ms)?;
        configured()?;
        let handle = with_stack(|s| {
            let h = s.sockets.add(tcp_new());
            let cx = s.iface.context();
            let r = s
                .sockets
                .get_mut::<tcp::Socket>(h)
                .connect(cx, (IpAddress::Ipv4(ip), port), ephemeral_port());
            (h, r.is_ok())
        })?;
        let (h, started) = handle;
        if !started {
            let _ = with_stack(|s| s.sockets.remove(h));
            return Err("conexão recusada".to_string());
        }
        let r = wait_for(timeout_ms, || {
            with_stack(|s| match s.sockets.get::<tcp::Socket>(h).state() {
                tcp::State::Established | tcp::State::CloseWait => Some(Ok(())),
                tcp::State::Closed | tcp::State::TimeWait => Some(Err("conexão recusada".to_string())),
                _ => None,
            })
            .ok()
            .flatten()
        });
        match r {
            Some(Ok(())) => Ok(insert(self.owner, Kind::Tcp(h))),
            other => {
                let _ = with_stack(|s| {
                    s.sockets.get_mut::<tcp::Socket>(h).abort();
                    s.sockets.remove(h);
                });
                Err(other.map_or_else(|| TIMEOUT.to_string(), |e| e.unwrap_err()))
            }
        }
    }

    fn tcp_listen(&mut self, port: u16) -> Result<u32, String> {
        if port == 0 || port_taken(port) {
            return Err(format!("porta {port} indisponível"));
        }
        let socks = with_stack(|s| {
            (0..BACKLOG)
                .filter_map(|_| {
                    let h = s.sockets.add(tcp_new());
                    s.sockets.get_mut::<tcp::Socket>(h).listen(port).ok().map(|()| h)
                })
                .collect::<Vec<_>>()
        })?;
        if socks.is_empty() {
            return Err(format!("porta {port} indisponível"));
        }
        Ok(insert(self.owner, Kind::Listener { port, socks }))
    }

    fn tcp_accept(&mut self, id: u32, timeout_ms: u32) -> Result<u32, String> {
        let Kind::Listener { port, socks } = self.get(id)? else {
            return Err("não é um socket de escuta".to_string());
        };
        let found = wait_for(timeout_ms, || {
            with_stack(|s| {
                for (i, h) in socks.iter().enumerate() {
                    let sock = s.sockets.get::<tcp::Socket>(*h);
                    if matches!(sock.state(), tcp::State::Established | tcp::State::CloseWait) {
                        return Some(i);
                    }
                }
                None
            })
            .ok()
            .flatten()
        })
        .ok_or_else(|| TIMEOUT.to_string())?;
        let taken = socks[found];
        // repõe um socket de escuta no lugar do que virou conexão
        let fresh = with_stack(|s| {
            let h = s.sockets.add(tcp_new());
            s.sockets.get_mut::<tcp::Socket>(h).listen(port).ok().map(|()| h)
        })?;
        if let Some((_, Kind::Listener { socks, .. })) = TABLE.lock().get_mut(&id) {
            match fresh {
                Some(h) => socks[found] = h,
                None => {
                    socks.remove(found);
                }
            }
        }
        Ok(insert(self.owner, Kind::Tcp(taken)))
    }

    fn tcp_send(&mut self, id: u32, data: &[u8]) -> Result<u32, String> {
        let h = self.tcp(id)?;
        let data = &data[..data.len().min(MAX_IO)];
        if data.is_empty() {
            return Ok(0);
        }
        let r = wait_for(SEND_WAIT_MS, || {
            with_stack(|s| {
                let sock = s.sockets.get_mut::<tcp::Socket>(h);
                if !sock.may_send() {
                    return Some(Err("conexão encerrada pelo outro lado".to_string()));
                }
                if sock.can_send() {
                    return Some(sock.send_slice(data).map(|n| n as u32).map_err(|_| "conexão encerrada pelo outro lado".to_string()));
                }
                None
            })
            .ok()
            .flatten()
        });
        let r = r.unwrap_or_else(|| Err(TIMEOUT.to_string()));
        poll();
        r
    }

    fn tcp_recv(&mut self, id: u32, max: u32, timeout_ms: u32) -> Result<Vec<u8>, String> {
        let h = self.tcp(id)?;
        let max = (max as usize).clamp(1, MAX_IO);
        let r = wait_for(timeout_ms, || {
            with_stack(|s| {
                let sock = s.sockets.get_mut::<tcp::Socket>(h);
                if sock.can_recv() {
                    let mut buf = vec![0u8; max];
                    return match sock.recv_slice(&mut buf) {
                        Ok(n) => {
                            buf.truncate(n);
                            Some(Ok(buf))
                        }
                        Err(_) => Some(Ok(Vec::new())),
                    };
                }
                // sem dados e sem como chegar mais: o outro lado fechou (ou a conexão caiu)
                if !sock.may_recv() {
                    return Some(Ok(Vec::new()));
                }
                None
            })
            .ok()
            .flatten()
        });
        let r = r.unwrap_or_else(|| Err(TIMEOUT.to_string()));
        poll();
        r
    }

    fn udp_bind(&mut self, port: u16) -> Result<u32, String> {
        if port == 0 || port_taken(port) {
            return Err(format!("porta {port} indisponível"));
        }
        let handle = with_stack(|s| {
            let sock = udp::Socket::new(
                udp::PacketBuffer::new(vec![udp::PacketMetadata::EMPTY; 16], vec![0; 16 * 1024]),
                udp::PacketBuffer::new(vec![udp::PacketMetadata::EMPTY; 16], vec![0; 16 * 1024]),
            );
            let h = s.sockets.add(sock);
            let ok = s.sockets.get_mut::<udp::Socket>(h).bind(IpListenEndpoint { addr: None, port }).is_ok();
            (h, ok)
        })?;
        if !handle.1 {
            let _ = with_stack(|s| s.sockets.remove(handle.0));
            return Err(format!("porta {port} indisponível"));
        }
        Ok(insert(self.owner, Kind::Udp { handle: handle.0, port }))
    }

    fn udp_send_to(&mut self, id: u32, host: &str, port: u16, data: &[u8]) -> Result<u32, String> {
        let h = self.udp(id)?;
        let ip = target(host, 2000)?;
        let data = &data[..data.len().min(MAX_IO)];
        let ep = IpEndpoint::new(IpAddress::Ipv4(ip), port);
        let r = wait_for(2000, || {
            with_stack(|s| {
                let sock = s.sockets.get_mut::<udp::Socket>(h);
                match sock.send_slice(data, ep) {
                    Ok(()) => Some(Ok(data.len() as u32)),
                    Err(udp::SendError::BufferFull) => None,
                    Err(_) => Some(Err("não foi possível enviar o datagrama".to_string())),
                }
            })
            .ok()
            .flatten()
        });
        let r = r.unwrap_or_else(|| Err(TIMEOUT.to_string()));
        poll();
        r
    }

    fn udp_recv_from(&mut self, id: u32, max: u32, timeout_ms: u32) -> Result<Datagram, String> {
        let h = self.udp(id)?;
        let max = (max as usize).clamp(1, MAX_IO);
        wait_for(timeout_ms, || {
            with_stack(|s| {
                let sock = s.sockets.get_mut::<udp::Socket>(h);
                let mut buf = vec![0u8; MAX_IO];
                match sock.recv_slice(&mut buf) {
                    Ok((n, meta)) => {
                        buf.truncate(n.min(max));
                        let (from, port) = match meta.endpoint.addr {
                            IpAddress::Ipv4(a) => (a.to_string(), meta.endpoint.port),
                        };
                        Some(Datagram { from, port, data: buf })
                    }
                    Err(_) => None,
                }
            })
            .ok()
            .flatten()
        })
        .ok_or_else(|| TIMEOUT.to_string())
    }

    fn close(&mut self, id: u32) {
        let Some((o, kind)) = TABLE.lock().remove(&id) else { return };
        if o != self.owner {
            // não é dele: devolve
            TABLE.lock().insert(id, (o, kind));
            return;
        }
        let _ = with_stack(|s| match kind {
            Kind::Tcp(h) => {
                s.sockets.get_mut::<tcp::Socket>(h).close();
                s.zombies.push((h, apic::ticks() + LINGER_TICKS));
            }
            Kind::Listener { socks, .. } => {
                for h in socks {
                    s.sockets.get_mut::<tcp::Socket>(h).abort();
                    s.sockets.remove(h);
                }
            }
            Kind::Udp { handle, .. } => {
                s.sockets.get_mut::<udp::Socket>(handle).close();
                s.sockets.remove(handle);
            }
        });
        poll();
    }

    /// `/etc/ssl/roots.bin` da sysimg (assinada): raízes do TLS, geradas pelo xtask.
    fn trust_roots(&mut self) -> Result<Vec<u8>, String> {
        crate::fs::vfs::read(ROOTS_PATH).map_err(|_| "o sistema não tem /etc/ssl/roots.bin".to_string())
    }
}
