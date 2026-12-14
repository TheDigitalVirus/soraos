//! tar: ustar, pax e GNU (leitura); ustar com pax para nomes longos (escrita).

use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec::Vec;

use crate::{Error, Result};

const BLOCK: usize = 512;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    File,
    Dir,
    Symlink,
    Hardlink,
    /// Dispositivo, fifo etc. (o byte do tipo).
    Other(u8),
}

/// Uma entrada lida; `data` aponta para o conteúdo dentro do arquivo.
#[derive(Debug, Clone)]
pub struct Entry<'a> {
    /// Nome como está no arquivo (ainda **não** passou por [`crate::safe::clean`]).
    pub path: String,
    pub kind: Kind,
    pub size: u64,
    pub mode: u32,
    /// Segundos desde 1970.
    pub mtime: u64,
    /// Alvo de links.
    pub link: String,
    pub data: &'a [u8],
}

fn cstr(b: &[u8]) -> &[u8] {
    let end = b.iter().position(|&c| c == 0).unwrap_or(b.len());
    &b[..end]
}

fn text(b: &[u8]) -> String {
    String::from_utf8_lossy(cstr(b)).into_owned()
}

/// Número em octal ou base-256 (bit alto do primeiro byte).
fn number(b: &[u8]) -> Result<u64> {
    if b.first().is_some_and(|&x| x & 0x80 != 0) {
        let mut v: u64 = (b[0] & 0x7F) as u64;
        for &x in &b[1..] {
            v = v.checked_mul(256).ok_or(Error("número base-256 grande demais"))? | x as u64;
        }
        return Ok(v);
    }
    let mut v: u64 = 0;
    let mut any = false;
    for &c in b {
        match c {
            b'0'..=b'7' => {
                v = v.checked_mul(8).ok_or(Error("número octal grande demais"))? + (c - b'0') as u64;
                any = true;
            }
            b' ' | 0 if !any => {}
            b' ' | 0 => break,
            _ => return Err(Error("número inválido no cabeçalho tar")),
        }
    }
    Ok(v)
}

fn checksum_ok(h: &[u8]) -> bool {
    let stored = match number(&h[148..156]) {
        Ok(v) => v,
        Err(_) => return false,
    };
    let (mut u, mut s) = (0u64, 0i64);
    for (i, &b) in h.iter().enumerate() {
        let b = if (148..156).contains(&i) { b' ' } else { b };
        u += b as u64;
        s += b as i8 as i64;
    }
    stored == u || (stored as i64) == s
}

/// Registros pax: `<tamanho> <chave>=<valor>\n`.
fn pax(data: &[u8]) -> Result<Vec<(String, String)>> {
    let mut out = Vec::new();
    let mut p = 0;
    while p < data.len() {
        let sp = data[p..].iter().position(|&c| c == b' ').ok_or(Error("registro pax malformado"))?;
        let len: usize = core::str::from_utf8(&data[p..p + sp])
            .ok()
            .and_then(|s| s.parse().ok())
            .ok_or(Error("tamanho de registro pax inválido"))?;
        if len < sp + 2 || p + len > data.len() {
            return Err(Error("registro pax fora dos limites"));
        }
        let rec = &data[p + sp + 1..p + len - 1];
        let eq = rec.iter().position(|&c| c == b'=').ok_or(Error("registro pax sem '='"))?;
        out.push((String::from_utf8_lossy(&rec[..eq]).into_owned(), String::from_utf8_lossy(&rec[eq + 1..]).into_owned()));
        p += len;
    }
    Ok(out)
}

