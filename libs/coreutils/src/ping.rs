//! `ping [-c n] [-W ms] host` — eco até o destino (ICMP no Core; na Linux Edition mede uma
//! conexão TCP). Sem `-c`, 4 tentativas. Saída 0 se alguma resposta veio, 1 se nenhuma.

use crate::{Io, opts};

pub fn main(io: &mut Io) -> u8 {
    let p = match opts::parse_or_fail(io, "cW", "", false) {
        Ok(p) => p,
        Err(c) => return c,
    };
    let num = |v: Option<&str>, default: u32, what: &str| -> Result<u32, String> {
        match v {
            None => Ok(default),
            Some(s) => s.parse::<u32>().ok().filter(|n| *n > 0).ok_or_else(|| format!("{what} inválido: {s}")),
        }
    };
    let (count, wait) = match (num(p.value('c'), 4, "contagem"), num(p.value('W'), 2000, "prazo")) {
        (Ok(c), Ok(w)) => (c.min(1000), w),
        (Err(e), _) | (_, Err(e)) => {
            io.fail(&e);
            return 2;
        }
    };
    let [host] = p.operands.as_slice() else {
        io.fail("uso: ping [-c n] [-W ms] host");
        return 2;
    };
    let ip = match io.net().and_then(|n| n.resolve(host, wait.max(5000))) {
        Ok(ip) => ip,
        Err(e) => {
            io.fail(&e);
            return 1;
        }
    };
    io.puts(&format!("PING {host} ({ip})\n"));
    let mut ok = 0u32;
    for seq in 1..=count {
        match io.net().and_then(|n| n.ping(&ip, wait)) {
            Ok(ms) => {
                ok += 1;
                io.puts(&format!("resposta de {ip}: seq={seq} tempo={ms} ms\n"));
            }
            Err(e) => io.puts(&format!("sem resposta de {ip}: seq={seq} ({e})\n")),
        }
    }
    let loss = (count - ok) * 100 / count;
    io.puts(&format!("--- {host}: {count} enviados, {ok} recebidos, {loss}% de perda\n"));
    u8::from(ok == 0)
}

#[cfg(test)]
mod tests {
    use crate::testing::*;
    use sora_host_common::net::Loop;

    #[test]
    fn loopback_and_unreachable() {
        let o = run_net("ping", &["-c", "2", "127.0.0.1"], "", &mut Loop::new());
        assert_eq!(o.code, 0);
        assert_eq!(
            o.out,
            "PING 127.0.0.1 (127.0.0.1)\nresposta de 127.0.0.1: seq=1 tempo=0 ms\nresposta de 127.0.0.1: seq=2 tempo=0 ms\n--- 127.0.0.1: 2 enviados, 2 recebidos, 0% de perda\n"
        );
        let o = run_net("ping", &["-c", "1", "9.9.9.9"], "", &mut Loop::new());
        assert_eq!(o.code, 1);
        assert!(o.out.contains("sem resposta de 9.9.9.9: seq=1 (tempo esgotado)"), "{}", o.out);
        assert!(o.out.ends_with("1 enviados, 0 recebidos, 100% de perda\n"));
        assert_eq!(run_net("ping", &["-c", "0", "x"], "", &mut Loop::new()).code, 2);
        assert_eq!(run_net("ping", &[], "", &mut Loop::new()).code, 2);
    }
}
