//! Pacotes do SORAOS (I4a, ADR-036): o arquivo `.sorapkg` e o índice assinado do repositório.
//!
//! Tudo aqui é puro (sem rede nem disco) e testado no host. Quem baixa e grava é o app `pkg`.
//!
//! # Pacote (`.sorapkg`)
//! ```text
//!   0 magic         8   "SORAPKG1"
//!   8 format        u32 1
//!  12 manifest_len  u32 bytes do app.toml (≤ 4 KiB)
//!  16 wasm_len      u32 bytes do componente (≤ 32 MiB)
//!  20 reservado     u32 0
//!  24 manifest_sha  32  SHA-256 do app.toml
//!  56 wasm_sha      32  SHA-256 do componente
//!  88 publisher     32  chave pública ed25519 de quem assinou
//! 120 reservado     8   0
//! 128 signature     64  ed25519 sobre os bytes 0..128
//! 192 app.toml, depois o componente WASM
//! ```
//! O tamanho do arquivo é exatamente `192 + manifest_len + wasm_len`. A assinatura cobre o
//! cabeçalho, e o cabeçalho tem os hashes das duas partes: trocar qualquer byte invalida o pacote.
//!
//! # Índice (`index`)
//! Texto (UTF-8) seguido de `publisher[32] ++ signature[64]`, a assinatura sobre todo o texto:
//! ```text
//! SORAPKG-INDEX 1
//! channel stable
//! generation 7
//! pkg btop 1.2.0 <tamanho> <sha256 do .sorapkg, hex> btop-1.2.0.sorapkg
//! ```
//! `generation` só cresce (anti-rollback: um índice velho não substitui um novo).

#![no_std]

extern crate alloc;

pub mod store;

use alloc::string::{String, ToString};
use alloc::vec::Vec;
use core::fmt;

use sha2::{Digest, Sha256};
use sora_host_common::manifest::{Capability, Manifest};

pub const MAGIC: &[u8; 8] = b"SORAPKG1";
pub const HEADER_LEN: usize = 192;
const SIGNED_LEN: usize = 128;
pub const MAX_MANIFEST: usize = 4 * 1024;
pub const MAX_WASM: usize = 32 * 1024 * 1024;
pub const MAX_INDEX: usize = 256 * 1024;
const INDEX_TAG: usize = 96;

/// Capabilities que pacote nenhum recebe: são do sistema (atualizar, encerrar qualquer app,
/// ler discos crus, gerenciar janelas, instalar outros pacotes).
pub const FORBIDDEN: [Capability; 7] = [
    Capability::Update,
    Capability::ProcAdmin,
    Capability::Storage,
    Capability::Wm,
    Capability::Pkg,
    Capability::DiskWrite,
    Capability::Power,
];

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Error {
    Malformed(&'static str),
    /// Chave de quem assinou não está entre as confiáveis.
    UnknownKey,
    BadSignature,
    HashMismatch(&'static str),
    BadManifest(String),
    BadName,
    ForbiddenCapability(&'static str),
    /// O nome do manifesto não é o que o índice prometeu.
    NameMismatch,
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::Malformed(m) => write!(f, "pacote malformado: {m}"),
            Error::UnknownKey => f.write_str("assinatura de uma chave que não é confiável"),
            Error::BadSignature => f.write_str("assinatura inválida"),
            Error::HashMismatch(w) => write!(f, "hash não confere: {w}"),
            Error::BadManifest(m) => write!(f, "app.toml inválido: {m}"),
            Error::BadName => f.write_str("nome de pacote inválido (use a-z, 0-9 e -, até 32 letras)"),
            Error::ForbiddenCapability(c) => write!(f, "pacote pede a capability reservada ao sistema: {c}"),
            Error::NameMismatch => f.write_str("o nome do pacote não é o do índice"),
        }
    }
}

/// Nome válido: `[a-z0-9][a-z0-9-]{0,31}` (vira pasta em `/data/apps`).
pub fn valid_name(name: &str) -> bool {
    let b = name.as_bytes();
    !b.is_empty()
        && b.len() <= 32
        && (b[0].is_ascii_lowercase() || b[0].is_ascii_digit())
        && b.iter().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || *c == b'-')
}

