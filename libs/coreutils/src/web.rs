//! `curl` e `wget` sobre o cliente HTTP (U4c). Só `http://`.
//!
//! `curl [-sSiILf] [-o arquivo | -O] [-m seg] URL`: corpo na saída padrão; `-o`/`-O` gravam em
//! arquivo; `-I` só o cabeçalho; `-i` cabeçalho + corpo; `-L` segue redirecionamentos; `-f` falha
//! (saída 22) em HTTP ≥ 400. Saídas: 0 ok, 1 protocolo/URL não suportada, 2 uso, 6 nome não
//! resolvido, 7 sem conexão, 22 erro HTTP, 28 prazo, 56 resposta inválida.
//!
//! `wget [-q] [-O arquivo|-] [-T seg] URL`: segue redirecionamentos; salva em arquivo (nome do
//! caminho da URL, ou `index.html`). Saídas: 0 ok, 1 URL/uso, 4 rede, 8 erro HTTP.

use crate::http::{self, Error};
use crate::{Io, opts};

const REDIRECTS: u32 = 5;

fn timeout_of(io: &mut Io, v: Option<&str>, default_s: u32) -> Option<u32> {
    match v {
        None => Some(default_s * 1000),
        Some(s) => match s.parse::<u32>().ok().filter(|n| *n > 0 && *n <= 3600) {
            Some(n) => Some(n * 1000),
            None => {
                io.fail(&format!("prazo inválido: {s}"));
                None
            }
        },
    }
}

/// Nome de arquivo sugerido pela URL (último segmento do caminho).
fn file_name(url: &str) -> String {
    let rest = url.strip_prefix("https://").or_else(|| url.strip_prefix("http://")).unwrap_or(url);
    let path = rest.find('/').map_or("", |i| &rest[i..]);
    let path = path.split(['?', '#']).next().unwrap_or("");
    match path.rsplit('/').next() {
        Some(n) if !n.is_empty() && n != "." && n != ".." && !n.contains('\\') => n.to_string(),
        _ => "index.html".to_string(),
    }
}

/// Contexto do TLS (aleatório e relógio do app) quando a URL é `https://` ou pode
/// redirecionar para ela. `None` = sem TLS neste ambiente.
fn tls_for(io: &mut Io, url: &str, may_redirect: bool) -> Option<http::Tls> {
    if !url.starts_with("https://") && !may_redirect {
        return None;
    }
    let env = io.tls_env()?;
    Some(http::Tls { random: env.random, now: env.now })
}

/// Código de saída do `curl` para falha de TLS: 60 = problema no certificado, 35 = handshake.
fn tls_exit_curl(msg: &str) -> u8 {
    if msg.contains("certificate") || msg.contains("Certificate") { 60 } else { 35 }
}

/// Baixa `url` (segue até 5 redirecionamentos; `https://` com TLS) para quem precisa só do corpo.
pub(crate) fn fetch(io: &mut Io, url: &str, ms: u32) -> Result<http::Response, String> {
    let tls = tls_for(io, url, true);
    let n = io.net()?;
    http::get(n, tls.as_ref(), url, false, ms, REDIRECTS).map_err(|e| e.message())
}

/// Baixa `url` em pedaços para `sink` (seguindo redirecionamentos), sem juntar o corpo na memória.
/// `sink` recebe só o corpo de uma resposta 200; devolve o status final.
pub(crate) fn fetch_to(io: &mut Io, url: &str, ms: u32, max_body: usize, sink: &mut dyn FnMut(&mut dyn crate::UpdateOps, &[u8]) -> Result<(), String>) -> Result<u16, String> {
    let tls = tls_for(io, url, true);
    let (n, up) = io.net_and_update()?;
    let mut failure: Option<String> = None;
    let r = http::get_stream(n, tls.as_ref(), url, ms, REDIRECTS, max_body, &mut |d| {
        sink(&mut *up, d).map_err(|e| {
            failure = Some(e.clone());
            http::Error::Protocol(e)
        })
    });
    match r {
        Ok(r) => Ok(r.status),
        Err(e) => Err(failure.unwrap_or_else(|| e.message())),
    }
}

/// Quem recebe os pedaços de um download para disco: o disco, o pedaço e uma função que escreve
/// uma linha na saída padrão **na hora** (progresso).
pub(crate) type StorageSink<'a> = dyn FnMut(&mut dyn crate::StorageOps, &[u8], &mut dyn FnMut(&str)) -> Result<(), String> + 'a;

