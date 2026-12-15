//! HTTP/1.x mínimo para baixar atualizações (C9b): só `GET` em `http://`.
//!
//! Não há TLS de propósito: quem garante a atualização é a assinatura ed25519
//! da `sysimg` e a regra de geração (ver `docs/adr/019-*`), não o transporte.
//! Aqui ficam só as partes puras (URL, pedido, cabeçalho da resposta), usadas
//! pelo kernel e testadas no host; o kernel cuida do TCP.

use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec::Vec;

/// Maior cabeçalho de resposta aceito.
pub const MAX_HEAD: usize = 16 * 1024;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Url {
    pub host: String,
    pub port: u16,
    /// Começa com `/`.
    pub path: String,
}

/// `http://host[:porta][/caminho]`.
pub fn parse_url(url: &str) -> Result<Url, String> {
    if url.starts_with("https://") {
        return Err(
            "https não é suportado: a atualização é conferida pela assinatura, use http://".into(),
        );
    }
    parse_url_any(url).map(|(_, u)| u)
}

/// `http://` ou `https://` (porta padrão 80 ou 443). Devolve se é seguro (`https`).
pub fn parse_url_any(url: &str) -> Result<(bool, Url), String> {
    let (secure, rest) = if let Some(r) = url.strip_prefix("http://") {
        (false, r)
    } else if let Some(r) = url.strip_prefix("https://") {
        (true, r)
    } else {
        return Err(format!("URL inválida (esperado http://... ou https://...): {url}"));
    };
    let (authority, path) = match rest.find('/') {
        Some(i) => (&rest[..i], &rest[i..]),
        None => (rest, "/"),
    };
    if authority.contains('@') {
        return Err("URL com usuário/senha não é suportada".into());
    }
    let (host, port) = match authority.rsplit_once(':') {
        Some((h, p)) => (
            h,
            p.parse::<u16>()
                .ok()
                .filter(|&p| p != 0)
                .ok_or_else(|| format!("porta inválida: {p}"))?,
        ),
        None => (authority, if secure { 443 } else { 80 }),
    };
    let host_ok = !host.is_empty()
        && host.len() <= 253
        && host
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'.');
    if !host_ok {
        return Err(format!("host inválido: {host}"));
    }
    if path.bytes().any(|b| b <= b' ' || b == 0x7F) {
        return Err("caminho com espaço ou caractere de controle".into());
    }
    Ok((
        secure,
        Url {
            host: host.to_string(),
            port,
            path: path.to_string(),
        },
    ))
}

