//! Servidores de teste no host para os gates de rede e atualização (eco TCP/UDP, HTTP de arquivos).

use std::path::PathBuf;
use std::time::Duration;

/// Porta do servidor de eco TCP para o gate `NET tcp echo`. O kernel conecta
/// em 10.0.2.2:ECHO_PORT, que o QEMU (rede `user`) traduz para 127.0.0.1 do host.
/// Mantenha igual a `selftest::ECHO_PORT` no kernel.
pub(crate) const ECHO_PORT: u16 = 47123;
/// Porta do servidor HTTP de atualizações (C9b, gates `UPD net`/`UPD app`): o
/// kernel baixa de `http://10.0.2.2:UPDATE_PORT/`. Mantenha igual a
/// `selftest::UPDATE_PORT` no kernel.
pub(crate) const UPDATE_PORT: u16 = 47124;
/// Eco UDP no host (`selftest::UDP_ECHO_PORT`) e porta que o QEMU encaminha do host para o
/// guest (`selftest::SOCK_LISTEN_PORT`), usadas pelos gates `NET sock *` (U4b).
pub(crate) const UDP_ECHO_PORT: u16 = 47125;
pub(crate) const SOCK_LISTEN_PORT: u16 = 47126;

/// Sobe (uma vez por processo) um servidor de eco TCP em 127.0.0.1:ECHO_PORT.
pub(crate) fn start_echo_server() {
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::sync::Once;

    static STARTED: Once = Once::new();
    STARTED.call_once(|| match TcpListener::bind(("127.0.0.1", ECHO_PORT)) {
        Ok(listener) => {
            std::thread::spawn(move || {
                for mut conn in listener.incoming().flatten() {
                    std::thread::spawn(move || {
                        let mut buf = [0u8; 4096];
                        while let Ok(n) = conn.read(&mut buf) {
                            if n == 0 || conn.write_all(&buf[..n]).is_err() {
                                break;
                            }
                        }
                    });
                }
            });
        }
        Err(e) => eprintln!(
            "xtask: aviso: servidor de eco em 127.0.0.1:{ECHO_PORT} indisponível ({e}); \
             o gate NET tcp echo vai falhar"
        ),
    });
}

/// Sobe (uma vez por processo) um eco UDP em 127.0.0.1:UDP_ECHO_PORT.
pub(crate) fn start_udp_echo_server() {
    use std::net::UdpSocket;
    use std::sync::Once;

    static STARTED: Once = Once::new();
    STARTED.call_once(|| match UdpSocket::bind(("127.0.0.1", UDP_ECHO_PORT)) {
        Ok(sock) => {
            std::thread::spawn(move || {
                let mut buf = [0u8; 2048];
                while let Ok((n, from)) = sock.recv_from(&mut buf) {
                    let _ = sock.send_to(&buf[..n], from);
                }
            });
        }
        Err(e) => eprintln!(
            "xtask: aviso: eco UDP em 127.0.0.1:{UDP_ECHO_PORT} indisponível ({e}); \
             o gate NET sock udp vai falhar"
        ),
    });
}

/// Cliente de teste do gate `NET sock tcp` (servidor no guest): tenta conectar em
/// 127.0.0.1:SOCK_LISTEN_PORT (o QEMU encaminha para o guest) até trocar as mensagens, e repete
/// a cada 5 s para as próximas execuções do QEMU neste processo.
pub(crate) fn start_sock_client() {
    use std::io::{Read, Write};
    use std::net::TcpStream;
    use std::sync::Once;
    use std::time::Duration;

    static STARTED: Once = Once::new();
    STARTED.call_once(|| {
        std::thread::spawn(|| {
            loop {
                let mut done = false;
                if let Ok(mut c) = TcpStream::connect(("127.0.0.1", SOCK_LISTEN_PORT)) {
                    let _ = c.set_read_timeout(Some(Duration::from_secs(5)));
                    if c.write_all(b"SORAOS-CLIENT\n").is_ok() {
                        let mut buf = [0u8; 64];
                        done = matches!(c.read(&mut buf), Ok(n) if n > 0);
                    }
                }
                std::thread::sleep(Duration::from_millis(if done { 5000 } else { 250 }));
            }
        });
    });
}

