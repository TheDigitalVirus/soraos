//! Passwords as they are stored: Argon2id, with a salt and the price it was made at.
//!
//! The text form is the one other systems use, so that their tools can check it:
//! `$argon2id$v=19$m=19456,t=2,p=1$<salt>$<tag>`, both in base64 without padding.
//!
//! Working memory is lent by the caller ([`Params::blocks`]) and comes back erased.

use core::fmt;

use sora_crypto::ct;
use sora_crypto::kdf::argon2::argon2id;
pub use sora_crypto::kdf::argon2::{Block, Params};
use sora_crypto::zeroize::Zeroizing;

pub const SALT_LEN: usize = 16;
const TAG_LEN: usize = 32;

/// What new passwords are stored with: 19 MiB, two passes (the first choice of OWASP's password
/// storage advice).
pub const DEFAULT: Params = match Params::new(19 * 1024, 2, 1) {
    Ok(p) => p,
    Err(_) => panic!(),
};

/// The dearest price accepted from a stored password: a damaged line must not take all the
/// memory, or a minute.
const MOST_KIB: u32 = 256 * 1024;
const MOST_PASSES: u32 = 16;
const MOST_LANES: u32 = 4;

/// The memory lent is smaller than the price asks for.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct TooLittleMemory;

/// A stored password.
#[derive(Clone)]
pub struct PasswordHash {
    params: Params,
    salt: [u8; SALT_LEN],
    tag: [u8; TAG_LEN],
}

impl PasswordHash {
    /// `salt` comes from the system's random generator, new for each password that is set.
    pub fn new(
        password: &[u8],
        params: Params,
        salt: [u8; SALT_LEN],
        memory: &mut [Block],
    ) -> Result<PasswordHash, TooLittleMemory> {
        let mut tag = [0; TAG_LEN];
        argon2id(&params, password, &salt, &mut tag, memory).map_err(|_| TooLittleMemory)?;
        Ok(PasswordHash { params, salt, tag })
    }

    /// Whether `password` is the one that was stored; how long it takes does not say how near
    /// it is.
    pub fn verify(&self, password: &[u8], memory: &mut [Block]) -> Result<bool, TooLittleMemory> {
        let mut tag = Zeroizing::new([0; TAG_LEN]);
        argon2id(&self.params, password, &self.salt, &mut *tag, memory)
            .map_err(|_| TooLittleMemory)?;
        Ok(ct::eq_bytes(&*tag, &self.tag).into_bool())
    }

    /// The price it was made at; also says how much memory [`verify`](Self::verify) needs.
    pub fn params(&self) -> Params {
        self.params
    }

    /// Reads the text form, and only as this library writes it: every other spelling is `None`.
    pub fn parse(text: &str) -> Option<PasswordHash> {
        let mut fields = text.strip_prefix("$argon2id$v=19$")?.split('$');
        let (price, salt, tag) = (fields.next()?, fields.next()?, fields.next()?);
        if fields.next().is_some() {
            return None;
        }
        let mut price = price.split(',');
        let mut number = |name: &str, most: u32| {
            let digits = price.next()?.strip_prefix(name)?;
            // (`parse` takes a plus sign and leading zeros too.)
            if !digits.bytes().all(|b| b.is_ascii_digit()) || digits.starts_with('0') {
                return None;
            }
            digits.parse().ok().filter(|n| *n <= most)
        };
        let memory = number("m=", MOST_KIB)?;
        let passes = number("t=", MOST_PASSES)?;
        let lanes = number("p=", MOST_LANES)?;
        if price.next().is_some() {
            return None;
        }
        Some(PasswordHash {
            params: Params::new(memory, passes, lanes).ok()?,
            salt: from_base64(salt)?,
            tag: from_base64(tag)?,
        })
    }
}

/// The text form.
impl fmt::Display for PasswordHash {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let p = &self.params;
        write!(
            f,
            "$argon2id$v=19$m={},t={},p={}$",
            p.memory_kib(),
            p.passes(),
            p.lanes()
        )?;
        to_base64(&self.salt, f)?;
        f.write_str("$")?;
        to_base64(&self.tag, f)
    }
}

/// Not the salt and the tag: with them passwords can be tried elsewhere.
impl fmt::Debug for PasswordHash {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "PasswordHash({:?}, ..)", self.params)
    }
}

const BASE64: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

fn to_base64(bytes: &[u8], f: &mut fmt::Formatter<'_>) -> fmt::Result {
    for three in bytes.chunks(3) {
        let at = |i: usize| three.get(i).copied().unwrap_or(0) as u32;
        let bits = at(0) << 16 | at(1) << 8 | at(2);
        for i in 0..=three.len() {
            let digit = BASE64[(bits >> (18 - 6 * i) & 63) as usize];
            fmt::Write::write_char(f, digit as char)?;
        }
    }
    Ok(())
}

/// Exactly `N` bytes, with the unused bits of the last digit zero.
fn from_base64<const N: usize>(text: &str) -> Option<[u8; N]> {
    if text.len() != (N * 8).div_ceil(6) {
        return None;
    }
    let mut out = [0; N];
    let (mut bits, mut count, mut n) = (0u32, 0, 0);
    for c in text.bytes() {
        let digit = BASE64.iter().position(|b| *b == c)? as u32;
        bits = bits << 6 | digit;
        count += 6;
        if count >= 8 {
            count -= 8;
            *out.get_mut(n)? = (bits >> count) as u8;
            bits &= (1 << count) - 1;
            n += 1;
        }
    }
    (bits == 0 && n == N).then_some(out)
}
