//! Pilha de rede do Core: smoltcp sobre virtio-net (fase C5).
//!
//! - Tarefa `netd` dorme até a próxima IRQ do virtio-net ou até o prazo que o
//!   smoltcp pedir (`poll_delay`), limitado a `NETD_MAX_SLEEP` ticks.
//! - DHCPv4 configura endereço, rota padrão e servidores DNS.
//! - API síncrona simples para o kernel: `tcp_exchange`, `resolve`.
//!   Sockets para apps: `sock` (U4b, ADR-032), sobre a syscall `net`.
//!
//! Lock: `STACK` envolve interface + sockets + dispositivo. Ninguém segura o
//! lock enquanto dorme: as funções bloqueantes travam, verificam e soltam a
//! cada tick.

pub mod device;
pub mod sock;

use alloc::vec;
use alloc::vec::Vec;
use core::net::Ipv4Addr;
use core::sync::atomic::{AtomicU16, Ordering};

use smoltcp::iface::{Config, Interface, SocketHandle, SocketSet};
use smoltcp::socket::{dhcpv4, dns, tcp};
use smoltcp::time::Instant;
use smoltcp::wire::{DnsQueryType, EthernetAddress, HardwareAddress, IpAddress, IpCidr, Ipv4Cidr};
use spin::Mutex;

use self::device::VirtioNetDevice;
use crate::arch::apic;
use crate::{kprintln, sched};

pub struct Stack {
    iface: Interface,
    sockets: SocketSet<'static>,
    dev: VirtioNetDevice,
    dhcp: SocketHandle,
    config: Option<Ipv4Config>,
    mac: [u8; 6],
    /// Sockets TCP fechados por apps, esperando o fim da conexão (U4b): `(socket, prazo em ticks)`.
    zombies: Vec<(SocketHandle, u64)>,
}

