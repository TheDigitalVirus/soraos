//! The AES key wrap (RFC 3394) with a 128-bit key-encryption key: how a WPA2 access point
//! sends the group key.

use super::Aes128;
use crate::ct;
use crate::error::{Error, Result};
use crate::zeroize::Zeroize;

const CHECK: [u8; 8] = [0xa6; 8];

fn step(kek: &Aes128, a: &mut [u8; 8], r: &mut [u8], t: u64, unwrapping: bool) {
    let mut b = [0u8; 16];
    b[..8].copy_from_slice(a);
    b[8..].copy_from_slice(r);
    let t = t.to_be_bytes();
    if unwrapping {
        for (x, y) in b[..8].iter_mut().zip(t) {
            *x ^= y;
        }
        kek.decrypt_block(&mut b);
    } else {
        kek.encrypt_block(&mut b);
        for (x, y) in b[..8].iter_mut().zip(t) {
            *x ^= y;
        }
    }
    a.copy_from_slice(&b[..8]);
    r.copy_from_slice(&b[8..]);
    b.zeroize();
}

/// Wraps `plain` (at least 16 bytes, a multiple of 8) into `out`; returns its length (8
/// more).
pub fn wrap(kek: &Aes128, plain: &[u8], out: &mut [u8]) -> Result<usize> {
    let len = plain.len();
    if len < 16 || !len.is_multiple_of(8) || out.len() < len + 8 {
        return Err(Error::InvalidLength);
    }
    let n = len / 8;
    let mut a = CHECK;
    out[8..len + 8].copy_from_slice(plain);
    for j in 0..6 {
        for (i, r) in out[8..len + 8]
            .as_chunks_mut::<8>()
            .0
            .iter_mut()
            .enumerate()
        {
            step(kek, &mut a, r, (n * j + i + 1) as u64, false);
        }
    }
    out[..8].copy_from_slice(&a);
    Ok(len + 8)
}

/// Unwraps into `out`; returns the key data's length (8 less). If the check fails, what was
/// written to `out` is erased.
pub fn unwrap(kek: &Aes128, wrapped: &[u8], out: &mut [u8]) -> Result<usize> {
    let len = wrapped.len().saturating_sub(8);
    if len < 16 || !len.is_multiple_of(8) || out.len() < len {
        return Err(Error::InvalidLength);
    }
    let n = len / 8;
    let mut a = [0u8; 8];
    a.copy_from_slice(&wrapped[..8]);
    let out = &mut out[..len];
    out.copy_from_slice(&wrapped[8..]);
    for j in (0..6).rev() {
        for (i, r) in out.as_chunks_mut::<8>().0.iter_mut().enumerate().rev() {
            step(kek, &mut a, r, (n * j + i + 1) as u64, true);
        }
    }
    if ct::eq_bytes(&a, &CHECK).into_bool() {
        Ok(len)
    } else {
        out.zeroize();
        Err(Error::AuthenticationFailed)
    }
}