/// Versão `a.b.c` (números separados por ponto) para comparar. `None` se não for assim.
pub fn parse_version(v: &str) -> Option<Vec<u64>> {
    let parts: Vec<u64> = v.split('.').map(|p| p.parse::<u64>().ok()).collect::<Option<_>>()?;
    (!parts.is_empty() && parts.len() <= 4).then_some(parts)
}

/// `true` se `new` é estritamente mais nova que `old` (`1.10.0` > `1.9.0`; faltando, vale 0).
pub fn is_newer(new: &str, old: &str) -> bool {
    let (Some(mut a), Some(mut b)) = (parse_version(new), parse_version(old)) else {
        return false;
    };
    let n = a.len().max(b.len());
    a.resize(n, 0);
    b.resize(n, 0);
    a > b
}

fn le32(b: &[u8], at: usize) -> u32 {
    u32::from_le_bytes([b[at], b[at + 1], b[at + 2], b[at + 3]])
}

fn verify_sig(msg: &[u8], publisher: &[u8; 32], sig: &[u8; 64], keys: &[[u8; 32]]) -> Result<(), Error> {
    if !keys.contains(publisher) {
        return Err(Error::UnknownKey);
    }
    let pk = ed25519_compact::PublicKey::from_slice(publisher).map_err(|_| Error::UnknownKey)?;
    let sig = ed25519_compact::Signature::from_slice(sig).map_err(|_| Error::BadSignature)?;
    pk.verify(msg, &sig).map_err(|_| Error::BadSignature)
}

/// Pacote conferido: assinatura, hashes, manifesto e política de capabilities.
#[derive(Debug)]
pub struct Verified<'a> {
    pub manifest: Manifest,
    /// Texto do `app.toml`, como assinado.
    pub manifest_text: &'a str,
    pub wasm: &'a [u8],
    pub publisher: [u8; 32],
}

/// Confere um `.sorapkg` inteiro. `keys` são as chaves de editor confiáveis.
pub fn verify<'a>(pkg: &'a [u8], keys: &[[u8; 32]]) -> Result<Verified<'a>, Error> {
    if pkg.len() < HEADER_LEN {
        return Err(Error::Malformed("arquivo curto"));
    }
    if &pkg[..8] != MAGIC {
        return Err(Error::Malformed("não é um .sorapkg"));
    }
    if le32(pkg, 8) != 1 {
        return Err(Error::Malformed("formato desconhecido"));
    }
    let (mlen, wlen) = (le32(pkg, 12) as usize, le32(pkg, 16) as usize);
    if mlen == 0 || mlen > MAX_MANIFEST || wlen == 0 || wlen > MAX_WASM {
        return Err(Error::Malformed("tamanhos fora do limite"));
    }
    if le32(pkg, 20) != 0 || pkg[120..128] != [0; 8] {
        return Err(Error::Malformed("campo reservado diferente de zero"));
    }
    if pkg.len() != HEADER_LEN + mlen + wlen {
        return Err(Error::Malformed("tamanho do arquivo não bate com o cabeçalho"));
    }
    let mut publisher = [0u8; 32];
    publisher.copy_from_slice(&pkg[88..120]);
    let mut sig = [0u8; 64];
    sig.copy_from_slice(&pkg[128..192]);
    verify_sig(&pkg[..SIGNED_LEN], &publisher, &sig, keys)?;
    let manifest_bytes = &pkg[HEADER_LEN..HEADER_LEN + mlen];
    let wasm = &pkg[HEADER_LEN + mlen..];
    if Sha256::digest(manifest_bytes).as_slice() != &pkg[24..56] {
        return Err(Error::HashMismatch("app.toml"));
    }
    if Sha256::digest(wasm).as_slice() != &pkg[56..88] {
        return Err(Error::HashMismatch("componente"));
    }
    if !wasm.starts_with(b"\0asm") {
        return Err(Error::Malformed("o componente não é WebAssembly"));
    }
    let manifest_text = core::str::from_utf8(manifest_bytes).map_err(|_| Error::Malformed("app.toml não é UTF-8"))?;
    let manifest = Manifest::parse(manifest_text).map_err(|e| Error::BadManifest(alloc::format!("{e:?}")))?;
    if !valid_name(&manifest.name) {
        return Err(Error::BadName);
    }
    if parse_version(&manifest.version).is_none() {
        return Err(Error::BadManifest("versão deve ser numérica (a.b.c)".to_string()));
    }
    for f in FORBIDDEN {
        if manifest.capabilities.contains(&f) {
            return Err(Error::ForbiddenCapability(capability_name(f)));
        }
    }
    Ok(Verified { manifest, manifest_text, wasm, publisher })
}

