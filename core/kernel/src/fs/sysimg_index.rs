//! Índice da `sysimg` (parte pura do parser, sem E/S nem hash).
//!
//! Fica num arquivo próprio, sem dependências do kernel, para o fuzzer da
//! C10f (`fuzz/`) incluir o mesmo código (`#[path]`). O `count` vem do
//! cabeçalho, que **não** é coberto pelo hash do índice: nada aqui pode
//! confiar nele para reservar memória.

use alloc::string::String;
use alloc::vec::Vec;

/// Bytes mínimos de uma entrada (`path_len` + `offset` + `len` + hash).
const MIN_ENTRY: usize = 2 + 8 + 8 + 32;

#[derive(Debug, Clone)]
pub struct Entry {
    pub path: String,
    pub offset: u64,
    pub len: u64,
    pub hash: [u8; 32],
}

fn u16_at(b: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_le_bytes(
        b.get(at..at.checked_add(2)?)?.try_into().ok()?,
    ))
}

fn u64_at(b: &[u8], at: usize) -> Option<u64> {
    Some(u64::from_le_bytes(
        b.get(at..at.checked_add(8)?)?.try_into().ok()?,
    ))
}

/// Lê `count` entradas de `raw`. Erro se faltar ou sobrar dado.
pub fn parse_index(raw: &[u8], count: u32) -> Result<Vec<Entry>, &'static str> {
    let bad = "índice malformado";
    // Reserva pelo que cabe nos bytes, não pelo `count` do cabeçalho.
    let mut entries = Vec::with_capacity((count as usize).min(raw.len() / MIN_ENTRY));
    let mut at = 0usize;
    for _ in 0..count {
        let plen = u16_at(raw, at).ok_or(bad)? as usize;
        at += 2;
        let path = core::str::from_utf8(raw.get(at..at + plen).ok_or(bad)?)
            .map_err(|_| bad)?
            .into();
        at += plen;
        let offset = u64_at(raw, at).ok_or(bad)?;
        let len = u64_at(raw, at + 8).ok_or(bad)?;
        let hash = raw
            .get(at + 16..at + 48)
            .ok_or(bad)?
            .try_into()
            .map_err(|_| bad)?;
        at += 48;
        entries.push(Entry {
            path,
            offset,
            len,
            hash,
        });
    }
    if at != raw.len() {
        return Err("índice com bytes sobrando");
    }
    Ok(entries)
}