/// Lê todas as entradas de um tar (sem compressão).
pub fn read(data: &[u8]) -> Result<Vec<Entry<'_>>> {
    let mut out = Vec::new();
    let mut pos = 0;
    let mut long_name: Option<String> = None;
    let mut long_link: Option<String> = None;
    let mut px: Vec<(String, String)> = Vec::new();
    while pos + BLOCK <= data.len() {
        let h = &data[pos..pos + BLOCK];
        if h.iter().all(|&b| b == 0) {
            break;
        }
        if !checksum_ok(h) {
            return Err(Error("soma de verificação do cabeçalho tar não confere"));
        }
        let size = number(&h[124..136])?;
        let body_start = pos + BLOCK;
        let body_len = usize::try_from(size).map_err(|_| Error("tamanho de entrada grande demais"))?;
        let body_end = body_start.checked_add(body_len).filter(|&e| e <= data.len()).ok_or(Error("arquivo tar truncado"))?;
        let body = &data[body_start..body_end];
        let next = body_start + body_len.div_ceil(BLOCK) * BLOCK;
        let flag = h[156];
        match flag {
            b'L' => long_name = Some(text(body)),
            b'K' => long_link = Some(text(body)),
            b'x' => px = pax(body)?,
            b'g' => {}
            _ => {
                let mut path = text(&h[0..100]);
                if &h[257..262] == b"ustar" {
                    let prefix = text(&h[345..500]);
                    if !prefix.is_empty() {
                        path = format!("{prefix}/{path}");
                    }
                }
                let mut link = text(&h[157..257]);
                let mut size_final = size;
                let mut mtime = number(&h[136..148]).unwrap_or(0);
                if let Some(l) = long_name.take() {
                    path = l;
                }
                if let Some(l) = long_link.take() {
                    link = l;
                }
                for (k, v) in px.drain(..) {
                    match k.as_str() {
                        "path" => path = v,
                        "linkpath" => link = v,
                        "size" => size_final = v.parse().unwrap_or(size_final),
                        "mtime" => mtime = v.split('.').next().and_then(|s| s.parse().ok()).unwrap_or(mtime),
                        _ => {}
                    }
                }
                let mut kind = match flag {
                    0 | b'0' | b'7' => Kind::File,
                    b'5' => Kind::Dir,
                    b'2' => Kind::Symlink,
                    b'1' => Kind::Hardlink,
                    other => Kind::Other(other),
                };
                if kind == Kind::File && path.ends_with('/') {
                    kind = Kind::Dir;
                }
                // `size` pax só vale se o corpo cabe; o corpo já foi cortado pelo cabeçalho.
                let data_slice = if size_final as usize <= body.len() { &body[..size_final as usize] } else { body };
                out.push(Entry {
                    path,
                    kind,
                    size: data_slice.len() as u64,
                    mode: number(&h[100..108]).unwrap_or(0o644) as u32 & 0o7777,
                    mtime,
                    link,
                    data: if matches!(kind, Kind::File) { data_slice } else { &[] },
                });
            }
        }
        pos = next;
    }
    // sobra que não é preenchimento de zeros: bloco incompleto (ou nem é um tar)
    if pos < data.len() && out.is_empty() && !data[pos..].iter().all(|&b| b == 0) {
        return Err(Error("não parece um arquivo tar"));
    }
    Ok(out)
}

/// Monta um tar em memória.
#[derive(Default)]
pub struct Writer {
    out: Vec<u8>,
}

fn put_octal(dst: &mut [u8], v: u64) {
    let w = dst.len() - 1;
    let s = format!("{v:0w$o}");
    dst[..w].copy_from_slice(&s.as_bytes()[s.len() - w..]);
    dst[w] = 0;
}

fn header(name: &[u8], prefix: &[u8], mode: u32, size: u64, mtime: u64, flag: u8) -> [u8; BLOCK] {
    let mut h = [0u8; BLOCK];
    h[..name.len()].copy_from_slice(name);
    put_octal(&mut h[100..108], mode as u64);
    put_octal(&mut h[108..116], 0);
    put_octal(&mut h[116..124], 0);
    put_octal(&mut h[124..136], size);
    put_octal(&mut h[136..148], mtime);
    h[148..156].fill(b' ');
    h[156] = flag;
    h[257..263].copy_from_slice(b"ustar\0");
    h[263..265].copy_from_slice(b"00");
    h[345..345 + prefix.len()].copy_from_slice(prefix);
    let sum: u64 = h.iter().map(|&b| b as u64).sum();
    let s = format!("{sum:06o}");
    h[148..154].copy_from_slice(s.as_bytes());
    h[154] = 0;
    h[155] = b' ';
    h
}

