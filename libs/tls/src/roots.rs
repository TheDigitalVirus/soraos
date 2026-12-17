//! `roots.bin`: âncoras de confiança (CAs raiz) em um formato simples, gerado pelo `xtask` e lido
//! pelo `curl`/`wget` em `/etc/ssl/roots.bin`.
//!
//! ```text
//! "SORAROOT" | versão u8 (=1) | quantidade u32 LE
//! por âncora: subject, spki, name_constraints  — cada campo: tamanho u32 LE + bytes
//!             (name_constraints de tamanho 0 = nenhum)
//! ```
//!
//! O leitor aceita no máximo [`MAX_ANCHORS`] âncoras e campos de até [`MAX_FIELD`] bytes, e recusa
//! arquivo com bytes sobrando: é entrada externa (fuzz em `fuzz/`).

use alloc::vec::Vec;

use rustls::pki_types::{Der, TrustAnchor};

pub const MAGIC: &[u8; 8] = b"SORAROOT";
pub const VERSION: u8 = 1;
pub const MAX_ANCHORS: usize = 1024;
pub const MAX_FIELD: usize = 64 * 1024;

fn u32_at(b: &[u8], pos: &mut usize) -> Option<usize> {
    let v = u32::from_le_bytes(b.get(*pos..*pos + 4)?.try_into().ok()?);
    *pos += 4;
    usize::try_from(v).ok()
}

fn field<'a>(b: &'a [u8], pos: &mut usize) -> Option<&'a [u8]> {
    let n = u32_at(b, pos)?;
    if n > MAX_FIELD {
        return None;
    }
    let s = b.get(*pos..pos.checked_add(n)?)?;
    *pos += n;
    Some(s)
}

/// Lê as âncoras; `None` se o arquivo estiver malformado ou fora dos limites.
pub fn parse(data: &[u8]) -> Option<Vec<TrustAnchor<'static>>> {
    if data.get(..8)? != MAGIC || *data.get(8)? != VERSION {
        return None;
    }
    let mut pos = 9;
    let count = u32_at(data, &mut pos)?;
    if count > MAX_ANCHORS {
        return None;
    }
    let mut out = Vec::with_capacity(count);
    for _ in 0..count {
        let subject = field(data, &mut pos)?;
        let spki = field(data, &mut pos)?;
        let nc = field(data, &mut pos)?;
        if subject.is_empty() || spki.is_empty() {
            return None;
        }
        out.push(
            TrustAnchor {
                subject: Der::from_slice(subject),
                subject_public_key_info: Der::from_slice(spki),
                name_constraints: (!nc.is_empty()).then(|| Der::from_slice(nc)),
            }
            .to_owned(),
        );
    }
    (pos == data.len()).then_some(out)
}

/// Escreve `roots.bin` (usado pelo `xtask`).
pub fn encode(anchors: &[TrustAnchor<'_>]) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(MAGIC);
    out.push(VERSION);
    out.extend_from_slice(&(anchors.len() as u32).to_le_bytes());
    for a in anchors {
        let nc: &[u8] = a.name_constraints.as_ref().map_or(&[], |d| d.as_ref());
        for f in [a.subject.as_ref(), a.subject_public_key_info.as_ref(), nc] {
            out.extend_from_slice(&(f.len() as u32).to_le_bytes());
            out.extend_from_slice(f);
        }
    }
    out
}