/// Sobe (uma vez por processo) o servidor HTTP de atualizações em
/// 127.0.0.1:UPDATE_PORT, servindo os arquivos de `dir` (só nomes simples).
pub(crate) fn start_update_server(dir: PathBuf) {
    use std::net::TcpListener;
    use std::sync::Once;

    static STARTED: Once = Once::new();
    STARTED.call_once(|| match TcpListener::bind(("127.0.0.1", UPDATE_PORT)) {
        Ok(listener) => {
            std::thread::spawn(move || serve_dir(listener, dir));
        }
        Err(e) => eprintln!(
            "xtask: aviso: servidor de atualizações em 127.0.0.1:{UPDATE_PORT} indisponível ({e}); \
             os gates UPD net e UPD app vão falhar"
        ),
    });
}

/// Atende `GET /<nome>` com os arquivos de `dir` (HTTP/1.0); o resto é 404.
pub(crate) fn serve_dir(listener: std::net::TcpListener, dir: PathBuf) {
    for mut conn in listener.incoming().flatten() {
        let dir = dir.clone();
        std::thread::spawn(move || {
            let _ = conn.set_read_timeout(Some(Duration::from_secs(10)));
            answer(&mut conn, &dir);
        });
    }
}

/// Lê um `GET /<nome>` de `conn` e responde com o arquivo de `dir` (ou 404). Serve tanto o
/// servidor HTTP quanto os HTTPS da U5c (`crate::tls`).
pub fn answer(conn: &mut (impl std::io::Read + std::io::Write), dir: &std::path::Path) {
    let mut req = Vec::new();
    let mut buf = [0u8; 1024];
    while !req.windows(4).any(|w| w == b"\r\n\r\n") && req.len() < 16 * 1024 {
        match conn.read(&mut buf) {
            Ok(0) | Err(_) => return,
            Ok(n) => req.extend_from_slice(&buf[..n]),
        }
    }
    let text = String::from_utf8_lossy(&req);
    let path = text
        .lines()
        .next()
        .and_then(|l| l.strip_prefix("GET ").or_else(|| l.strip_prefix("HEAD ")))
        .and_then(|l| l.split(' ').next())
        .unwrap_or("");
    let name = path.trim_start_matches('/');
    let safe = !name.is_empty()
        && !name.starts_with('.')
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'-' || b == b'_');
    let body = if safe {
        std::fs::read(dir.join(name)).ok()
    } else {
        None
    };
    let head_only = text.starts_with("HEAD ");
    let _ = match body {
        Some(b) if head_only => conn.write_all(
            format!("HTTP/1.0 200 OK\r\nContent-Type: application/octet-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", b.len()).as_bytes(),
        ),
        Some(b) => conn
            .write_all(
                format!(
                    "HTTP/1.0 200 OK\r\nContent-Type: application/octet-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    b.len()
                )
                .as_bytes(),
            )
            .and_then(|()| conn.write_all(&b)),
        None => conn.write_all(
            b"HTTP/1.0 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
        ),
    };
    let _ = conn.flush();
}

#[cfg(test)]
mod tests {
    use std::io::{Read, Write};

    use sora_host_common::http;

    /// O servidor dos gates responde como o kernel espera (C9b).
    #[test]
    fn update_server() {
        let dir = std::env::temp_dir().join(format!("sora-updsrv-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("gen3.img"), vec![7u8; 100_000]).unwrap();
        let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        let d = dir.clone();
        std::thread::spawn(move || super::serve_dir(listener, d));
        let get = |path: &str| {
            let u = http::parse_url(&format!("http://127.0.0.1:{port}{path}")).unwrap();
            let mut c = std::net::TcpStream::connect(("127.0.0.1", port)).unwrap();
            c.write_all(&http::request(&u)).unwrap();
            let mut resp = Vec::new();
            c.read_to_end(&mut resp).unwrap();
            let h = http::parse_head(&resp).unwrap().unwrap();
            (h, resp[h.len..].to_vec())
        };
        let (h, body) = get("/gen3.img");
        assert!(http::check_head(&h, 1 << 20).is_ok());
        assert_eq!(http::body_done(&h, body.len() as u64, true), Ok(true));
        assert_eq!(body, vec![7u8; 100_000]);
        for bad in ["/nada.img", "/../Cargo.toml", "/.oculto", "/"] {
            let (h, _) = get(bad);
            assert_eq!(h.status, 404, "{bad}");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }
}
