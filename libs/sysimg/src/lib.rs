//! Formato da `sysimg` do SORAOS Core e o controle de boot A/B (fase C9).
//!
//! # Imagem (v2)
//! ```text
//! setor 0 (cabeçalho, 512 B; os primeiros 128 são assinados)
//!   0   magic       "SORAIMG2"
//!   8   version     u32 = 2
//!   12  count       u32        entradas no índice
//!   16  index_off   u64        bytes
//!   24  index_len   u64
//!   32  index_hash  [u8; 32]   SHA-256 do índice
//!   64  generation  u64        versão do sistema (só cresce: anti-rollback)
//!   72  image_len   u64        bytes da imagem inteira
//!   80  key_id      [u8; 8]    SHA-256(chave pública)[..8]
//!   88  (zeros até 128)
//!   128 signature   [u8; 64]   ed25519 sobre os bytes 0..128
//! índice: ver [`index`]; dados: cada arquivo alinhado a 512 B.
//! ```
//! A assinatura cobre o cabeçalho; o cabeçalho cobre o índice (hash); o
//! índice cobre cada arquivo (hash). Uma chave pública no kernel basta para
//! confiar em tudo o que é lido de `/sys`.
//!
//! # Boot A/B
//! Ver [`boot`]: dois slots com uma imagem cada e um bloco de controle.

#![no_std]

extern crate alloc;

pub mod boot;
pub mod index;

#[cfg(test)]
mod tests;

use alloc::vec::Vec;

use sha2::{Digest, Sha256};

pub use index::{Entry, encode_index, parse_index};

pub const SECTOR: usize = 512;
pub const MAGIC: &[u8; 8] = b"SORAIMG2";
/// Formato antigo (sem assinatura): reconhecido só para dar um erro claro.
pub const MAGIC_V1: &[u8; 8] = b"SORAIMG1";
pub const VERSION: u32 = 2;
/// Bytes do cabeçalho cobertos pela assinatura.
pub const SIGNED_LEN: usize = 128;
/// Maior índice aceito.
pub const MAX_INDEX: u64 = 1024 * 1024;
/// Maior imagem aceita (o que cabe num slot e na memória do kernel).
pub const MAX_IMAGE: u64 = 64 * 1024 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    /// Não é uma sysimg (magic diferente).
    NotImage,
    /// Sysimg v1, sem assinatura.
    Unsigned,
    Malformed(&'static str),
    /// Assinada por uma chave que o kernel não conhece.
    UnknownKey,
    /// A assinatura não confere (cabeçalho alterado).
    BadSignature,
    /// O índice não bate com o hash do cabeçalho.
    IndexHash,
    /// Um arquivo não bate com o hash do índice.
    FileHash,
}

impl Error {
    pub fn message(self) -> &'static str {
        match self {
            Error::NotImage => "não é uma sysimg",
            Error::Unsigned => "sysimg v1 sem assinatura",
            Error::Malformed(m) => m,
            Error::UnknownKey => "assinada por uma chave desconhecida",
            Error::BadSignature => "assinatura inválida",
            Error::IndexHash => "índice não confere com o cabeçalho",
            Error::FileHash => "arquivo não confere com o índice",
        }
    }
}

/// Cabeçalho da imagem.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Header {
    pub count: u32,
    pub index_off: u64,
    pub index_len: u64,
    pub index_hash: [u8; 32],
    pub generation: u64,
    pub image_len: u64,
    pub key_id: [u8; 8],
    pub signature: [u8; 64],
}

fn u32_at(b: &[u8], at: usize) -> u32 {
    u32::from_le_bytes([b[at], b[at + 1], b[at + 2], b[at + 3]])
}

fn u64_at(b: &[u8], at: usize) -> u64 {
    let mut x = [0u8; 8];
    x.copy_from_slice(&b[at..at + 8]);
    u64::from_le_bytes(x)
}

