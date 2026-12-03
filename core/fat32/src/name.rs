//! Conversão entre nomes legíveis e o formato 8.3 de 11 bytes.

use alloc::string::String;

use crate::{Error, Result};

fn valid_char(c: u8) -> bool {
    c.is_ascii_uppercase()
        || c.is_ascii_digit()
        || b"!#$%&'()-@^_`{}~".contains(&c)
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