impl Writer {
    pub fn new() -> Self {
        Self::default()
    }

    fn pad(&mut self) {
        while self.out.len() % BLOCK != 0 {
            self.out.push(0);
        }
    }

    fn entry(&mut self, path: &str, mode: u32, size: u64, mtime: u64, flag: u8, data: &[u8]) -> Result<()> {
        // nome cabe em 100 bytes, ou em prefixo (155) + nome (100) cortando numa barra; senão, pax
        let mut name = path.as_bytes().to_vec();
        let mut prefix: Vec<u8> = Vec::new();
        if name.len() > 100 {
            let cut = path.char_indices().filter(|&(i, c)| c == '/' && i <= 155 && path.len() - i - 1 <= 100 && i > 0).map(|(i, _)| i).next();
            match cut {
                Some(i) => {
                    prefix = path.as_bytes()[..i].to_vec();
                    name = path.as_bytes()[i + 1..].to_vec();
                }
                None => {
                    let body = pax_record("path", path);
                    let h = header(b"PaxHeader", b"", 0o644, body.len() as u64, mtime, b'x');
                    self.out.extend_from_slice(&h);
                    self.out.extend_from_slice(&body);
                    self.pad();
                    name = path.as_bytes()[..path.len().min(100)].to_vec();
                    while core::str::from_utf8(&name).is_err() {
                        name.pop();
                    }
                }
            }
        }
        if size >= 1 << 33 {
            return Err(Error("entrada grande demais para o tar ustar"));
        }
        self.out.extend_from_slice(&header(&name, &prefix, mode, size, mtime, flag));
        self.out.extend_from_slice(data);
        self.pad();
        Ok(())
    }

    pub fn add_file(&mut self, path: &str, data: &[u8], mode: u32, mtime: u64) -> Result<()> {
        self.entry(path, mode, data.len() as u64, mtime, b'0', data)
    }

    pub fn add_dir(&mut self, path: &str, mode: u32, mtime: u64) -> Result<()> {
        let p = if path.ends_with('/') { path.to_string() } else { format!("{path}/") };
        self.entry(&p, mode, 0, mtime, b'5', &[])
    }

    /// Fecha o arquivo (dois blocos zerados) e devolve os bytes.
    pub fn finish(mut self) -> Vec<u8> {
        self.out.extend_from_slice(&[0u8; BLOCK * 2]);
        self.out
    }
}

fn pax_record(key: &str, value: &str) -> Vec<u8> {
    // O tamanho do registro conta os próprios dígitos.
    let body = format!(" {key}={value}\n");
    let mut len = body.len() + 1;
    loop {
        let total = body.len() + len.to_string().len();
        if total == len {
            break;
        }
        len = total;
    }
    format!("{len}{body}").into_bytes()
}