/// O pedido `GET` (HTTP/1.0, conexão fechada no fim).
pub fn request(url: &Url) -> Vec<u8> {
    let host = if url.port == 80 {
        url.host.clone()
    } else {
        format!("{}:{}", url.host, url.port)
    };
    format!(
        "GET {} HTTP/1.0\r\nHost: {host}\r\nUser-Agent: SORAOS-update\r\nAccept: */*\r\nConnection: close\r\n\r\n",
        url.path
    )
    .into_bytes()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Head {
    pub status: u16,
    /// `Content-Length`, se veio.
    pub content_length: Option<u64>,
    /// Bytes do cabeçalho (o corpo começa aqui).
    pub len: usize,
}

/// Lê o cabeçalho da resposta. `Ok(None)` = ainda incompleto.
pub fn parse_head(buf: &[u8]) -> Result<Option<Head>, String> {
    let Some(end) = buf.windows(4).position(|w| w == b"\r\n\r\n") else {
        if buf.len() > MAX_HEAD {
            return Err("cabeçalho da resposta grande demais".into());
        }
        return Ok(None);
    };
    if end > MAX_HEAD {
        return Err("cabeçalho da resposta grande demais".into());
    }
    let text =
        core::str::from_utf8(&buf[..end]).map_err(|_| "cabeçalho da resposta não é texto")?;
    let mut lines = text.split("\r\n");
    let status_line = lines.next().unwrap_or("");
    let mut parts = status_line.splitn(3, ' ');
    let version = parts.next().unwrap_or("");
    if !version.starts_with("HTTP/1.") {
        return Err(format!("resposta não é HTTP/1.x: {status_line}"));
    }
    let status = parts
        .next()
        .and_then(|s| s.parse::<u16>().ok())
        .filter(|s| (100..=599).contains(s))
        .ok_or_else(|| format!("linha de status inválida: {status_line}"))?;
    let mut content_length = None;
    for line in lines {
        let Some((k, v)) = line.split_once(':') else {
            return Err(format!("cabeçalho inválido: {line}"));
        };
        let v = v.trim();
        if k.eq_ignore_ascii_case("content-length") {
            let n = v
                .parse::<u64>()
                .map_err(|_| format!("Content-Length inválido: {v}"))?;
            if content_length.is_some_and(|c| c != n) {
                return Err("Content-Length repetido com valores diferentes".into());
            }
            content_length = Some(n);
        } else if k.eq_ignore_ascii_case("transfer-encoding") && !v.eq_ignore_ascii_case("identity")
        {
            return Err(format!("Transfer-Encoding não suportado: {v}"));
        }
    }
    Ok(Some(Head {
        status,
        content_length,
        len: end + 4,
    }))
}

/// Confere o cabeçalho antes de baixar o corpo: status 200 e tamanho até `max`.
pub fn check_head(head: &Head, max: u64) -> Result<(), String> {
    if head.status != 200 {
        return Err(match head.status {
            404 => "o servidor não tem esse arquivo (HTTP 404)".into(),
            s => format!("o servidor respondeu HTTP {s}"),
        });
    }
    if head.content_length.is_some_and(|n| n > max) {
        return Err(format!(
            "arquivo grande demais (limite {} MiB)",
            max / (1024 * 1024)
        ));
    }
    Ok(())
}

/// O corpo terminou? (`closed` = o servidor fechou a conexão.)
pub fn body_done(head: &Head, body_len: u64, closed: bool) -> Result<bool, String> {
    match head.content_length {
        Some(n) if body_len > n => Err("o servidor mandou mais bytes que o Content-Length".into()),
        Some(n) if body_len == n => Ok(true),
        Some(_) if closed => Err("a conexão fechou antes do fim do arquivo".into()),
        Some(_) => Ok(false),
        None => Ok(closed),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn urls() {
        let u = parse_url("http://10.0.2.2:47124/gen3.img").unwrap();
        assert_eq!(
            u,
            Url {
                host: "10.0.2.2".into(),
                port: 47124,
                path: "/gen3.img".into()
            }
        );
        assert_eq!(parse_url("http://exemplo.org").unwrap().path, "/");
        assert_eq!(parse_url("http://exemplo.org").unwrap().port, 80);
        assert!(
            parse_url("https://exemplo.org/x")
                .unwrap_err()
                .contains("https")
        );
        assert!(parse_url("ftp://x/y").is_err());
        assert!(parse_url("http://:80/").is_err());
        assert!(parse_url("http://a:0/").is_err());
        assert!(parse_url("http://a:99999/").is_err());
        assert!(parse_url("http://u@a/").is_err());
        assert!(parse_url("http://a/b c").is_err());
        assert!(parse_url("http://a\r\nX: y/").is_err());
        let r = request(&parse_url("http://h:8080/a").unwrap());
        assert!(r.starts_with(b"GET /a HTTP/1.0\r\nHost: h:8080\r\n"));
        assert!(r.ends_with(b"\r\n\r\n"));
    }

    #[test]
    fn heads() {
        assert_eq!(parse_head(b"HTTP/1.0 200 OK\r\nContent-Le").unwrap(), None);
        let resp = b"HTTP/1.1 200 OK\r\ncontent-length: 5\r\nX: y\r\n\r\nabcde";
        let h = parse_head(resp).unwrap().unwrap();
        assert_eq!((h.status, h.content_length), (200, Some(5)));
        assert_eq!(h.len, resp.len() - 5);
        assert!(check_head(&h, 5).is_ok());
        assert!(check_head(&h, 4).is_err());
        assert_eq!(body_done(&h, 4, false), Ok(false));
        assert_eq!(body_done(&h, 5, false), Ok(true));
        assert!(body_done(&h, 6, false).is_err());
        assert!(body_done(&h, 3, true).is_err());
        let nf = parse_head(b"HTTP/1.0 404 Not Found\r\n\r\n")
            .unwrap()
            .unwrap();
        assert!(check_head(&nf, 10).unwrap_err().contains("404"));
        let nolen = parse_head(b"HTTP/1.0 200 OK\r\n\r\n").unwrap().unwrap();
        assert_eq!(body_done(&nolen, 100, false), Ok(false));
        assert_eq!(body_done(&nolen, 100, true), Ok(true));
        assert!(parse_head(b"SSH-2.0\r\n\r\n").is_err());
        assert!(parse_head(b"HTTP/1.1 abc\r\n\r\n").is_err());
        assert!(parse_head(b"HTTP/1.1 200 OK\r\nsemdoispontos\r\n\r\n").is_err());
        assert!(parse_head(b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n").is_err());
        assert!(
            parse_head(b"HTTP/1.1 200 OK\r\nContent-Length: 1\r\nContent-Length: 2\r\n\r\n")
                .is_err()
        );
        let big = alloc::vec![b'a'; MAX_HEAD + 1];
        assert!(parse_head(&big).is_err());
    }
}