impl Header {
    pub fn encode(&self) -> [u8; SECTOR] {
        let mut b = [0u8; SECTOR];
        b[..8].copy_from_slice(MAGIC);
        b[8..12].copy_from_slice(&VERSION.to_le_bytes());
        b[12..16].copy_from_slice(&self.count.to_le_bytes());
        b[16..24].copy_from_slice(&self.index_off.to_le_bytes());
        b[24..32].copy_from_slice(&self.index_len.to_le_bytes());
        b[32..64].copy_from_slice(&self.index_hash);
        b[64..72].copy_from_slice(&self.generation.to_le_bytes());
        b[72..80].copy_from_slice(&self.image_len.to_le_bytes());
        b[80..88].copy_from_slice(&self.key_id);
        b[128..192].copy_from_slice(&self.signature);
        b
    }

    /// Lê o cabeçalho (sem conferir a assinatura: ver [`verify_header`]).
    pub fn parse(b: &[u8]) -> Result<Header, Error> {
        if b.len() < SECTOR {
            return Err(Error::Malformed("cabeçalho curto"));
        }
        if &b[..8] == MAGIC_V1 {
            return Err(Error::Unsigned);
        }
        if &b[..8] != MAGIC {
            return Err(Error::NotImage);
        }
        if u32_at(b, 8) != VERSION {
            return Err(Error::Malformed("versão de sysimg não suportada"));
        }
        if b[88..SIGNED_LEN].iter().any(|&x| x != 0) {
            return Err(Error::Malformed("cabeçalho com campos reservados"));
        }
        let mut index_hash = [0u8; 32];
        index_hash.copy_from_slice(&b[32..64]);
        let mut key_id = [0u8; 8];
        key_id.copy_from_slice(&b[80..88]);
        let mut signature = [0u8; 64];
        signature.copy_from_slice(&b[128..192]);
        let h = Header {
            count: u32_at(b, 12),
            index_off: u64_at(b, 16),
            index_len: u64_at(b, 24),
            index_hash,
            generation: u64_at(b, 64),
            image_len: u64_at(b, 72),
            key_id,
            signature,
        };
        if h.index_len > MAX_INDEX {
            return Err(Error::Malformed("índice grande demais"));
        }
        if h.image_len > MAX_IMAGE || h.image_len < SECTOR as u64 {
            return Err(Error::Malformed("tamanho de imagem inválido"));
        }
        let index_end = h.index_off.checked_add(h.index_len);
        if h.index_off < SECTOR as u64 || index_end.is_none_or(|e| e > h.image_len) {
            return Err(Error::Malformed("índice fora da imagem"));
        }
        Ok(h)
    }
}

/// Identificador curto de uma chave pública.
pub fn key_id(public_key: &[u8; 32]) -> [u8; 8] {
    let d = Sha256::digest(public_key);
    let mut id = [0u8; 8];
    id.copy_from_slice(&d[..8]);
    id
}

/// Lê o cabeçalho e confere a assinatura com uma das `keys`.
pub fn verify_header(sector: &[u8], keys: &[[u8; 32]]) -> Result<Header, Error> {
    let h = Header::parse(sector)?;
    let key = keys
        .iter()
        .find(|k| key_id(k) == h.key_id)
        .ok_or(Error::UnknownKey)?;
    let pk = ed25519_compact::PublicKey::from_slice(key).map_err(|_| Error::UnknownKey)?;
    let sig =
        ed25519_compact::Signature::from_slice(&h.signature).map_err(|_| Error::BadSignature)?;
    pk.verify(&sector[..SIGNED_LEN], &sig)
        .map_err(|_| Error::BadSignature)?;
    Ok(h)
}

/// Confere o índice contra o cabeçalho e o lê.
pub fn verify_index(h: &Header, index: &[u8]) -> Result<Vec<Entry>, Error> {
    if index.len() as u64 != h.index_len {
        return Err(Error::Malformed("índice com tamanho errado"));
    }
    if Sha256::digest(index).as_slice() != h.index_hash {
        return Err(Error::IndexHash);
    }
    let entries = parse_index(index, h.count).map_err(Error::Malformed)?;
    for e in &entries {
        let end = e.offset.checked_add(e.len);
        if e.offset < h.index_off + h.index_len || end.is_none_or(|x| x > h.image_len) {
            return Err(Error::Malformed("arquivo fora da imagem"));
        }
    }
    Ok(entries)
}

