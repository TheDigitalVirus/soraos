//! `ifconfig` — mostra o estado da interface de rede (somente leitura).

use crate::Io;

pub fn main(io: &mut Io) -> u8 {
    let link = io.net().and_then(|n| n.link());
    match link {
        Ok(l) => {
            if !l.up {
                io.puts("rede: inativa (sem endereço; esperando o DHCP)\n");
            } else if l.address.is_empty() {
                io.puts("rede: ativa (usa a rede do sistema hospedeiro)\n");
            } else {
                io.puts("rede: ativa\n");
            }
            for (rotulo, valor) in [("endereço", &l.address), ("rota padrão", &l.gateway), ("dns", &l.dns), ("mac", &l.mac)] {
                if !valor.is_empty() {
                    io.puts(&format!("{rotulo}: {valor}\n"));
                }
            }
            0
        }
        Err(e) => {
            io.fail(&e);
            1
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::testing::*;
    use sora_host_common::net::Loop;

    #[test]
    fn loopback_link() {
        let o = run_net("ifconfig", &[], "", &mut Loop::new());
        assert_eq!(o.code, 0, "{}", o.err);
        assert_eq!(o.out, "rede: ativa\nendereço: 127.0.0.1/8\nmac: 00:00:00:00:00:00\n");
    }

    #[test]
    fn without_net() {
        let o = run_with("ifconfig", &[], "", &[]);
        assert_eq!((o.code, o.err.as_str()), (1, "ifconfig: rede indisponível neste sistema\n"));
    }
}
