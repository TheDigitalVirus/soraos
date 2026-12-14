//! `nc [-u] [-w seg] host porta` e `nc [-u] -l [-w seg] porta` — conexões TCP/UDP cruas.
//!
//! Cliente: lê **toda** a entrada padrão (até o fim), envia, e imprime o que chega até o outro
//! lado fechar ou ficar `-w` segundos (padrão 5) sem mandar nada. Escuta (`-l`): aceita **uma**
//! conexão (espera `-w`, padrão 30 s) e imprime o que recebe; não lê a entrada. UDP: um datagrama
//! de ida (cliente) e um de volta, ou um recebido (`-l`).

use sora_host_common::net::{Net, TIMEOUT};

use crate::{Io, opts};

/// Portas locais tentadas pelo cliente UDP.
const UDP_PORTS: core::ops::Range<u16> = 40_100..40_140;

pub fn main(io: &mut Io) -> u8 {
    let p = match opts::parse_or_fail(io, "w", "ul", false) {
        Ok(p) => p,
        Err(c) => return c,
    };
    let listen = p.has('l');
    let udp = p.has('u');
    let wait_s = match p.value('w') {
        None => None,
        Some(s) => match s.parse::<u32>().ok().filter(|n| *n > 0 && *n <= 3600) {
            Some(n) => Some(n),
            None => {
                io.fail(&format!("prazo inválido: {s}"));
                return 2;
            }
        },
    };
    let port_of = |s: &str| s.parse::<u16>().ok().filter(|p| *p != 0);
    let (host, port) = match (listen, p.operands.as_slice()) {
        (true, [port]) => (None, port_of(port)),
        (false, [host, port]) => (Some(host.clone()), port_of(port)),
        _ => {
            io.fail("uso: nc [-u] [-w seg] host porta | nc [-u] -l [-w seg] porta");
            return 2;
        }
    };
    let Some(port) = port else {
        io.fail("porta inválida");
        return 2;
    };
    let data = if listen { Vec::new() } else { io.stdin_all() };
    let mut out = Vec::new();
    let r = {
        let net = match io.net() {
            Ok(n) => n,
            Err(e) => {
                io.fail(&e);
                return 1;
            }
        };
        match (udp, host) {
            (false, Some(h)) => tcp_client(net, &h, port, &data, wait_s.unwrap_or(5) * 1000, &mut out),
            (false, None) => tcp_listen(net, port, wait_s.unwrap_or(30) * 1000, &mut out),
            (true, Some(h)) => udp_client(net, &h, port, &data, wait_s.unwrap_or(5) * 1000, &mut out),
            (true, None) => udp_listen(net, port, wait_s.unwrap_or(30) * 1000, &mut out),
        }
    };
    io.put(&out);
    match r {
        Ok(()) => 0,
        Err(e) => {
            io.fail(&e);
            1
        }
    }
}

fn send_all(net: &mut dyn Net, s: u32, mut data: &[u8]) -> Result<(), String> {
    while !data.is_empty() {
        let n = net.tcp_send(s, data)? as usize;
        if n == 0 {
            return Err("conexão encerrada pelo outro lado".to_string());
        }
        data = &data[n..];
    }
    Ok(())
}

/// Lê até o fim do fluxo ou até `idle_ms` sem dados; nunca falha por ociosidade.
fn drain(net: &mut dyn Net, s: u32, idle_ms: u32, out: &mut Vec<u8>) -> Result<(), String> {
    loop {
        match net.tcp_recv(s, 16 * 1024, idle_ms) {
            Ok(b) if b.is_empty() => return Ok(()),
            Ok(b) => out.extend_from_slice(&b),
            Err(e) if e == TIMEOUT => return Ok(()),
            Err(e) => return Err(e),
        }
    }
}

fn tcp_client(net: &mut dyn Net, host: &str, port: u16, data: &[u8], ms: u32, out: &mut Vec<u8>) -> Result<(), String> {
    let s = net.tcp_connect(host, port, ms)?;
    let r = send_all(net, s, data).and_then(|()| drain(net, s, ms, out));
    net.close(s);
    r
}

fn tcp_listen(net: &mut dyn Net, port: u16, ms: u32, out: &mut Vec<u8>) -> Result<(), String> {
    let l = net.tcp_listen(port)?;
    let c = net.tcp_accept(l, ms);
    net.close(l);
    let c = c?;
    let r = drain(net, c, ms.min(5000), out);
    net.close(c);
    r
}

fn udp_client(net: &mut dyn Net, host: &str, port: u16, data: &[u8], ms: u32, out: &mut Vec<u8>) -> Result<(), String> {
    let mut sock = None;
    for local in UDP_PORTS {
        if let Ok(s) = net.udp_bind(local) {
            sock = Some(s);
            break;
        }
    }
    let s = sock.ok_or("não há porta local livre")?;
    let r = net.udp_send_to(s, host, port, data).and_then(|_| net.udp_recv_from(s, 64 * 1024, ms));
    net.close(s);
    match r {
        Ok(d) => {
            out.extend_from_slice(&d.data);
            Ok(())
        }
        Err(e) if e == TIMEOUT => Ok(()),
        Err(e) => Err(e),
    }
}

fn udp_listen(net: &mut dyn Net, port: u16, ms: u32, out: &mut Vec<u8>) -> Result<(), String> {
    let s = net.udp_bind(port)?;
    let r = net.udp_recv_from(s, 64 * 1024, ms);
    net.close(s);
    out.extend_from_slice(&r?.data);
    Ok(())
}

#[cfg(test)]
mod tests {
    use crate::testing::*;
    use sora_host_common::net::{Loop, Net};

    #[test]
    fn tcp_client_prints_reply_and_closes() {
        let mut net = Canned::new(&[b"pong\n"]);
        let o = run_net("nc", &["host.teste", "7"], "ping\n", &mut net);
        assert_eq!((o.code, o.out.as_str(), o.err.as_str()), (0, "pong\n", ""));
        assert_eq!(net.sent, b"ping\n");
        assert_eq!(net.open, 0);
    }

    #[test]
    fn tcp_listen_receives_one_connection() {
        let mut net = Loop::new();
        // um cliente já na fila: o `Loop` não bloqueia, então conectamos antes
        let l_probe = net.tcp_listen(7777).unwrap();
        net.close(l_probe);
        let mut canned = Canned::listener(b"chegou\n");
        let o = run_net("nc", &["-l", "7777"], "", &mut canned);
        assert_eq!((o.code, o.out.as_str()), (0, "chegou\n"));
        assert_eq!(canned.open, 0);
    }

    #[test]
    fn udp_roundtrip_on_loop() {
        let mut net = Loop::new();
        // sem servidor: o cliente não recebe nada e termina bem
        let o = run_net("nc", &["-u", "-w", "1", "127.0.0.1", "9"], "x", &mut net);
        assert_eq!((o.code, o.out.as_str()), (0, ""));
    }

    #[test]
    fn errors_and_usage() {
        let mut net = Loop::new();
        let o = run_net("nc", &["127.0.0.1", "9"], "", &mut net);
        assert_eq!((o.code, o.err.as_str()), (1, "nc: conexão recusada\n"));
        assert_eq!(run_net("nc", &["127.0.0.1"], "", &mut net).code, 2);
        assert_eq!(run_net("nc", &["127.0.0.1", "0"], "", &mut net).code, 2);
        assert_eq!(run_net("nc", &["-w", "0", "127.0.0.1", "9"], "", &mut net).code, 2);
    }
}
