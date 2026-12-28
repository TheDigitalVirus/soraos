//! EAPOL-Key messages (IEEE 802.11 12.7.2), descriptor version 2: HMAC-SHA-1 and AES key wrap.

use alloc::vec::Vec;

/// Bits of the key information field.
pub const VERSION_MASK: u16 = 0x0007;
pub const VERSION_AES: u16 = 2;
pub const PAIRWISE: u16 = 0x0008;
pub const INSTALL: u16 = 0x0040;
pub const ACK: u16 = 0x0080;
pub const MIC: u16 = 0x0100;
pub const SECURE: u16 = 0x0200;
pub const ERROR: u16 = 0x0400;
pub const REQUEST: u16 = 0x0800;
pub const ENCRYPTED: u16 = 0x1000;

const DESCRIPTOR_RSN: u8 = 2;
/// Where the MIC lies in the whole message.
pub const MIC_AT: core::ops::Range<usize> = 81..97;
const FIXED: usize = 99;

#[derive(Clone, Copy, Debug)]
pub struct KeyFrame<'a> {
    pub info: u16,
    pub key_len: u16,
    pub replay: u64,
    pub nonce: &'a [u8; 32],
    pub rsc: &'a [u8; 8],
    pub mic: &'a [u8; 16],
    pub data: &'a [u8],
    /// The message from the EAPOL header to the end of the key data, which the MIC covers
    /// (whatever follows it in the frame is padding).
    pub whole: &'a [u8],
}

impl<'a> KeyFrame<'a> {
    pub fn parse(b: &'a [u8]) -> Option<KeyFrame<'a>> {
        let head = b.first_chunk::<4>()?;
        // Version (1 to 3), packet type Key.
        if head[1] != 3 {
            return None;
        }
        let whole = b.get(..4 + usize::from(u16::from_be_bytes([head[2], head[3]])))?;
        let fixed = whole.first_chunk::<FIXED>()?;
        if fixed[4] != DESCRIPTOR_RSN {
            return None;
        }
        let data_len = usize::from(u16::from_be_bytes([fixed[97], fixed[98]]));
        Some(KeyFrame {
            info: u16::from_be_bytes([fixed[5], fixed[6]]),
            key_len: u16::from_be_bytes([fixed[7], fixed[8]]),
            replay: u64::from_be_bytes(*whole[9..17].first_chunk()?),
            nonce: whole[17..49].first_chunk()?,
            rsc: whole[65..73].first_chunk()?,
            mic: whole[MIC_AT].first_chunk()?,
            data: whole.get(FIXED..FIXED + data_len)?,
            whole,
        })
    }
}

/// A message with the MIC field still zero.
pub fn build(info: u16, key_len: u16, replay: u64, nonce: &[u8; 32], data: &[u8]) -> Vec<u8> {
    let mut b = Vec::with_capacity(FIXED + data.len());
    b.extend_from_slice(&[2, 3]);
    b.extend_from_slice(&((FIXED - 4 + data.len()) as u16).to_be_bytes());
    b.push(DESCRIPTOR_RSN);
    b.extend_from_slice(&info.to_be_bytes());
    b.extend_from_slice(&key_len.to_be_bytes());
    b.extend_from_slice(&replay.to_be_bytes());
    b.extend_from_slice(nonce);
    // IV, RSC, identifier, MIC.
    b.resize(FIXED - 2, 0);
    b.extend_from_slice(&(data.len() as u16).to_be_bytes());
    b.extend_from_slice(data);
    b
}
