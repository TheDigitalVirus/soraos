//! `host nome...` — resolve nomes para endereços IPv4 (um endereço literal é só confirmado).

use sora_host_common::net::parse_ipv4;

use crate::Io;

const TIMEOUT_MS: u32 = 5000;

pub fn main(io: &mut Io) -> u8 {
    let names = io.rest();
    if names.is_empty() {
        io.fail("uso: host nome...");
        return 2;
    }
    let mut code = 0;
    for name in names {
        if parse_ipv4(&name).is_some() {
            io.puts(&format!("{name} é um endereço IPv4\n"));
            continue;
        }
        match io.net().and_then(|n| n.resolve(&name, TIMEOUT_MS)) {
            Ok(ip) => io.puts(&format!("{name} tem o endereço {ip}\n")),
            Err(e) => {
                io.fail(&e);
                code = 1;
            }
        }
    }
    code
}

#[cfg(test)]
mod tests {
    use crate::testing::*;
    use sora_host_common::net::Loop;

    #[test]
    fn resolves() {
        let o = run_net("host", &["localhost", "10.1.2.3", "nao.existe"], "", &mut Loop::new());
        assert_eq!(o.out, "localhost tem o endereço 127.0.0.1\n10.1.2.3 é um endereço IPv4\n");
        assert_eq!(o.err, "host: não foi possível resolver 'nao.existe'\n");
        assert_eq!(o.code, 1);
        assert_eq!(run_net("host", &[], "", &mut Loop::new()).code, 2);
    }
}
