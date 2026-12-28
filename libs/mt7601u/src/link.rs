//! Joining a network: the access point the chip listens to, the keys its hardware encrypts
//! with, and the frames that go out. Adapted from the same OpenBSD driver as the rest (and
//! its FreeBSD port, ISC); Linux's `mt7601u` was consulted for the layout of the keys and of
//! the transmit descriptor (no code taken).

use crate::{Bus, Error, Radio, write32};

const BCN_TIME_CFG: u16 = 0x1114;
const MAC_BSSID: u16 = 0x1010;
const LG_FBK_CFG0: u16 = 0x135c;
const LG_FBK_CFG1: u16 = 0x1360;
const RX_FILTER: u16 = 0x1400;
const WCID_ENTRY: u16 = 0x1800;
const PKEY: u16 = 0x8000;
const IVEIV: u16 = 0xa000;
const WCID_ATTR: u16 = 0xa800;
const SKEY: u16 = 0xac00;
const SKEY_MODE: u16 = 0xb000;

/// The chip's entry for the access point; entry 0 is nobody.
const AP: u16 = 1;
const CCMP: u32 = 4;
/// What every entry holds without a key.
const NO_KEY: u32 = 1;
const PAIRWISE: u32 = 1;

/// Longest 802.11 frame sent: header and an Ethernet payload.
pub const MAX_FRAME: usize = 1600;
/// Room [`transmit`] needs: two descriptors, the frame, padding and the trailer.
pub const TX_BUFFER: usize = 4 + 20 + MAX_FRAME + 4 + 4;

/// The filter of a search: everything that arrived whole, control frames aside.
pub(crate) const FILTER_SEARCH: u32 = 1 | 1 << 1 | 1 << 4 | 0x1ff00;
/// Joined: frames for other stations stay out too.
const FILTER_JOINED: u32 = FILTER_SEARCH | 1 << 2;

/// Rate words: CCK 1 Mbit/s for what must arrive, OFDM 12 Mbit/s for data (the chip falls
/// back to lower ones on its own).
const RATE_SLOW: u16 = 0;
const RATE_DATA: u16 = 1 << 14 | 2;

/// Writes `frame` as the chip takes it from the data endpoint into `out` and returns the
/// length, or `None` if it is no frame that can be sent. `protect`: the chip encrypts it with
/// the pairwise key. `slow`: at the lowest rate (management and the handshake).
pub fn transmit(frame: &[u8], protect: bool, slow: bool, out: &mut [u8]) -> Option<usize> {
    const TXWI: usize = 20;
    // Three addresses and the sequence: what the stations here send.
    if !(24..=MAX_FRAME).contains(&frame.len()) {
        return None;
    }
    let body = TXWI + frame.len().next_multiple_of(4);
    let total = 4 + body + 4;
    let out = out.get_mut(..total)?;
    out.fill(0);
    let unicast = frame[4] & 1 == 0;
    let slow = slow || !unicast;
    // The descriptor of the transfer: a packet for the air, on the EDCA queue; without a key
    // of the chip's to use, it is told so.
    let flags: u32 = 1 << 19 | 2 << 25 | if protect { 0 } else { 1 << 24 };
    out[..4].copy_from_slice(&(body as u32 | flags).to_le_bytes());
    // The descriptor of the frame.
    let w = &mut out[4..4 + TXWI];
    w[1] = 3; // back off before sending
    let rate = if slow { RATE_SLOW } else { RATE_DATA };
    w[2..4].copy_from_slice(&rate.to_le_bytes());
    w[4] = u8::from(unicast); // wait for the acknowledgement
    w[5] = if protect { AP as u8 } else { 0xff };
    w[6..8].copy_from_slice(&(frame.len() as u16).to_le_bytes());
    let to = &mut out[4 + TXWI..][..frame.len()];
    to.copy_from_slice(frame);
    // How long the acknowledgement keeps the air busy.
    let duration: u16 = match (unicast, slow) {
        (false, _) => 0,
        (true, true) => 314,
        (true, false) => 44,
    };
    to[2..4].copy_from_slice(&duration.to_le_bytes());
    Some(total)
}

