//! Carregador ELF64 x86-64 para processos de ring 3 (C5d-2).
//!
//! Aceita só **PIE estático** (`ET_DYN`, como o que o alvo
//! `x86_64-unknown-none` gera): os segmentos são montados num buffer a partir
//! de `USER_CODE` e as realocações `R_X86_64_RELATIVE` (RELA ou RELR) são
//! aplicadas antes de mapear. Qualquer outra realocação é rejeitada.

use alloc::vec;
use alloc::vec::Vec;

use super::{Image, USER_CODE, USER_HEAP_START};

const PT_LOAD: u32 = 1;
const PT_DYNAMIC: u32 = 2;
const PF_X: u32 = 1;
const PF_W: u32 = 2;
const ET_DYN: u16 = 3;
const EM_X86_64: u16 = 62;

const DT_NULL: i64 = 0;
const DT_RELA: i64 = 7;
const DT_RELASZ: i64 = 8;
const DT_RELAENT: i64 = 9;
const DT_RELRSZ: i64 = 35;
const DT_RELR: i64 = 36;
const R_X86_64_NONE: u32 = 0;
const R_X86_64_RELATIVE: u32 = 8;

/// Maior imagem aceita (do início do primeiro segmento ao fim do último).
/// A imagem inteira vira um buffer no heap do kernel (16–40 MiB): o limite
/// do espaço de endereçamento (`USER_HEAP_START - USER_CODE`, 128 GiB) seria
/// pânico por falta de memória (C10f: achado do fuzzer). O `appvm` tem ~1,5 MiB.
const MAX_SPAN: u64 = {
    let room = USER_HEAP_START - USER_CODE;
    let cap = 16 * 1024 * 1024;
    if room < cap { room } else { cap }
};

fn u16_at(b: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_le_bytes(b.get(at..at + 2)?.try_into().ok()?))
}
fn u32_at(b: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(b.get(at..at + 4)?.try_into().ok()?))
}
fn u64_at(b: &[u8], at: usize) -> Option<u64> {
    Some(u64::from_le_bytes(b.get(at..at + 8)?.try_into().ok()?))
}

struct Segment {
    offset: u64,
    vaddr: u64,
    filesz: u64,
    memsz: u64,
    writable: bool,
    exec: bool,
}

/// Monta a imagem de um ELF PIE estático, pronta para `spawn_image`.
pub fn load(elf: &[u8], stack_size: u64) -> Result<Image, &'static str> {
    let bad = "ELF malformado";
    if elf.get(..4) != Some(b"\x7fELF") || elf.get(4) != Some(&2) || elf.get(5) != Some(&1) {
        return Err("não é um ELF64 little-endian");
    }
    if u16_at(elf, 16).ok_or(bad)? != ET_DYN {
        return Err("só PIE estático (ET_DYN) é suportado");
    }
    if u16_at(elf, 18).ok_or(bad)? != EM_X86_64 {
        return Err("ELF não é x86-64");
    }
    let entry = u64_at(elf, 24).ok_or(bad)?;
    let phoff = u64_at(elf, 32).ok_or(bad)? as usize;
    let phentsize = u16_at(elf, 54).ok_or(bad)? as usize;
    let phnum = u16_at(elf, 56).ok_or(bad)? as usize;
    if phentsize < 56 {
        return Err(bad);
    }

    let mut segments = Vec::new();
    let mut dynamic = None;
    for i in 0..phnum {
        let ph = phoff + i * phentsize;
        let kind = u32_at(elf, ph).ok_or(bad)?;
        let flags = u32_at(elf, ph + 4).ok_or(bad)?;
        let seg = Segment {
            offset: u64_at(elf, ph + 8).ok_or(bad)?,
            vaddr: u64_at(elf, ph + 16).ok_or(bad)?,
            filesz: u64_at(elf, ph + 32).ok_or(bad)?,
            memsz: u64_at(elf, ph + 40).ok_or(bad)?,
            writable: flags & PF_W != 0,
            exec: flags & PF_X != 0,
        };
        match kind {
            PT_LOAD => {
                if seg.filesz > seg.memsz
                    || seg
                        .offset
                        .checked_add(seg.filesz)
                        .is_none_or(|e| e > elf.len() as u64)
                {
                    return Err(bad);
                }
                segments.push(seg);
            }
            PT_DYNAMIC => dynamic = Some(seg),
            _ => {}
        }
    }
    if segments.is_empty() {
        return Err("ELF sem segmentos carregáveis");
    }

    // Monta todos os segmentos num buffer: o deslocamento 0 é `USER_CODE`.
    let span = segments
        .iter()
        .map(|s| s.vaddr.checked_add(s.memsz))
        .try_fold(0u64, |acc, e| e.map(|e| acc.max(e)))
        .ok_or(bad)?;
    if span == 0 || span > MAX_SPAN || entry >= span {
        return Err("imagem ELF grande demais ou entrada inválida");
    }
    let pages = span.div_ceil(4096) as usize;
    let mut bytes = vec![0u8; pages * 4096];
    let mut writable = vec![false; pages];
    let mut exec = vec![false; pages];
    for s in &segments {
        if s.memsz == 0 {
            // Segmento vazio: não ocupa página nenhuma (C10f: com `vaddr` no
            // fim da imagem, a conta abaixo passava do último índice).
            continue;
        }
        let (dst, src) = (s.vaddr as usize, s.offset as usize);
        bytes[dst..dst + s.filesz as usize].copy_from_slice(&elf[src..src + s.filesz as usize]);
        let first = (s.vaddr / 4096) as usize;
        let last = ((s.vaddr + s.memsz.max(1) - 1) / 4096) as usize;
        for w in &mut writable[first..=last] {
            *w |= s.writable;
        }
        for x in &mut exec[first..=last] {
            *x |= s.exec;
        }
    }
    // W^X (C10d): uma página não pode ser gravável e executável.
    if writable.iter().zip(&exec).any(|(&w, &x)| w && x) {
        return Err("ELF viola W^X (página gravável e executável)");
    }

    if let Some(d) = dynamic {
        relocate(&mut bytes, &d)?;
    }

    Ok(Image {
        bytes,
        writable,
        exec,
        entry: USER_CODE + entry,
        stack_size,
    })
}