/// Como [`fetch_to`], entregando os pedaços a um disco (`install`).
pub(crate) fn fetch_to_storage(io: &mut Io, url: &str, ms: u32, max_body: usize, sink: &mut StorageSink) -> Result<u16, String> {
    let tls = tls_for(io, url, true);
    let Io { net, storage, sink: out, .. } = io;
    let n = net.as_mut().ok_or_else(|| "rede indisponível neste sistema".to_string())?;
    let st = storage.as_mut().ok_or_else(|| "acesso a discos indisponível neste sistema".to_string())?;
    let mut failure: Option<String> = None;
    let mut say = |line: &str| out(1, line.as_bytes());
    let r = http::get_stream(&mut **n, tls.as_ref(), url, ms, REDIRECTS, max_body, &mut |d| {
        sink(&mut **st, d, &mut say).map_err(|e| {
            failure = Some(e.clone());
            http::Error::Protocol(e)
        })
    });
    match r {
        Ok(r) => Ok(r.status),
        Err(e) => Err(failure.unwrap_or_else(|| e.message())),
    }
}

pub fn curl(io: &mut Io) -> u8 {
    let p = match opts::parse_or_fail(io, "om", "sSiILfO", false) {
        Ok(p) => p,
        Err(c) => return c,
    };
    let [url] = p.operands.as_slice() else {
        io.fail("uso: curl [-sSiILfO] [-o arquivo] [-m seg] URL");
        return 2;
    };
    let Some(ms) = timeout_of(io, p.value('m'), 30) else { return 2 };
    let head_only = p.has('I');
    let follow = if p.has('L') { REDIRECTS } else { 0 };
    let tls = tls_for(io, url, follow > 0);
    let r = match io.net().map(|n| http::get(n, tls.as_ref(), url, head_only, ms, follow)) {
        Ok(r) => r,
        Err(e) => {
            io.fail(&e);
            return 7;
        }
    };
    let resp = match r {
        Ok(r) => r,
        Err(e) => {
            io.fail(&e.message());
            return match e {
                Error::Url(_) => 1,
                Error::Tls(m) => tls_exit_curl(&m),
                Error::Resolve(_) => 6,
                Error::Connect(_) => 7,
                Error::Timeout => 28,
                Error::Protocol(_) => 56,
            };
        }
    };
    if p.has('f') && resp.status >= 400 {
        io.fail(&format!("o servidor respondeu HTTP {}", resp.status));
        return 22;
    }
    if head_only || p.has('i') {
        io.puts(&resp.head);
        io.puts("\r\n\r\n");
    }
    if head_only {
        return 0;
    }
    let dest = if p.has('O') { Some(file_name(&resp.url)) } else { p.value('o').map(str::to_string) };
    match dest {
        Some(d) if d != "-" => {
            if let Err(e) = io.write_file(&d, &resp.body) {
                io.fail(&format!("não foi possível gravar '{d}': {e}"));
                return 2;
            }
        }
        _ => io.put(&resp.body),
    }
    0
}