fn capability_name(c: Capability) -> &'static str {
    match c {
        Capability::Update => "update",
        Capability::ProcAdmin => "proc-admin",
        Capability::Storage => "storage",
        Capability::Wm => "wm",
        Capability::Pkg => "pkg",
        Capability::DiskWrite => "disk-write",
        Capability::Power => "power",
        _ => "?",
    }
}

/// Uma linha `pkg` do índice.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub name: String,
    pub version: String,
    /// Tamanho do `.sorapkg`.
    pub size: u64,
    /// SHA-256 do `.sorapkg` inteiro.
    pub sha256: [u8; 32],
    /// Nome do arquivo ao lado do índice (sem `/`).
    pub file: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Index {
    pub channel: String,
    pub generation: u64,
    pub entries: Vec<Entry>,
}

impl Index {
    pub fn find(&self, name: &str) -> Option<&Entry> {
        self.entries.iter().find(|e| e.name == name)
    }
}

/// Confere a assinatura do índice e o lê. Rejeita se `generation < min_generation`
/// (anti-rollback; passe a maior já vista, ou 0).
pub fn verify_index(bytes: &[u8], keys: &[[u8; 32]], min_generation: u64) -> Result<Index, Error> {
    verify_index_max(bytes, keys, min_generation, HEADER_LEN + MAX_MANIFEST + MAX_WASM)
}

/// Como [`verify_index`], com outro teto para o tamanho de cada item (o índice do sistema traz a
/// imagem inteira, que é maior que um pacote).
pub fn verify_index_max(bytes: &[u8], keys: &[[u8; 32]], min_generation: u64, max_item: usize) -> Result<Index, Error> {
    if bytes.len() <= INDEX_TAG || bytes.len() > MAX_INDEX {
        return Err(Error::Malformed("índice com tamanho inválido"));
    }
    let (body, tag) = bytes.split_at(bytes.len() - INDEX_TAG);
    let mut publisher = [0u8; 32];
    publisher.copy_from_slice(&tag[..32]);
    let mut sig = [0u8; 64];
    sig.copy_from_slice(&tag[32..]);
    verify_sig(body, &publisher, &sig, keys)?;
    let text = core::str::from_utf8(body).map_err(|_| Error::Malformed("índice não é UTF-8"))?;
    let idx = parse_index(text, max_item)?;
    if idx.generation < min_generation {
        return Err(Error::Malformed("índice mais velho que o já visto (rollback)"));
    }
    Ok(idx)
}