#[cfg(test)]
extern crate std;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn write_then_read() {
        let mut w = Writer::new();
        w.add_dir("d", 0o755, 100).unwrap();
        w.add_file("d/a.txt", b"ola\n", 0o644, 200).unwrap();
        w.add_file("vazio", b"", 0o600, 0).unwrap();
        let big = "x".repeat(600);
        w.add_file("d/b", &[7u8; 513], 0o644, 1).unwrap();
        let long = format!("{}/{}", "pasta".repeat(30), "arquivo.txt"); // > 100 → ustar com prefixo ou pax
        w.add_file(&long, big.as_bytes(), 0o644, 1).unwrap();
        let huge = "n".repeat(250);
        w.add_file(&huge, b"z", 0o644, 1).unwrap(); // sem barra: só pax resolve
        let t = w.finish();
        assert_eq!(t.len() % 512, 0);
        let es = read(&t).unwrap();
        assert_eq!(es.len(), 6);
        assert_eq!((es[0].path.as_str(), es[0].kind, es[0].mode), ("d/", Kind::Dir, 0o755));
        assert_eq!((es[1].path.as_str(), es[1].data, es[1].mtime), ("d/a.txt", &b"ola\n"[..], 200));
        assert_eq!(es[2].data.len(), 0);
        assert_eq!(es[3].data, &[7u8; 513][..]);
        assert_eq!(es[4].path, long);
        assert_eq!(es[4].data, big.as_bytes());
        assert_eq!(es[5].path, huge);
    }

    #[test]
    fn gnu_longname_and_links_and_base256() {
        // monta à mão: entrada 'L' + arquivo, um symlink e um tamanho base-256
        let mut t: Vec<u8> = Vec::new();
        let longname = "g".repeat(150);
        let mut body = longname.clone().into_bytes();
        body.push(0);
        t.extend_from_slice(&header(b"././@LongLink", b"", 0, body.len() as u64, 0, b'L'));
        t.extend_from_slice(&body);
        t.resize(t.len().div_ceil(512) * 512, 0);
        t.extend_from_slice(&header(&longname.as_bytes()[..100], b"", 0o644, 3, 5, b'0'));
        t.extend_from_slice(b"abc");
        t.resize(t.len().div_ceil(512) * 512, 0);
        let mut h = header(b"lnk", b"", 0o777, 0, 0, b'2');
        h[157..163].copy_from_slice(b"alvo/x");
        h[148..156].fill(b' ');
        let sum: u64 = h.iter().map(|&b| b as u64).sum();
        h[148..154].copy_from_slice(format!("{sum:06o}").as_bytes());
        h[154] = 0;
        t.extend_from_slice(&h);
        t.extend_from_slice(&[0u8; 1024]);
        let es = read(&t).unwrap();
        assert_eq!(es[0].path, longname);
        assert_eq!(es[0].data, b"abc");
        assert_eq!((es[1].kind, es[1].link.as_str()), (Kind::Symlink, "alvo/x"));
        assert_eq!(number(&[0x80, 0, 0, 0, 0, 0, 0, 0, 1, 0, 0, 0]).unwrap(), 1 << 24);
    }

    #[test]
    fn pax_size_mtime_path() {
        let rec = [pax_record("path", "caminho/novo.txt"), pax_record("mtime", "1700000000.5")].concat();
        let mut t = Vec::new();
        t.extend_from_slice(&header(b"PaxHeader", b"", 0o644, rec.len() as u64, 0, b'x'));
        t.extend_from_slice(&rec);
        t.resize(t.len().div_ceil(512) * 512, 0);
        t.extend_from_slice(&header(b"curto", b"", 0o644, 2, 9, b'0'));
        t.extend_from_slice(b"ok");
        t.resize(t.len().div_ceil(512) * 512, 0);
        t.extend_from_slice(&[0u8; 1024]);
        let es = read(&t).unwrap();
        assert_eq!((es[0].path.as_str(), es[0].mtime), ("caminho/novo.txt", 1_700_000_000));
        assert_eq!(pax_record("path", "a"), b"9 path=a\n");
    }

    #[test]
    fn rejects_corruption_without_panicking() {
        let mut w = Writer::new();
        w.add_file("a", b"conteudo", 0o644, 1).unwrap();
        let t = w.finish();
        let mut bad = t.clone();
        bad[0] ^= 1;
        assert_eq!(read(&bad).unwrap_err().0, "soma de verificação do cabeçalho tar não confere");
        assert!(read(&t[..515]).is_err()); // corpo truncado
        let mut seed = 5u64;
        for _ in 0..3000 {
            let mut b = t.clone();
            for _ in 0..4 {
                seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1);
                let i = (seed >> 33) as usize % b.len();
                b[i] = (seed >> 20) as u8;
            }
            let _ = read(&b);
        }
        assert!(read(&[]).unwrap().is_empty());
        assert!(read(&[0u8; 2048]).unwrap().is_empty());
    }

    #[test]
    fn old_style_directory_with_slash() {
        let mut t = Vec::new();
        t.extend_from_slice(&header(b"antiga/", b"", 0o755, 0, 0, b'0'));
        t.extend_from_slice(&[0u8; 1024]);
        assert_eq!(read(&t).unwrap()[0].kind, Kind::Dir);
    }
}