impl Stack {
    /// Remove os sockets TCP fechados que já terminaram (ou estouraram o prazo).
    fn reap_zombies(&mut self) {
        if self.zombies.is_empty() {
            return;
        }
        let ticks = apic::ticks();
        let mut keep = Vec::new();
        for (h, deadline) in core::mem::take(&mut self.zombies) {
            let sock = self.sockets.get_mut::<tcp::Socket>(h);
            let done = matches!(sock.state(), tcp::State::Closed | tcp::State::TimeWait);
            if done || ticks >= deadline {
                sock.abort();
                self.sockets.remove(h);
            } else {
                keep.push((h, deadline));
            }
        }
        self.zombies = keep;
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Ipv4Config {
    pub address: Ipv4Cidr,
    pub router: Option<Ipv4Addr>,
    pub dns: Option<Ipv4Addr>,
}

static STACK: Mutex<Option<Stack>> = Mutex::new(None);
/// Maior intervalo entre dois `poll` da `netd`, mesmo sem tráfego (0,5 s).
const NETD_MAX_SLEEP: u64 = 50;
static NEXT_PORT: AtomicU16 = AtomicU16::new(49152);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    NoDevice,
    NotConfigured,
    Timeout,
    ConnectionRefused,
    Dns,
}

fn now() -> Instant {
    Instant::from_millis((apic::ticks() * apic::TICK_MS) as i64)
}

fn ephemeral_port() -> u16 {
    let p = NEXT_PORT.fetch_add(1, Ordering::Relaxed);
    if p == u16::MAX {
        NEXT_PORT.store(49152, Ordering::Relaxed);
    }
    p
}

/// Assume o dispositivo virtio-net e cria a interface. Inicia a tarefa `netd`.
pub fn init() -> Result<[u8; 6], Error> {
    let net = crate::drivers::virtio::NET
        .lock()
        .take()
        .ok_or(Error::NoDevice)?;
    let mut dev = VirtioNetDevice::new(net);
    let mac = dev.mac();

    let config = Config::new(HardwareAddress::Ethernet(EthernetAddress(mac)));
    let iface = Interface::new(config, &mut dev, now());
    let mut sockets = SocketSet::new(vec![]);
    let dhcp = sockets.add(dhcpv4::Socket::new());

    *STACK.lock() = Some(Stack {
        iface,
        sockets,
        dev,
        dhcp,
        config: None,
        mac,
        zombies: Vec::new(),
    });
    sched::spawn("netd", netd).map_err(|_| Error::NoDevice)?;
    Ok(mac)
}

fn netd() {
    let irq = crate::drivers::virtio::net_irq();
    loop {
        let delay = poll();
        crate::drivers::virtio::irq::wait(irq, delay);
    }
}

/// Processa pacotes e eventos de DHCP. Chamado pela `netd` (e pelas funções
/// bloqueantes, para acelerar respostas). Retorna em quantos ticks o smoltcp
/// precisa de um novo `poll` (no máximo `NETD_MAX_SLEEP`).
pub fn poll() -> u64 {
    let mut guard = STACK.lock();
    let Some(s) = guard.as_mut() else {
        return NETD_MAX_SLEEP;
    };
    let t = now();
    s.iface.poll(t, &mut s.dev, &mut s.sockets);
    s.reap_zombies();
    let delay = s
        .iface
        .poll_delay(t, &s.sockets)
        .map_or(NETD_MAX_SLEEP, |d| d.total_millis().div_ceil(apic::TICK_MS))
        .clamp(1, NETD_MAX_SLEEP);

    let event = s.sockets.get_mut::<dhcpv4::Socket>(s.dhcp).poll();
    match event {
        Some(dhcpv4::Event::Configured(cfg)) => {
            s.iface.update_ip_addrs(|addrs| {
                addrs.clear();
                let _ = addrs.push(IpCidr::Ipv4(cfg.address));
            });
            if let Some(router) = cfg.router {
                let _ = s.iface.routes_mut().add_default_ipv4_route(router);
            } else {
                s.iface.routes_mut().remove_default_ipv4_route();
            }
            let new = Ipv4Config {
                address: cfg.address,
                router: cfg.router,
                dns: cfg.dns_servers.first().copied(),
            };
            kprintln!(
                "[net] DHCP: {} via {:?}, DNS {:?}",
                new.address,
                new.router,
                new.dns
            );
            s.config = Some(new);
        }
        Some(dhcpv4::Event::Deconfigured) => {
            kprintln!("[net] DHCP: configuração perdida");
            s.iface.update_ip_addrs(|addrs| addrs.clear());
            s.iface.routes_mut().remove_default_ipv4_route();
            s.config = None;
        }
        None => {}
    }
    delay
}

pub fn config() -> Option<Ipv4Config> {
    STACK.lock().as_ref().and_then(|s| s.config)
}

/// Espera o DHCP configurar a interface (até `timeout_ticks`).
pub fn wait_configured(timeout_ticks: u64) -> Option<Ipv4Config> {
    for _ in 0..timeout_ticks {
        if let Some(c) = config() {
            return Some(c);
        }
        sched::sleep_ticks(1);
    }
    config()
}

/// Repete `step` a cada tick (com o lock da pilha) até ele devolver algo.
fn wait<T>(timeout_ticks: u64, mut step: impl FnMut(&mut Stack) -> Option<T>) -> Option<T> {
    for _ in 0..timeout_ticks {
        poll();
        if let Some(v) = STACK.lock().as_mut().and_then(&mut step) {
            return Some(v);
        }
        sched::sleep_ticks(1);
    }
    None
}

/// Conecta por TCP, envia `payload` e lê até `expect_len` bytes de resposta.
pub fn tcp_exchange(
    addr: Ipv4Addr,
    port: u16,
    payload: &[u8],
    expect_len: usize,
    timeout_ticks: u64,
) -> Result<Vec<u8>, Error> {
    let handle = {
        let mut guard = STACK.lock();
        let s = guard.as_mut().ok_or(Error::NoDevice)?;
        if s.config.is_none() {
            return Err(Error::NotConfigured);
        }
        let socket = tcp::Socket::new(
            tcp::SocketBuffer::new(vec![0; 8192]),
            tcp::SocketBuffer::new(vec![0; 8192]),
        );
        let handle = s.sockets.add(socket);
        let cx = s.iface.context();
        s.sockets
            .get_mut::<tcp::Socket>(handle)
            .connect(cx, (IpAddress::Ipv4(addr), port), ephemeral_port())
            .map_err(|_| Error::ConnectionRefused)?;
        handle
    };

    let mut sent = false;
    let mut received = Vec::new();
    let result = wait(timeout_ticks, |s| {
        let sock = s.sockets.get_mut::<tcp::Socket>(handle);
        if !sock.is_active() {
            return Some(Err(Error::ConnectionRefused));
        }
        if !sent && sock.may_send() {
            match sock.send_slice(payload) {
                Ok(n) if n == payload.len() => sent = true,
                Ok(_) | Err(_) => return Some(Err(Error::ConnectionRefused)),
            }
        }
        if sock.can_recv() {
            let mut buf = [0u8; 1024];
            if let Ok(n) = sock.recv_slice(&mut buf) {
                received.extend_from_slice(&buf[..n]);
            }
        }
        (received.len() >= expect_len).then(|| Ok(core::mem::take(&mut received)))
    })
    .unwrap_or(Err(Error::Timeout));

    // Fecha e remove o socket (o FIN sai no próximo poll da netd).
    if let Some(s) = STACK.lock().as_mut() {
        s.sockets.get_mut::<tcp::Socket>(handle).abort();
        s.sockets.remove(handle);
    }
    result
}

/// Resolve um nome (registro A) usando o DNS do DHCP.
pub fn resolve(name: &str, timeout_ticks: u64) -> Result<Ipv4Addr, Error> {
    let (handle, query) = {
        let mut guard = STACK.lock();
        let s = guard.as_mut().ok_or(Error::NoDevice)?;
        let server = s.config.and_then(|c| c.dns).ok_or(Error::NotConfigured)?;
        let socket = dns::Socket::new(&[IpAddress::Ipv4(server)], vec![]);
        let handle = s.sockets.add(socket);
        let cx = s.iface.context();
        let query = s
            .sockets
            .get_mut::<dns::Socket>(handle)
            .start_query(cx, name, DnsQueryType::A)
            .map_err(|_| Error::Dns)?;
        (handle, query)
    };

    let result = wait(timeout_ticks, |s| {
        match s
            .sockets
            .get_mut::<dns::Socket>(handle)
            .get_query_result(query)
        {
            Ok(addrs) => Some(
                addrs
                    .iter()
                    .find_map(|a| match a {
                        IpAddress::Ipv4(v4) => Some(*v4),
                        #[allow(unreachable_patterns)]
                        _ => None,
                    })
                    .ok_or(Error::Dns),
            ),
            Err(dns::GetQueryResultError::Pending) => None,
            Err(_) => Some(Err(Error::Dns)),
        }
    })
    .unwrap_or(Err(Error::Timeout));

    if let Some(s) = STACK.lock().as_mut() {
        s.sockets.remove(handle);
    }
    result
}

/// Erro de [`http_get`] (mensagem para o usuário).
fn http_err(e: Error) -> alloc::string::String {
    match e {
        Error::NoDevice => "sem placa de rede".into(),
        Error::NotConfigured => "a rede ainda não tem endereço (DHCP)".into(),
        Error::Timeout => "o servidor não respondeu a tempo".into(),
        Error::ConnectionRefused => "conexão recusada ou interrompida".into(),
        Error::Dns => "o nome não foi encontrado (DNS)".into(),
    }
}

/// Baixa `url` (`http://`, C9b) inteiro, até `max` bytes de corpo.
///
/// Espera no máximo `timeout_ticks` no total e 10 s sem receber nada.
pub fn http_get(url: &str, max: u64, timeout_ticks: u64) -> Result<Vec<u8>, alloc::string::String> {
    use sora_host_common::http;

    let u = http::parse_url(url)?;
    let addr = match u.host.parse::<Ipv4Addr>() {
        Ok(a) => a,
        Err(_) => resolve(&u.host, 500).map_err(http_err)?,
    };
    let req = http::request(&u);
    let handle = {
        let mut guard = STACK.lock();
        let s = guard.as_mut().ok_or_else(|| http_err(Error::NoDevice))?;
        if s.config.is_none() {
            return Err(http_err(Error::NotConfigured));
        }
        let socket = tcp::Socket::new(
            tcp::SocketBuffer::new(vec![0; 64 * 1024]),
            tcp::SocketBuffer::new(vec![0; 4096]),
        );
        let handle = s.sockets.add(socket);
        let cx = s.iface.context();
        s.sockets
            .get_mut::<tcp::Socket>(handle)
            .connect(cx, (IpAddress::Ipv4(addr), u.port), ephemeral_port())
            .map_err(|_| http_err(Error::ConnectionRefused))?;
        handle
    };

    const IDLE_TICKS: u64 = 1000;
    let mut sent = 0usize;
    let mut established = false;
    let mut buf: Vec<u8> = Vec::new();
    let mut head: Option<http::Head> = None;
    let mut idle = 0u64;
    let mut tmp = vec![0u8; 16 * 1024];
    let mut result = Err(http_err(Error::Timeout));
    for _ in 0..timeout_ticks {
        poll();
        let step: Option<Result<(), alloc::string::String>> = (|| {
            let mut guard = STACK.lock();
            let s = guard.as_mut()?;
            let sock = s.sockets.get_mut::<tcp::Socket>(handle);
            established |= sock.may_send();
            if sent < req.len() && sock.may_send() {
                match sock.send_slice(&req[sent..]) {
                    Ok(n) => sent += n,
                    Err(_) => return Some(Err(http_err(Error::ConnectionRefused))),
                }
            }
            // No máximo 64 KiB por passo (o buffer de recepção): o limite de
            // tamanho é conferido logo abaixo.
            let mut got = false;
            while sock.can_recv() {
                match sock.recv_slice(&mut tmp) {
                    Ok(0) | Err(_) => break,
                    Ok(n) => {
                        buf.extend_from_slice(&tmp[..n]);
                        got = true;
                    }
                }
            }
            // O servidor terminou de mandar (FIN) e não há mais nada na fila.
            let closed = established && !sock.may_recv() && !sock.can_recv();
            if !sock.is_active() && !closed {
                return Some(Err(http_err(Error::ConnectionRefused)));
            }
            idle = if got { 0 } else { idle + 1 };
            if head.is_none() {
                match http::parse_head(&buf) {
                    Ok(Some(h)) => {
                        if let Err(e) = http::check_head(&h, max) {
                            return Some(Err(e));
                        }
                        head = Some(h);
                    }
                    Ok(None) if closed => {
                        return Some(Err("a conexão fechou antes da resposta".into()));
                    }
                    Ok(None) => {}
                    Err(e) => return Some(Err(e)),
                }
            }
            if let Some(h) = head {
                let body = (buf.len() - h.len) as u64;
                if body > max {
                    return Some(Err(alloc::format!(
                        "arquivo grande demais (limite {} MiB)",
                        max / (1024 * 1024)
                    )));
                }
                match http::body_done(&h, body, closed) {
                    Ok(true) => return Some(Ok(())),
                    Ok(false) => {}
                    Err(e) => return Some(Err(e)),
                }
            }
            if idle > IDLE_TICKS {
                return Some(Err(http_err(Error::Timeout)));
            }
            None
        })();
        match step {
            Some(r) => {
                result = r;
                break;
            }
            None => sched::sleep_ticks(1),
        }
    }

    if let Some(s) = STACK.lock().as_mut() {
        s.sockets.get_mut::<tcp::Socket>(handle).abort();
        s.sockets.remove(handle);
    }
    result?;
    let h = head.expect("cabeçalho lido");
    Ok(buf.split_off(h.len))
}