fn parse_index(text: &str, max_item: usize) -> Result<Index, Error> {
    let mut lines = text.lines();
    if lines.next() != Some("SORAPKG-INDEX 1") {
        return Err(Error::Malformed("índice: cabeçalho"));
    }
    let (mut channel, mut generation, mut entries) = (None, None, Vec::new());
    for line in lines {
        let f: Vec<&str> = line.split(' ').collect();
        match f.as_slice() {
            [""] => {}
            ["channel", c] if channel.is_none() && valid_name(c) => channel = Some(c.to_string()),
            ["generation", g] if generation.is_none() => {
                generation = Some(g.parse::<u64>().map_err(|_| Error::Malformed("índice: generation"))?)
            }
            ["pkg", name, version, size, sha, file] => {
                if !valid_name(name) || parse_version(version).is_none() {
                    return Err(Error::Malformed("índice: nome ou versão"));
                }
                if file.is_empty() || file.contains(['/', '\\']) || file.starts_with('.') {
                    return Err(Error::Malformed("índice: nome de arquivo"));
                }
                if entries.iter().any(|e: &Entry| e.name == *name) {
                    return Err(Error::Malformed("índice: pacote repetido"));
                }
                let size: u64 = size.parse().map_err(|_| Error::Malformed("índice: tamanho"))?;
                if size as usize > max_item {
                    return Err(Error::Malformed("índice: tamanho acima do limite"));
                }
                entries.push(Entry {
                    name: name.to_string(),
                    version: version.to_string(),
                    size,
                    sha256: unhex(sha).ok_or(Error::Malformed("índice: sha256"))?,
                    file: file.to_string(),
                });
            }
            _ => return Err(Error::Malformed("índice: linha desconhecida")),
        }
    }
    Ok(Index {
        channel: channel.ok_or(Error::Malformed("índice: falta channel"))?,
        generation: generation.ok_or(Error::Malformed("índice: falta generation"))?,
        entries,
    })
}

pub(crate) fn unhex(s: &str) -> Option<[u8; 32]> {
    let b = s.as_bytes();
    if b.len() != 64 {
        return None;
    }
    let mut out = [0u8; 32];
    for (i, o) in out.iter_mut().enumerate() {
        let d = |c: u8| match c {
            b'0'..=b'9' => Some(c - b'0'),
            b'a'..=b'f' => Some(c - b'a' + 10),
            _ => None,
        };
        *o = d(b[2 * i])? << 4 | d(b[2 * i + 1])?;
    }
    Some(out)
}

/// Hexadecimal minúsculo de 32 bytes.
/// SHA-256 de `data` (o mesmo que o índice usa; o Core também confere a imagem do sistema com ele).
pub fn sha256(data: &[u8]) -> [u8; 32] {
    Sha256::digest(data).into()
}

pub fn hex(b: &[u8; 32]) -> String {
    const D: &[u8; 16] = b"0123456789abcdef";
    let mut s = String::with_capacity(64);
    for x in b {
        s.push(D[(x >> 4) as usize] as char);
        s.push(D[(x & 15) as usize] as char);
    }
    s
}

/// Confere um `.sorapkg` baixado contra a linha do índice (tamanho, hash do arquivo, nome e
/// versão do manifesto), além da verificação própria de [`verify`].
pub fn verify_against<'a>(pkg: &'a [u8], entry: &Entry, keys: &[[u8; 32]]) -> Result<Verified<'a>, Error> {
    if pkg.len() as u64 != entry.size {
        return Err(Error::HashMismatch("tamanho do pacote"));
    }
    if Sha256::digest(pkg).as_slice() != entry.sha256 {
        return Err(Error::HashMismatch("pacote"));
    }
    let v = verify(pkg, keys)?;
    if v.manifest.name != entry.name || v.manifest.version != entry.version {
        return Err(Error::NameMismatch);
    }
    Ok(v)
}

/// Chave pública de uma semente ed25519.
pub fn public_key(seed: &[u8; 32]) -> [u8; 32] {
    let kp = ed25519_compact::KeyPair::from_seed(ed25519_compact::Seed::new(*seed));
    let mut pk = [0u8; 32];
    pk.copy_from_slice(kp.pk.as_ref());
    pk
}

