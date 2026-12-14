//! Leitura mínima do formato binário de componentes WebAssembly.
//!
//! Só o necessário para achar o módulo core principal: percorre as seções do
//! componente e devolve o módulo core (seção id 1) que exporta `run`.
//! Um módulo core puro (sem componente) também é aceito.

const MAGIC: &[u8; 4] = b"\0asm";
const CORE_VERSION: [u8; 4] = [0x01, 0x00, 0x00, 0x00];
const COMPONENT_VERSION: [u8; 4] = [0x0d, 0x00, 0x01, 0x00];
const SECTION_CORE_MODULE: u8 = 1;
const SECTION_EXPORT: u8 = 7; // em módulos core

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExtractError {
    NotWasm,
    UnknownVersion,
    Malformed,
    NoRunExport,
}

fn leb_u32(b: &[u8], at: &mut usize) -> Result<u32, ExtractError> {
    let mut result = 0u32;
    for shift in (0..35).step_by(7) {
        let byte = *b.get(*at).ok_or(ExtractError::Malformed)?;
        *at += 1;
        result |= ((byte & 0x7F) as u32) << shift;
        if byte & 0x80 == 0 {
            return Ok(result);
        }
    }
    Err(ExtractError::Malformed)
}

/// Itera as seções (id, conteúdo) de um binário wasm a partir do byte 8.
fn sections(b: &[u8]) -> impl Iterator<Item = Result<(u8, &[u8]), ExtractError>> + '_ {
    let mut at = 8;
    core::iter::from_fn(move || {
        if at >= b.len() {
            return None;
        }
        let id = b[at];
        at += 1;
        let item = leb_u32(b, &mut at).and_then(|len| {
            let end = at
                .checked_add(len as usize)
                .ok_or(ExtractError::Malformed)?;
            let body = b.get(at..end).ok_or(ExtractError::Malformed)?;
            at = end;
            Ok((id, body))
        });
        if item.is_err() {
            at = b.len(); // para a iteração
        }
        Some(item)
    })
}

/// O módulo core exporta uma função chamada `run`?
fn exports_run(module: &[u8]) -> Result<bool, ExtractError> {
    for section in sections(module) {
        let (id, body) = section?;
        if id != SECTION_EXPORT {
            continue;
        }
        let mut at = 0;
        let count = leb_u32(body, &mut at)?;
        for _ in 0..count {
            let len = leb_u32(body, &mut at)? as usize;
            let name = body.get(at..at + len).ok_or(ExtractError::Malformed)?;
            at += len;
            let kind = *body.get(at).ok_or(ExtractError::Malformed)?;
            at += 1;
            leb_u32(body, &mut at)?; // índice
            if name == b"run" && kind == 0x00 {
                return Ok(true);
            }
        }
    }
    Ok(false)
}

/// Devolve os bytes do módulo core principal (o que exporta `run`).
pub fn main_module(wasm: &[u8]) -> Result<&[u8], ExtractError> {
    if wasm.len() < 8 || &wasm[..4] != MAGIC {
        return Err(ExtractError::NotWasm);
    }
    let version: [u8; 4] = wasm[4..8].try_into().map_err(|_| ExtractError::NotWasm)?;
    if version == CORE_VERSION {
        return Ok(wasm);
    }
    if version != COMPONENT_VERSION {
        return Err(ExtractError::UnknownVersion);
    }
    for section in sections(wasm) {
        let (id, body) = section?;
        if id == SECTION_CORE_MODULE
            && body.get(..8).is_some_and(|h| h[..4] == *MAGIC)
            && exports_run(body)?
        {
            return Ok(body);
        }
    }
    Err(ExtractError::NoRunExport)
}
