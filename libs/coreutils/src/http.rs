//! Cliente HTTP/1.0 mínimo sobre `sora:app/net` (U4c): `GET` e `HEAD` em `http://` e, com TLS 1.3
//! (`sora-tls`, U5c), em `https://`, com redirecionamentos opcionais. Sem credenciais na URL. O pedido é
//! HTTP/1.0 com `Connection: close`: o servidor fecha ao terminar, então o corpo vai até o fim do
//! fluxo (ou até o `Content-Length`); `Transfer-Encoding: chunked` também é entendido.

use sora_host_common::http::parse_url_any;
use sora_host_common::net::{Net, TIMEOUT};

/// Maior corpo aceito (proteção de memória do app).
pub const MAX_BODY: usize = 64 << 20;

#[derive(Debug, PartialEq, Eq)]
pub enum Error {
    /// URL inválida ou `https://` sem TLS disponível: mensagem.
    Url(String),
    /// Falha do TLS (handshake, certificado, entropia, raízes): mensagem.
    Tls(String),
    Resolve(String),
    Connect(String),
    Timeout,
    /// A resposta não é HTTP válido, ou a conexão caiu no meio.
    Protocol(String),
}

impl Error {
    pub fn message(&self) -> String {
        match self {
            Error::Url(m) | Error::Tls(m) | Error::Resolve(m) | Error::Connect(m) | Error::Protocol(m) => m.clone(),
            Error::Timeout => "tempo esgotado".to_string(),
        }
    }
}

#[derive(Debug)]
pub struct Response {
    pub status: u16,
    /// Linha de status e cabeçalhos, como vieram (sem a linha em branco final).
    pub head: String,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
    /// URL final (depois dos redirecionamentos).
    pub url: String,
}

impl Response {
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers.iter().find(|(k, _)| k.eq_ignore_ascii_case(name)).map(|(_, v)| v.as_str())
    }
}

/// Resolve um `Location` relativo à URL atual (só http).
fn join(base: &str, loc: &str) -> String {
    if loc.starts_with("http://") || loc.starts_with("https://") {
        return loc.to_string();
    }
    let (scheme, rest) = match base.strip_prefix("https://") {
        Some(r) => ("https", r),
        None => ("http", base.strip_prefix("http://").unwrap_or(base)),
    };
    let (authority, path) = match rest.find('/') {
        Some(i) => (&rest[..i], &rest[i..]),
        None => (rest, "/"),
    };
    if loc.starts_with('/') {
        return format!("{scheme}://{authority}{loc}");
    }
    let dir = &path[..path.rfind('/').map_or(0, |i| i + 1)];
    format!("{scheme}://{authority}{dir}{loc}")
}

/// O que o TLS precisa do ambiente: aleatório e relógio (as raízes vêm de `Net::trust_roots`).
pub struct Tls {
        pub random: fn(&mut [u8]) -> bool,
    pub now: fn() -> u64,
}

/// Canal de bytes da conexão (TCP puro ou TLS por cima dele).
trait Chan {
    fn send_all(&mut self, data: &[u8]) -> Result<(), Error>;
    /// Próximos bytes; vazio = o outro lado encerrou.
    fn recv(&mut self) -> Result<Vec<u8>, Error>;
}

struct Plain<'a> {
    net: &'a mut dyn Net,
    s: u32,
    ms: u32,
}

impl Chan for Plain<'_> {
    fn send_all(&mut self, mut data: &[u8]) -> Result<(), Error> {
        while !data.is_empty() {
            let n = self.net.tcp_send(self.s, data).map_err(Error::Connect)? as usize;
            if n == 0 {
                return Err(Error::Protocol("conexão encerrada pelo outro lado".into()));
            }
            data = &data[n..];
        }
        Ok(())
    }

    fn recv(&mut self) -> Result<Vec<u8>, Error> {
        self.net.tcp_recv(self.s, 32 * 1024, self.ms).map_err(|e| if e == TIMEOUT { Error::Timeout } else { Error::Protocol(e) })
    }
}

/// Socket de `sora:app/net` como transporte do TLS.
struct NetTransport<'a> {
    net: &'a mut dyn Net,
    s: u32,
    ms: u32,
}

impl sora_tls::Transport for NetTransport<'_> {
    fn send(&mut self, mut data: &[u8]) -> Result<(), String> {
        while !data.is_empty() {
            let n = self.net.tcp_send(self.s, data)? as usize;
            if n == 0 {
                return Err("conexão encerrada pelo outro lado".to_string());
            }
            data = &data[n..];
        }
        Ok(())
    }

    fn recv(&mut self, max: usize) -> Result<Vec<u8>, String> {
        self.net.tcp_recv(self.s, max.min(32 * 1024) as u32, self.ms)
    }
}