/// Monta e assina um `.sorapkg`.
#[cfg(feature = "sign")]
pub fn build(manifest: &str, wasm: &[u8], seed: &[u8; 32]) -> Vec<u8> {
    let kp = ed25519_compact::KeyPair::from_seed(ed25519_compact::Seed::new(*seed));
    let mut out = Vec::with_capacity(HEADER_LEN + manifest.len() + wasm.len());
    out.extend_from_slice(MAGIC);
    out.extend_from_slice(&1u32.to_le_bytes());
    out.extend_from_slice(&(manifest.len() as u32).to_le_bytes());
    out.extend_from_slice(&(wasm.len() as u32).to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(Sha256::digest(manifest.as_bytes()).as_slice());
    out.extend_from_slice(Sha256::digest(wasm).as_slice());
    out.extend_from_slice(kp.pk.as_ref());
    out.extend_from_slice(&[0u8; 8]);
    let sig = kp.sk.sign(&out[..SIGNED_LEN], None);
    out.extend_from_slice(sig.as_ref());
    out.extend_from_slice(manifest.as_bytes());
    out.extend_from_slice(wasm);
    out
}

/// Monta e assina um índice com `(nome, versão, arquivo, bytes do .sorapkg)`.
#[cfg(feature = "sign")]
pub fn build_index(channel: &str, generation: u64, pkgs: &[(&str, &str, &str, &[u8])], seed: &[u8; 32]) -> Vec<u8> {
    use alloc::format;
    let kp = ed25519_compact::KeyPair::from_seed(ed25519_compact::Seed::new(*seed));
    let mut text = format!("SORAPKG-INDEX 1\nchannel {channel}\ngeneration {generation}\n");
    for (name, version, file, bytes) in pkgs {
        let mut h = [0u8; 32];
        h.copy_from_slice(Sha256::digest(bytes).as_slice());
        text.push_str(&format!("pkg {name} {version} {} {} {file}\n", bytes.len(), hex(&h)));
    }
    let sig = kp.sk.sign(text.as_bytes(), None);
    let mut out = text.into_bytes();
    out.extend_from_slice(kp.pk.as_ref());
    out.extend_from_slice(sig.as_ref());
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const SEED: [u8; 32] = [7; 32];
    const OTHER: [u8; 32] = [9; 32];
    const TOML: &str = "name = \"btop\"\nversion = \"1.2.0\"\nabi = \"0.2.0\"\ncapabilities = [\"term\", \"sysinfo\"]\n";
    const WASM: &[u8] = b"\0asm\x0d\0\x01\0 corpo do componente";

    fn keys() -> [[u8; 32]; 1] {
        [public_key(&SEED)]
    }

    #[test]
    fn roundtrip() {
        let p = build(TOML, WASM, &SEED);
        assert_eq!(p.len(), HEADER_LEN + TOML.len() + WASM.len());
        let v = verify(&p, &keys()).unwrap();
        assert_eq!(v.manifest.name, "btop");
        assert_eq!(v.manifest_text, TOML);
        assert_eq!(v.wasm, WASM);
        assert_eq!(v.publisher, public_key(&SEED));
    }

    #[test]
    fn any_flipped_byte_is_rejected() {
        let p = build(TOML, WASM, &SEED);
        for i in 0..p.len() {
            let mut q = p.clone();
            q[i] ^= 1;
            assert!(verify(&q, &keys()).is_err(), "byte {i} alterado passou");
        }
        assert!(verify(&p[..p.len() - 1], &keys()).is_err());
        let mut longer = p.clone();
        longer.push(0);
        assert!(verify(&longer, &keys()).is_err());
    }

    #[test]
    fn untrusted_publisher() {
        let p = build(TOML, WASM, &OTHER);
        assert_eq!(verify(&p, &keys()).unwrap_err(), Error::UnknownKey);
        assert!(verify(&p, &[public_key(&OTHER)]).is_ok());
    }

    #[test]
    fn manifest_policy() {
        let bad_cap = TOML.replace("\"term\"", "\"update\"");
        assert_eq!(verify(&build(&bad_cap, WASM, &SEED), &keys()).unwrap_err(), Error::ForbiddenCapability("update"));
        for c in ["proc-admin", "storage", "wm", "pkg", "disk-write"] {
            let t = TOML.replace("\"term\"", &alloc::format!("\"{c}\""));
            assert!(matches!(verify(&build(&t, WASM, &SEED), &keys()), Err(Error::ForbiddenCapability(_))), "{c}");
        }
        let bad_name = TOML.replace("btop", "../btop");
        assert_eq!(verify(&build(&bad_name, WASM, &SEED), &keys()).unwrap_err(), Error::BadName);
        let bad_ver = TOML.replace("1.2.0", "1.x");
        assert!(matches!(verify(&build(&bad_ver, WASM, &SEED), &keys()), Err(Error::BadManifest(_))));
        assert!(verify(&build(TOML, b"nao e wasm", &SEED), &keys()).is_err());
        assert!(verify(&build("lixo", WASM, &SEED), &keys()).is_err());
    }

    #[test]
    fn names_and_versions() {
        assert!(valid_name("btop") && valid_name("7z") && valid_name("a-b"));
        for n in ["", "-a", "A", "a_b", "a/b", "..", &"x".repeat(33)] {
            assert!(!valid_name(n), "{n}");
        }
        assert!(is_newer("1.10.0", "1.9.0") && is_newer("2", "1.9") && is_newer("1.0.1", "1.0"));
        assert!(!is_newer("1.0", "1.0.0") && !is_newer("1.0.0", "1.0.1") && !is_newer("x", "1"));
    }

    #[test]
    fn index_roundtrip_and_download_check() {
        let p = build(TOML, WASM, &SEED);
        let idx = build_index("stable", 7, &[("btop", "1.2.0", "btop-1.2.0.sorapkg", &p)], &SEED);
        let i = verify_index(&idx, &keys(), 7).unwrap();
        assert_eq!((i.channel.as_str(), i.generation, i.entries.len()), ("stable", 7, 1));
        let e = i.find("btop").unwrap();
        assert_eq!(e.file, "btop-1.2.0.sorapkg");
        assert!(i.find("htop").is_none());
        assert!(verify_against(&p, e, &keys()).is_ok());
        // Pacote assinado e válido, mas que não é o do índice.
        let other = build(&TOML.replace("1.2.0", "1.3.0"), WASM, &SEED);
        assert!(verify_against(&other, e, &keys()).is_err());
        let mut forged = e.clone();
        forged.sha256 = [0; 32];
        assert_eq!(verify_against(&p, &forged, &keys()).unwrap_err(), Error::HashMismatch("pacote"));
    }

    #[test]
    fn index_item_limit_is_a_parameter() {
        // O índice do sistema traz a imagem inteira (maior que um pacote); o teto é de quem confere.
        let big = alloc::vec![7u8; HEADER_LEN + MAX_MANIFEST + MAX_WASM + 1];
        let idx = build_index("stable", 1, &[("sysimg", "0.0.1", "os.img", &big), ("kernel", "0.0.1", "k", b"kk")], &SEED);
        assert!(verify_index(&idx, &keys(), 0).is_err(), "o teto de pacote deixou passar");
        let i = verify_index_max(&idx, &keys(), 0, big.len()).unwrap();
        assert_eq!(i.entries.len(), 2);
        assert!(verify_index_max(&idx, &keys(), 0, big.len() - 1).is_err());
    }

    #[test]
    fn index_rejections() {
        let p = build(TOML, WASM, &SEED);
        let idx = build_index("stable", 7, &[("btop", "1.2.0", "b.sorapkg", &p)], &SEED);
        assert!(verify_index(&idx, &keys(), 8).is_err(), "rollback passou");
        assert_eq!(verify_index(&idx, &[public_key(&OTHER)], 0).unwrap_err(), Error::UnknownKey);
        for i in 0..idx.len() {
            let mut q = idx.clone();
            q[i] ^= 1;
            assert!(verify_index(&q, &keys(), 0).is_err(), "byte {i}");
        }
        for (what, line) in [
            ("repetido", "pkg a 1 1 00 f\n"),
            ("arquivo com caminho", "pkg zz 1.0 1 {H} ../x\n"),
            ("nome ruim", "pkg Z 1.0 1 {H} f\n"),
        ] {
            let _ = what;
            let hash = "0".repeat(64);
            let body = alloc::format!("SORAPKG-INDEX 1\nchannel stable\ngeneration 1\n{}", line.replace("{H}", &hash));
            let kp = ed25519_compact::KeyPair::from_seed(ed25519_compact::Seed::new(SEED));
            let mut out = body.clone().into_bytes();
            out.extend_from_slice(kp.pk.as_ref());
            out.extend_from_slice(kp.sk.sign(body.as_bytes(), None).as_ref());
            assert!(verify_index(&out, &keys(), 0).is_err(), "{line}");
        }
    }
}
