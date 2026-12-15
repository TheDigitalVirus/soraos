//! Conversão entre nomes legíveis e o formato 8.3 de 11 bytes.

use alloc::string::String;

use crate::{Error, Result};

fn valid_char(c: u8) -> bool {
    c.is_ascii_uppercase() || c.is_ascii_digit() || b"!#$%&'()-@^_`{}~".contains(&c)
}

/// `"Motd.txt"` → `b"MOTD    TXT"`. Rejeita nomes que não cabem em 8.3.
pub fn to_83(s: &str) -> Result<[u8; 11]> {
    if s.is_empty() || s == "." || s == ".." {
        return Err(Error::InvalidName);
    }
    let (base, ext) = match s.rfind('.') {
        Some(0) => return Err(Error::InvalidName),
        Some(i) => (&s[..i], &s[i + 1..]),
        None => (s, ""),
    };
    if base.is_empty() || base.len() > 8 || ext.len() > 3 {
        return Err(Error::InvalidName);
    }
    let mut out = [b' '; 11];
    for (dst, src) in out[..8].iter_mut().zip(base.bytes()) {
        *dst = src.to_ascii_uppercase();
    }
    for (dst, src) in out[8..].iter_mut().zip(ext.bytes()) {
        *dst = src.to_ascii_uppercase();
    }
    let used = out[..base.len()].iter().chain(&out[8..8 + ext.len()]);
    if !used.copied().all(valid_char) {
        return Err(Error::InvalidName);
    }
    Ok(out)
}

/// Nome 8.3 de substituição para um nome longo (`"kernel-x86_64"` → `KERNEL~1`), que não esteja em
/// `taken` (nomes 8.3 do diretório, em minúsculas como em [`from_83`]).
pub(crate) fn alias_83(long: &str, taken: &[String]) -> Result<[u8; 11]> {
    let (base, ext) = match long.rfind('.') {
        Some(i) if i > 0 => (&long[..i], &long[i + 1..]),
        _ => (long, ""),
    };
    let clean = |s: &str, max: usize| -> String {
        s.bytes()
            .map(|b| b.to_ascii_uppercase())
            .filter(|b| valid_char(*b))
            .take(max)
            .map(char::from)
            .collect()
    };
    let base = clean(base, 8);
    let base = if base.is_empty() {
        String::from("FILE")
    } else {
        base
    };
    let ext = clean(ext, 3);
    for n in 1..=999_999u32 {
        let tail = alloc::format!("~{n}");
        let keep = 8usize.saturating_sub(tail.len()).min(base.len());
        let mut cand = String::from(&base[..keep]);
        cand.push_str(&tail);
        let raw = to_83(&if ext.is_empty() {
            cand.clone()
        } else {
            alloc::format!("{cand}.{ext}")
        })?;
        if !taken.iter().any(|t| *t == from_83(&raw)) {
            return Ok(raw);
        }
    }
    Err(Error::InvalidName)
}

/// `b"MOTD    TXT"` → `"motd.txt"`.
pub fn from_83(raw: &[u8; 11]) -> String {
    let base = core::str::from_utf8(&raw[..8]).unwrap_or("?").trim_end();
    let ext = core::str::from_utf8(&raw[8..]).unwrap_or("").trim_end();
    let mut s = String::from(base);
    if !ext.is_empty() {
        s.push('.');
        s.push_str(ext);
    }
    s.make_ascii_lowercase();
    s
}
