//! Pilha de rede do Core: smoltcp sobre virtio-net (fase C5).
//!
//! - Tarefa `netd` dorme até a próxima IRQ do virtio-net ou até o prazo que o
//!   smoltcp pedir (`poll_delay`), limitado a `NETD_MAX_SLEEP` ticks.
//! - DHCPv4 configura endereço, rota padrão e servidores DNS.
//! - API síncrona simples para o kernel: `tcp_exchange`, `resolve`.
//!   Sockets para apps entram com `wasi:sockets` (A1+).
//!
//! Lock: `STACK` envolve interface + sockets + dispositivo. Ninguém segura o
//! lock enquanto dorme: as funções bloqueantes travam, verificam e soltam a
//! cada tick.

mod device;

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
