//! Which network to join: `wifi.conf` (`ssid = name`, `key = passphrase`, one per line, `#`
//! comments) and, over it, the boot arguments `wifi.ssid=` and `wifi.key=`, where `%20`
//! stands for a space (any byte can be written `%xx`).

use alloc::vec::Vec;

/// The longest name of a network.
const MAX_SSID: usize = 32;
/// The longest passphrase (64 hexadecimal digits are a key).
const MAX_KEY: usize = 64;

#[derive(Clone, PartialEq, Eq, Default)]
pub struct Config {
    pub ssid: Vec<u8>,
    /// `None` for an open network.
    pub key: Option<Vec<u8>>,
}

fn unescape(value: &str) -> Vec<u8> {
    let mut out = Vec::with_capacity(value.len());
    let mut rest = value.as_bytes();
    while let Some((&first, after)) = rest.split_first() {
        let digit = |b: u8| (b as char).to_digit(16);
        match (first, after) {
            (b'%', [a, b, tail @ ..]) if digit(*a).is_some() && digit(*b).is_some() => {
                out.push((digit(*a).unwrap_or(0) * 16 + digit(*b).unwrap_or(0)) as u8);
                rest = tail;
            }
            _ => {
                out.push(first);
                rest = after;
            }
        }
    }
    out
}

/// `None` when no usable network is named. A name or a passphrase that is too long is not cut:
/// it counts as not given.
pub fn parse(file: &str, boot: &str) -> Option<Config> {
    let mut ssid = None;
    let mut key = None;
    for line in file.lines() {
        let line = line.trim();
        if line.starts_with('#') {
            continue;
        }
        let Some((name, value)) = line.split_once('=') else {
            continue;
        };
        let value = value.trim().as_bytes().to_vec();
        match name.trim() {
            "ssid" => ssid = Some(value),
            "key" => key = Some(value),
            _ => {}
        }
    }
    for token in boot.split_whitespace() {
        match token.split_once('=') {
            Some(("wifi.ssid", v)) => {
                // Another network: the file's passphrase is not for it.
                let v = unescape(v);
                if ssid.as_ref() != Some(&v) {
                    key = None;
                }
                ssid = Some(v);
            }
            Some(("wifi.key", v)) => key = Some(unescape(v)),
            _ => {}
        }
    }
    let ssid = ssid.filter(|s| !s.is_empty() && s.len() <= MAX_SSID)?;
    let key = match key {
        Some(k) if k.len() > MAX_KEY => return None,
        k => k.filter(|k| !k.is_empty()),
    };
    Some(Config { ssid, key })
}