struct Secure<'a> {
    stream: sora_tls::Stream<NetTransport<'a>>,
}

fn tls_error(e: sora_tls::Error) -> Error {
    if e.0 == TIMEOUT { Error::Timeout } else { Error::Tls(e.0) }
}

impl Chan for Secure<'_> {
    fn send_all(&mut self, data: &[u8]) -> Result<(), Error> {
        self.stream.write_all(data).map_err(tls_error)
    }

    fn recv(&mut self) -> Result<Vec<u8>, Error> {
        self.stream.read().map_err(tls_error)
    }
}

/// Uma requisição (sem seguir redirecionamentos).
pub fn once(net: &mut dyn Net, tls: Option<&Tls>, url: &str, head_only: bool, timeout_ms: u32) -> Result<Response, Error> {
    let (secure, u) = parse_url_any(url).map_err(Error::Url)?;
    let tls = match (secure, tls) {
        (true, None) => return Err(Error::Url("https:// indisponível neste ambiente".to_string())),
        (true, Some(t)) => Some(t),
        _ => None,
    };
    let ip = net.resolve(&u.host, timeout_ms).map_err(Error::Resolve)?;
    let s = net.tcp_connect(&ip, u.port, timeout_ms).map_err(|e| if e == TIMEOUT { Error::Timeout } else { Error::Connect(e) })?;
    let r = match tls {
        None => exchange(&mut Plain { net, s, ms: timeout_ms }, &u.host, u.port, 80, &u.path, head_only),
        Some(t) => secure_exchange(net, s, t, &u.host, u.port, &u.path, head_only, timeout_ms),
    };
    net.close(s);
    let (head, headers, status, body) = r?;
    Ok(Response { status, head, headers, body, url: url.to_string() })
}

#[allow(clippy::too_many_arguments)]
fn secure_exchange(net: &mut dyn Net, s: u32, t: &Tls, host: &str, port: u16, path: &str, head_only: bool, ms: u32) -> Result<Parsed, Error> {
    let roots = net.trust_roots().map_err(|e| Error::Tls(format!("sem raízes confiáveis: {e}")))?;
    let cfg = sora_tls::Config::from_roots_bin(&roots, t.now).map_err(tls_error)?;
    // Aleatório que falha fechado: sem fonte forte, o handshake nem começa.
    sora_tls::entropy::set_source(t.random);
    let stream = sora_tls::Stream::connect(NetTransport { net, s, ms }, &cfg, host).map_err(tls_error)?;
    let mut chan = Secure { stream };
    let r = exchange(&mut chan, host, port, 443, path, head_only);
    let _ = chan.stream.close();
    r
}

type Parsed = (String, Vec<(String, String)>, u16, Vec<u8>);

fn exchange(chan: &mut dyn Chan, host: &str, port: u16, default_port: u16, path: &str, head_only: bool) -> Result<Parsed, Error> {
    let hostline = if port == default_port { host.to_string() } else { format!("{host}:{port}") };
    let method = if head_only { "HEAD" } else { "GET" };
    let req = format!("{method} {path} HTTP/1.0\r\nHost: {hostline}\r\nUser-Agent: SORAOS\r\nAccept: */*\r\nConnection: close\r\n\r\n");
    chan.send_all(req.as_bytes())?;
    let mut buf: Vec<u8> = Vec::new();
    let mut eof = false;
    let mut head_end = None;
    loop {
        if head_end.is_none() {
            head_end = buf.windows(4).position(|w| w == b"\r\n\r\n");
            if head_end.is_none() && buf.len() > 16 * 1024 {
                return Err(Error::Protocol("cabeçalho da resposta grande demais".into()));
            }
        }
        if let Some(he) = head_end {
            let (_, _, _, len, chunked) = parse_head(&buf[..he])?;
            let body = &buf[he + 4..];
            if head_only {
                break;
            }
            if chunked {
                if decode_chunked(body).is_some() {
                    break;
                }
            } else if let Some(n) = len {
                if body.len() >= n {
                    break;
                }
            }
            if body.len() > MAX_BODY {
                return Err(Error::Protocol("resposta grande demais".into()));
            }
        }
        if eof {
            break;
        }
        let b = chan.recv()?;
        if b.is_empty() {
            eof = true;
        } else {
            buf.extend_from_slice(&b);
        }
    }
    let he = head_end.ok_or_else(|| Error::Protocol("a conexão fechou antes da resposta".into()))?;
    let (status, head, headers, len, chunked) = parse_head(&buf[..he])?;
    let raw = &buf[he + 4..];
    let body = if head_only {
        Vec::new()
    } else if chunked {
        decode_chunked(raw).ok_or_else(|| Error::Protocol("a conexão fechou antes do fim do corpo".into()))?
    } else if let Some(n) = len {
        if raw.len() < n {
            return Err(Error::Protocol("a conexão fechou antes do fim do arquivo".into()));
        }
        raw[..n].to_vec()
    } else {
        raw.to_vec()
    };
    Ok((head, headers, status, body))
}