/// Confere um arquivo contra a entrada do índice.
pub fn verify_file(e: &Entry, data: &[u8]) -> Result<(), Error> {
    if data.len() as u64 != e.len || Sha256::digest(data).as_slice() != e.hash {
        return Err(Error::FileHash);
    }
    Ok(())
}

/// Confere uma imagem inteira na memória: assinatura, índice e **todos** os
/// arquivos (o que se faz antes de instalar uma atualização).
pub fn verify_image(img: &[u8], keys: &[[u8; 32]]) -> Result<(Header, Vec<Entry>), Error> {
    let h = verify_header(
        img.get(..SECTOR).ok_or(Error::Malformed("imagem curta"))?,
        keys,
    )?;
    if (img.len() as u64) < h.image_len {
        return Err(Error::Malformed("imagem menor que o cabeçalho diz"));
    }
    let index = &img[h.index_off as usize..(h.index_off + h.index_len) as usize];
    let entries = verify_index(&h, index)?;
    for e in &entries {
        verify_file(e, &img[e.offset as usize..(e.offset + e.len) as usize])?;
    }
    Ok((h, entries))
}

/// Chave pública de uma semente ed25519.
pub fn public_key(seed: &[u8; 32]) -> [u8; 32] {
    let kp = ed25519_compact::KeyPair::from_seed(ed25519_compact::Seed::new(*seed));
    let mut pk = [0u8; 32];
    pk.copy_from_slice(kp.pk.as_ref());
    pk
}

/// Assina o cabeçalho com a chave da semente (preenche `key_id` e
/// `signature`).
#[cfg(feature = "sign")]
pub fn sign_header(h: &mut Header, seed: &[u8; 32]) {
    let kp = ed25519_compact::KeyPair::from_seed(ed25519_compact::Seed::new(*seed));
    let mut pk = [0u8; 32];
    pk.copy_from_slice(kp.pk.as_ref());
    h.key_id = key_id(&pk);
    h.signature = [0; 64];
    let bytes = h.encode();
    let sig = kp.sk.sign(&bytes[..SIGNED_LEN], None);
    h.signature.copy_from_slice(sig.as_ref());
}

/// Monta uma imagem assinada com `files` (caminho, conteúdo), já ordenados.
#[cfg(feature = "sign")]
pub fn build_image(files: &[(&str, &[u8])], generation: u64, seed: &[u8; 32]) -> Vec<u8> {
    let align = |n: u64| n.div_ceil(SECTOR as u64) * SECTOR as u64;
    let index_len: u64 = files
        .iter()
        .map(|(p, _)| 2 + p.len() as u64 + 8 + 8 + 32)
        .sum();
    let index_off = SECTOR as u64;
    let mut off = align(index_off + index_len);
    let mut entries = Vec::with_capacity(files.len());
    for (path, data) in files {
        let mut hash = [0u8; 32];
        hash.copy_from_slice(&Sha256::digest(data));
        entries.push(Entry {
            path: (*path).into(),
            offset: off,
            len: data.len() as u64,
            hash,
        });
        off = align(off + data.len().max(1) as u64);
    }
    let index = encode_index(&entries);
    let image_len = off.max(SECTOR as u64 * 8);
    let mut index_hash = [0u8; 32];
    index_hash.copy_from_slice(&Sha256::digest(&index));
    let mut h = Header {
        count: files.len() as u32,
        index_off,
        index_len: index.len() as u64,
        index_hash,
        generation,
        image_len,
        key_id: [0; 8],
        signature: [0; 64],
    };
    sign_header(&mut h, seed);
    let mut img = alloc::vec![0u8; image_len as usize];
    img[..SECTOR].copy_from_slice(&h.encode());
    img[index_off as usize..index_off as usize + index.len()].copy_from_slice(&index);
    for (e, (_, data)) in entries.iter().zip(files) {
        img[e.offset as usize..e.offset as usize + data.len()].copy_from_slice(data);
    }
    img
}