/// Aplica as realocações relativas (somar `USER_CODE`).
fn relocate(img: &mut [u8], dynamic: &Segment) -> Result<(), &'static str> {
    let bad = "seção dinâmica malformada";
    let (mut rela, mut relasz, mut relaent, mut relr, mut relrsz) = (0, 0, 24, 0, 0);
    let mut at = dynamic.vaddr as usize;
    let end = at + dynamic.memsz as usize;
    while at + 16 <= end {
        let tag = u64_at(img, at).ok_or(bad)? as i64;
        let val = u64_at(img, at + 8).ok_or(bad)?;
        match tag {
            DT_NULL => break,
            DT_RELA => rela = val,
            DT_RELASZ => relasz = val,
            DT_RELAENT => relaent = val,
            DT_RELR => relr = val,
            DT_RELRSZ => relrsz = val,
            _ => {}
        }
        at += 16;
    }

    let add_base = |img: &mut [u8], off: u64, value: u64| -> Result<(), &'static str> {
        let o = off as usize;
        let slot = img.get_mut(o..o + 8).ok_or("realocação fora da imagem")?;
        slot.copy_from_slice(&(USER_CODE.wrapping_add(value)).to_le_bytes());
        Ok(())
    };

    if relasz > 0 {
        if relaent < 24 {
            return Err(bad);
        }
        for i in 0..relasz / relaent {
            let e = (rela + i * relaent) as usize;
            let offset = u64_at(img, e).ok_or(bad)?;
            let info = u64_at(img, e + 8).ok_or(bad)?;
            let addend = u64_at(img, e + 16).ok_or(bad)?;
            match info as u32 {
                R_X86_64_NONE => {}
                R_X86_64_RELATIVE => add_base(img, offset, addend)?,
                _ => return Err("realocação não suportada (só R_X86_64_RELATIVE)"),
            }
        }
    }

    // RELR: lista compacta de realocações relativas (endereço + bitmaps).
    let mut base_addr = 0u64;
    for i in 0..relrsz / 8 {
        let entry = u64_at(img, (relr + i * 8) as usize).ok_or(bad)?;
        if entry & 1 == 0 {
            let v = u64_at(img, entry as usize).ok_or(bad)?;
            add_base(img, entry, v)?;
            base_addr = entry + 8;
        } else {
            for bit in 1..64 {
                if entry & (1 << bit) != 0 {
                    let off = base_addr + (bit - 1) * 8;
                    let v = u64_at(img, off as usize).ok_or(bad)?;
                    add_base(img, off, v)?;
                }
            }
            base_addr += 63 * 8;
        }
    }
    Ok(())
}
