//! PBKDF2 (RFC 8018 section 5.2) with HMAC, for WPA2's passphrase (HMAC-SHA-1, 4096
//! rounds, the SSID as salt). Not a way to store passwords: it is cheap to try in bulk.

use crate::hash::Hash;
use crate::mac::Hmac;
use crate::zeroize::Zeroize;

/// Fills `out` from `password` and `salt`; `rounds` of 0 counts as 1.
pub fn pbkdf2<H: Hash>(password: &[u8], salt: &[u8], rounds: u32, out: &mut [u8]) {
    let keyed = Hmac::<H>::new(password);
    for (i, block) in out.chunks_mut(H::OUTPUT_LEN).enumerate() {
        let mut first = keyed.clone();
        first.update(salt);
        first.update(&(i as u32 + 1).to_be_bytes());
        let mut u = first.finalize().into_bytes();
        let mut sum = u;
        for _ in 1..rounds {
            let mut next = keyed.clone();
            next.update(u.as_ref());
            u = next.finalize().into_bytes();
            for (s, v) in sum.as_mut().iter_mut().zip(u.as_ref()) {
                *s ^= v;
            }
        }
        block.copy_from_slice(&sum.as_ref()[..block.len()]);
        u.zeroize();
        sum.zeroize();
    }
}