fn write_address<B: Bus>(bus: &mut B, at: u16, a: [u8; 6], rest: u16) -> Result<(), Error> {
    write32(bus, at, u32::from_le_bytes([a[0], a[1], a[2], a[3]]))?;
    let [r0, r1] = rest.to_le_bytes();
    write32(bus, at + 4, u32::from_le_bytes([a[4], a[5], r0, r1]))
}

/// A 16-byte key and the 16 bytes after it, which CCMP leaves zero.
fn write_key<B: Bus>(bus: &mut B, at: u16, key: &[u8; 16]) -> Result<(), Error> {
    for i in 0..8u16 {
        let mut word = [0u8; 4];
        if let Some(part) = key.as_chunks::<4>().0.get(usize::from(i)) {
            word = *part;
        }
        write32(bus, at + 4 * i, u32::from_le_bytes(word))?;
    }
    Ok(())
}

impl Radio {
    /// Follows the access point `bssid` on the channel already tuned: before any frame to it.
    pub fn join<B: Bus>(&mut self, bus: &mut B, bssid: [u8; 6]) -> Result<(), Error> {
        self.forget_keys(bus)?;
        write_address(bus, MAC_BSSID, bssid, 0)?;
        write_address(bus, WCID_ENTRY + 8 * AP, bssid, 0)?;
        write32(bus, LG_FBK_CFG0, 0x6543_2100)?;
        write32(bus, LG_FBK_CFG1, 0x0000_2100)?;
        // The clock follows the access point's beacons (100 units of time apart).
        let t = crate::read32(bus, BCN_TIME_CFG)?;
        write32(bus, BCN_TIME_CFG, (t & !0x001f_ffff) | (100 * 16) | (1 << 16) | (1 << 17) | (1 << 19))?;
        write32(bus, RX_FILTER, FILTER_JOINED)
    }

    /// The key of the frames between the access point and this station.
    pub fn pairwise_key<B: Bus>(&mut self, bus: &mut B, key: &[u8; 16]) -> Result<(), Error> {
        write_key(bus, PKEY + 32 * AP, key)?;
        // The packet number starts at one, in a header that says it is extended.
        write32(bus, IVEIV + 8 * AP, 0x2000_0001)?;
        write32(bus, IVEIV + 8 * AP + 4, 0)?;
        write32(bus, WCID_ATTR + 4 * AP, CCMP << 1 | PAIRWISE)
    }

    /// The key of the access point's broadcasts, under `index` (0 to 3).
    pub fn group_key<B: Bus>(&mut self, bus: &mut B, index: u8, key: &[u8; 16]) -> Result<(), Error> {
        let index = u16::from(index & 3);
        write_key(bus, SKEY + 32 * index, key)?;
        let shift = 4 * index;
        let modes = crate::read32(bus, SKEY_MODE)?;
        write32(bus, SKEY_MODE, modes & !(0xf << shift) | CCMP << shift)
    }

    fn forget_keys<B: Bus>(&mut self, bus: &mut B) -> Result<(), Error> {
        write_key(bus, PKEY + 32 * AP, &[0; 16])?;
        write32(bus, WCID_ATTR + 4 * AP, NO_KEY)?;
        for index in 0..4 {
            write_key(bus, SKEY + 32 * index, &[0; 16])?;
        }
        write32(bus, SKEY_MODE, 0)
    }

    /// Leaves the access point: its keys are erased and searching hears everything again.
    pub fn leave<B: Bus>(&mut self, bus: &mut B) -> Result<(), Error> {
        self.forget_keys(bus)?;
        write_address(bus, MAC_BSSID, [0; 6], 0)?;
        write_address(bus, WCID_ENTRY + 8 * AP, [0xff; 6], 0xffff)?;
        let t = crate::read32(bus, BCN_TIME_CFG)?;
        write32(bus, BCN_TIME_CFG, t & !(1 << 16 | 1 << 17 | 1 << 19))?;
        write32(bus, RX_FILTER, FILTER_SEARCH)
    }
}
