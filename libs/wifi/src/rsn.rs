//! The RSN element (IEEE 802.11 9.4.2.24) and what a network's security means for us.

use alloc::vec::Vec;

pub const ELEMENT: u8 = 48;

const CCMP: [u8; 4] = [0x00, 0x0f, 0xac, 4];
const AKM_8021X: [u8; 4] = [0x00, 0x0f, 0xac, 1];
const AKM_PSK: [u8; 4] = [0x00, 0x0f, 0xac, 2];
const AKM_8021X_SHA256: [u8; 4] = [0x00, 0x0f, 0xac, 5];
const AKM_SAE: [u8; 4] = [0x00, 0x0f, 0xac, 8];
/// Management frame protection is required (capabilities bit 6).
const MFP_REQUIRED: u16 = 1 << 6;

/// Our element: CCMP for both, a pre-shared key, no capabilities.
pub const OURS: [u8; 22] = [
    ELEMENT, 20, 1, 0, 0x00, 0x0f, 0xac, 4, 1, 0, 0x00, 0x0f, 0xac, 4, 1, 0, 0x00, 0x0f, 0xac, 2,
    0, 0,
];

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Security {
    Open,
    Wep,
    /// WPA (version 1) only.
    Wpa,
    /// WPA2-Personal with CCMP: what we join.
    Wpa2,
    /// WPA2-Personal that uses TKIP for the group or for every pair.
    Wpa2Tkip,
    /// WPA3 (SAE) only.
    Wpa3,
    Enterprise,
    /// Needs management frame protection, or something else we do not know.
    Other,
}

/// Reads a list of 4-byte suites behind its count. Returns the list and the rest.
fn suites(b: &[u8]) -> Option<(Vec<[u8; 4]>, &[u8])> {
    let (count, rest) = b.split_first_chunk::<2>()?;
    let len = usize::from(u16::from_le_bytes(*count)) * 4;
    let list = rest.get(..len)?;
    Some((list.as_chunks::<4>().0.to_vec(), &rest[len..]))
}

/// What the body of an RSN element (without id and length) asks for. An element that stops
/// early means the defaults (CCMP and 802.1X), as the standard says; a damaged one is
/// [`Security::Other`].
pub fn classify(body: &[u8]) -> Security {
    parse(body).unwrap_or(Security::Other)
}

fn parse(body: &[u8]) -> Option<Security> {
    let (version, rest) = body.split_first_chunk::<2>()?;
    if u16::from_le_bytes(*version) != 1 {
        return None;
    }
    let mut group = CCMP;
    let mut pairwise = alloc::vec![CCMP];
    let mut akm = alloc::vec![AKM_8021X];
    let mut capabilities = 0;
    if let Some((g, rest)) = rest.split_first_chunk::<4>() {
        group = *g;
        if !rest.is_empty() {
            let (list, rest) = suites(rest)?;
            pairwise = list;
            if !rest.is_empty() {
                let (list, rest) = suites(rest)?;
                akm = list;
                if let Some(c) = rest.first_chunk::<2>() {
                    capabilities = u16::from_le_bytes(*c);
                }
            }
        }
    } else if !rest.is_empty() {
        return None;
    }
    Some(if akm.contains(&AKM_PSK) {
        if capabilities & MFP_REQUIRED != 0 {
            Security::Other
        } else if group == CCMP && pairwise.contains(&CCMP) {
            Security::Wpa2
        } else {
            Security::Wpa2Tkip
        }
    } else if akm.contains(&AKM_SAE) {
        Security::Wpa3
    } else if akm.contains(&AKM_8021X) || akm.contains(&AKM_8021X_SHA256) {
        Security::Enterprise
    } else {
        Security::Other
    })
}