type Head = (u16, String, Vec<(String, String)>, Option<usize>, bool);

fn parse_head(raw: &[u8]) -> Result<Head, Error> {
    let text = core::str::from_utf8(raw).map_err(|_| Error::Protocol("cabeçalho da resposta não é texto".into()))?;
    let mut lines = text.split("\r\n");
    let status_line = lines.next().unwrap_or("");
    let mut parts = status_line.splitn(3, ' ');
    if !parts.next().unwrap_or("").starts_with("HTTP/1.") {
        return Err(Error::Protocol(format!("resposta não é HTTP/1.x: {status_line}")));
    }
    let status = parts
        .next()
        .and_then(|s| s.parse::<u16>().ok())
        .filter(|s| (100..=599).contains(s))
        .ok_or_else(|| Error::Protocol(format!("linha de status inválida: {status_line}")))?;
    let mut headers = Vec::new();
    let (mut len, mut chunked) = (None, false);
    for line in lines {
        let (k, v) = line.split_once(':').ok_or_else(|| Error::Protocol(format!("cabeçalho inválido: {line}")))?;
        let v = v.trim();
        if k.eq_ignore_ascii_case("content-length") {
            len = Some(v.parse::<usize>().map_err(|_| Error::Protocol(format!("Content-Length inválido: {v}")))?);
        } else if k.eq_ignore_ascii_case("transfer-encoding") && v.eq_ignore_ascii_case("chunked") {
            chunked = true;
        }
        headers.push((k.trim().to_string(), v.to_string()));
    }
    Ok((status, text.to_string(), headers, len, chunked))
}

/// Corpo `chunked` completo → bytes; `None` se ainda falta (ou é inválido).
fn decode_chunked(mut b: &[u8]) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    loop {
        let eol = b.windows(2).position(|w| w == b"\r\n")?;
        let size_txt = core::str::from_utf8(&b[..eol]).ok()?.split(';').next()?.trim();
        let size = usize::from_str_radix(size_txt, 16).ok()?;
        b = &b[eol + 2..];
        if size == 0 {
            return Some(out);
        }
        if b.len() < size + 2 {
            return None;
        }
        out.extend_from_slice(&b[..size]);
        b = &b[size + 2..];
        if out.len() > MAX_BODY {
            return None;
        }
    }
}

/// Segue até `max_redirects` redirecionamentos (301/302/303/307/308).
pub fn get(net: &mut dyn Net, tls: Option<&Tls>, url: &str, head_only: bool, timeout_ms: u32, max_redirects: u32) -> Result<Response, Error> {
    let mut url = url.to_string();
    for _ in 0..=max_redirects {
        let mut r = once(net, tls, &url, head_only, timeout_ms)?;
        r.url = url.clone();
        let redirect = matches!(r.status, 301 | 302 | 303 | 307 | 308);
        match (redirect && max_redirects > 0, r.header("location")) {
            (true, Some(loc)) => url = join(&url, loc),
            _ => return Ok(r),
        }
    }
    Err(Error::Protocol("redirecionamentos demais".into()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn joins() {
        assert_eq!(join("http://a/x/y", "z"), "http://a/x/z");
        assert_eq!(join("http://a:8080/x/y", "/z"), "http://a:8080/z");
        assert_eq!(join("http://a", "b"), "http://a/b");
        assert_eq!(join("http://a/x", "http://b/c"), "http://b/c");
    }

    #[test]
    fn chunked() {
        assert_eq!(decode_chunked(b"3\r\nabc\r\n2;x=1\r\nde\r\n0\r\n\r\n").unwrap(), b"abcde");
        assert!(decode_chunked(b"3\r\nab").is_none());
        assert!(decode_chunked(b"zz\r\n").is_none());
    }
}