pub fn wget(io: &mut Io) -> u8 {
    let p = match opts::parse_or_fail(io, "OT", "q", false) {
        Ok(p) => p,
        Err(c) => return c,
    };
    let [url] = p.operands.as_slice() else {
        io.fail("uso: wget [-q] [-O arquivo|-] [-T seg] URL");
        return 1;
    };
    let Some(ms) = timeout_of(io, p.value('T'), 30) else { return 1 };
    let tls = tls_for(io, url, true);
    let r = match io.net().map(|n| http::get(n, tls.as_ref(), url, false, ms, REDIRECTS)) {
        Ok(r) => r,
        Err(e) => {
            io.fail(&e);
            return 4;
        }
    };
    let resp = match r {
        Ok(r) => r,
        Err(e) => {
            io.fail(&e.message());
            return match e {
                Error::Url(_) => 1,
                Error::Tls(_) => 5,
                _ => 4,
            };
        }
    };
    if !(200..300).contains(&resp.status) {
        io.fail(&format!("o servidor respondeu HTTP {}", resp.status));
        return 8;
    }
    let dest = p.value('O').map(str::to_string).unwrap_or_else(|| file_name(&resp.url));
    if dest == "-" {
        io.put(&resp.body);
        return 0;
    }
    if let Err(e) = io.write_file(&dest, &resp.body) {
        io.fail(&format!("não foi possível gravar '{dest}': {e}"));
        return 1;
    }
    if !p.has('q') {
        io.puts(&format!("'{dest}' salvo ({} bytes)\n", resp.body.len()));
    }
    0
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::*;

    const OK: &[u8] = b"HTTP/1.0 200 OK\r\nContent-Length: 5\r\nContent-Type: text/plain\r\n\r\nolaaa";

    #[test]
    fn names() {
        assert_eq!(file_name("http://h/a/b.txt?x=1"), "b.txt");
        assert_eq!(file_name("http://h/"), "index.html");
        assert_eq!(file_name("http://h"), "index.html");
        assert_eq!(file_name("http://h/a/.."), "index.html");
    }

    #[test]
    fn curl_body_head_and_request() {
        let mut net = Canned::new(&[OK]);
        let o = run_net("curl", &["http://exemplo.teste:8080/a/b?q=1"], "", &mut net);
        assert_eq!((o.code, o.out.as_str(), o.err.as_str()), (0, "olaaa", ""));
        let sent = String::from_utf8(net.sent.clone()).unwrap();
        assert!(sent.starts_with("GET /a/b?q=1 HTTP/1.0\r\nHost: exemplo.teste:8080\r\n"), "{sent}");
        let o = run_net("curl", &["-I", "http://h/"], "", &mut Canned::new(&[OK]));
        assert_eq!(o.out, "HTTP/1.0 200 OK\r\nContent-Length: 5\r\nContent-Type: text/plain\r\n\r\n");
        let o = run_net("curl", &["-i", "http://h/"], "", &mut Canned::new(&[OK]));
        assert!(o.out.ends_with("\r\n\r\nolaaa"), "{:?}", o.out);
    }

    #[test]
    fn curl_file_errors_and_redirects() {
        let o = run_with_net("curl", &["-o", "saida", "http://h/x"], &mut Canned::new(&[OK]));
        assert_eq!(o.written.get("saida"), Some(&Some("olaaa".to_string())));
        let nf = b"HTTP/1.0 404 Not Found\r\n\r\nnada";
        assert_eq!(run_net("curl", &["http://h/"], "", &mut Canned::new(&[nf])).out, "nada");
        let o = run_net("curl", &["-f", "http://h/"], "", &mut Canned::new(&[nf]));
        assert_eq!((o.code, o.err.as_str()), (22, "curl: o servidor respondeu HTTP 404\n"));
        let redir = b"HTTP/1.0 302 Found\r\nLocation: /novo\r\n\r\n";
        let mut net = Canned::conns(vec![vec![redir.to_vec()], vec![OK.to_vec()]]);
        let o = run_net("curl", &["-L", "http://h/velho"], "", &mut net);
        assert_eq!((o.code, o.out.as_str()), (0, "olaaa"));
        assert!(String::from_utf8_lossy(&net.sent).contains("GET /novo HTTP/1.0"));
        // sem -L o redirecionamento é a resposta
        let o = run_net("curl", &["-i", "http://h/velho"], "", &mut Canned::new(&[redir]));
        assert!(o.out.starts_with("HTTP/1.0 302 Found"));
        assert_eq!(run_net("curl", &["https://h/"], "", &mut Canned::new(&[])).code, 1);
        assert_eq!(run_net("curl", &[], "", &mut Canned::new(&[])).code, 2);
        // cortada no meio
        let cut = b"HTTP/1.0 200 OK\r\nContent-Length: 50\r\n\r\ncurto";
        assert_eq!(run_net("curl", &["http://h/"], "", &mut Canned::new(&[cut])).code, 56);
    }

    #[test]
    fn chunked_body() {
        let r = b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n3\r\nabc\r\n3\r\ndef\r\n0\r\n\r\n";
        let o = run_net("curl", &["http://h/"], "", &mut Canned::new(&[&r[..30], &r[30..]]));
        assert_eq!(o.out, "abcdef");
    }

    #[test]
    fn wget_saves_and_follows() {
        let o = run_with_net("wget", &["http://h/dir/arq.txt"], &mut Canned::new(&[OK]));
        assert_eq!(o.written.get("arq.txt"), Some(&Some("olaaa".to_string())));
        assert_eq!(o.out, "'arq.txt' salvo (5 bytes)\n");
        let o = run_net("wget", &["-q", "-O", "-", "http://h/"], "", &mut Canned::new(&[OK]));
        assert_eq!((o.code, o.out.as_str()), (0, "olaaa"));
        let nf = b"HTTP/1.0 404 Not Found\r\n\r\n";
        assert_eq!(run_net("wget", &["http://h/"], "", &mut Canned::new(&[nf])).code, 8);
        assert_eq!(run_net("wget", &["ftp://h/"], "", &mut Canned::new(&[])).code, 1);
    }
}
