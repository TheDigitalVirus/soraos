//! 802.11 frames (IEEE 802.11 clause 9), without the frame check sequence.

use alloc::vec::Vec;

use crate::Mac;
use crate::rsn::{self, Security};

pub const BROADCAST: Mac = [0xff; 6];
pub const ETHERTYPE_EAPOL: u16 = 0x888e;

pub const MANAGEMENT: u8 = 0;
pub const DATA: u8 = 2;

pub const ASSOC_REQUEST: u8 = 0;
pub const ASSOC_RESPONSE: u8 = 1;
pub const PROBE_REQUEST: u8 = 4;
pub const PROBE_RESPONSE: u8 = 5;
pub const BEACON: u8 = 8;
pub const DISASSOC: u8 = 10;
pub const AUTH: u8 = 11;
pub const DEAUTH: u8 = 12;

/// Bits of the second byte of the frame control field.
pub const TO_DS: u8 = 0x01;
pub const FROM_DS: u8 = 0x02;
pub const MORE_FRAGMENTS: u8 = 0x04;
pub const RETRY: u8 = 0x08;
pub const PROTECTED: u8 = 0x40;
const ORDER: u8 = 0x80;

const SNAP: [u8; 6] = [0xaa, 0xaa, 0x03, 0, 0, 0];

/// The header of a management or data frame.
#[derive(Clone, Copy, Debug)]
pub struct Header {
    pub kind: u8,
    pub subtype: u8,
    pub flags: u8,
    pub addr1: Mac,
    pub addr2: Mac,
    pub addr3: Mac,
    /// Sequence and fragment number as on the wire.
    pub sequence: u16,
    /// The QoS control field of a QoS data frame.
    pub qos: Option<u16>,
    /// Bytes of the header.
    pub len: usize,
}

impl Header {
    /// `None`: too short, a control frame, or one with four addresses.
    pub fn parse(f: &[u8]) -> Option<Header> {
        let fixed = f.first_chunk::<24>()?;
        let (kind, subtype) = ((fixed[0] >> 2) & 3, fixed[0] >> 4);
        let flags = fixed[1];
        if fixed[0] & 3 != 0 || (kind != MANAGEMENT && kind != DATA) {
            return None;
        }
        if flags & (TO_DS | FROM_DS) == TO_DS | FROM_DS {
            return None;
        }
        let mac = |at: usize| -> Mac { core::array::from_fn(|i| fixed[at + i]) };
        let mut len = 24;
        let mut qos = None;
        if kind == DATA && subtype & 8 != 0 {
            qos = Some(u16::from_le_bytes(*f.get(24..26)?.first_chunk()?));
            len += 2;
        }
        // An HT control field follows.
        if flags & ORDER != 0 && (qos.is_some() || kind == MANAGEMENT) {
            len += 4;
        }
        if f.len() < len {
            return None;
        }
        Some(Header {
            kind,
            subtype,
            flags,
            addr1: mac(4),
            addr2: mac(10),
            addr3: mac(16),
            sequence: u16::from_le_bytes([fixed[22], fixed[23]]),
            qos,
            len,
        })
    }
}

/// The information elements in `b`, up to the first that does not fit.
pub fn elements(mut b: &[u8]) -> impl Iterator<Item = (u8, &[u8])> {
    core::iter::from_fn(move || {
        let (&[id, len], rest) = b.split_first_chunk::<2>()?;
        let body = rest.get(..usize::from(len))?;
        b = &rest[body.len()..];
        Some((id, body))
    })
}

/// A network, as its beacon or probe response describes it.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Bss {
    pub bssid: Mac,
    /// Empty when the network hides its name.
    pub ssid: Vec<u8>,
    /// From the DS or HT element; 0 when neither says.
    pub channel: u8,
    pub capability: u16,
    /// Supported rates, in the elements' coding.
    pub rates: Vec<u8>,
    pub security: Security,
    /// The whole RSN element, to compare with the one in the handshake.
    pub rsn: Vec<u8>,
}

/// Reads a beacon or probe response.
pub fn parse_bss(f: &[u8]) -> Option<Bss> {
    let h = Header::parse(f)?;
    if h.kind != MANAGEMENT || !matches!(h.subtype, BEACON | PROBE_RESPONSE) {
        return None;
    }
    // Timestamp (8), beacon interval (2), capability (2).
    let body = f.get(h.len..)?;
    let fixed = body.first_chunk::<12>()?;
    let capability = u16::from_le_bytes([fixed[10], fixed[11]]);
    let mut bss = Bss {
        bssid: h.addr3,
        ssid: Vec::new(),
        channel: 0,
        capability,
        rates: Vec::new(),
        security: Security::Open,
        rsn: Vec::new(),
    };
    let mut wpa = false;
    for (id, e) in elements(&body[12..]) {
        match id {
            0 if e.len() <= 32 && e.iter().any(|&b| b != 0) => bss.ssid = e.to_vec(),
            1 | 50 if bss.rates.len() + e.len() <= 32 => bss.rates.extend_from_slice(e),
            3 if e.len() == 1 => bss.channel = e[0],
            61 if bss.channel == 0 && !e.is_empty() => bss.channel = e[0],
            rsn::ELEMENT if bss.rsn.is_empty() => {
                bss.rsn = [&[id, e.len() as u8], e].concat();
            }
            221 if e.starts_with(&[0x00, 0x50, 0xf2, 1]) => wpa = true,
            _ => {}
        }
    }
    bss.security = if !bss.rsn.is_empty() {
        rsn::classify(&bss.rsn[2..])
    } else if wpa {
        Security::Wpa
    } else if capability & 0x10 != 0 {
        Security::Wep
    } else {
        Security::Open
    };
    Some(bss)
}

fn header(kind: u8, subtype: u8, flags: u8, a1: Mac, a2: Mac, a3: Mac, seq: u16) -> Vec<u8> {
    let mut f = Vec::with_capacity(64);
    f.extend_from_slice(&[(kind << 2) | (subtype << 4), flags, 0, 0]);
    f.extend_from_slice(&a1);
    f.extend_from_slice(&a2);
    f.extend_from_slice(&a3);
    f.extend_from_slice(&(seq << 4).to_le_bytes());
    f
}

fn element(f: &mut Vec<u8>, id: u8, body: &[u8]) {
    f.push(id);
    f.push(body.len() as u8);
    f.extend_from_slice(body);
}

/// 1, 2, 5.5, 11 (basic), 6, 9, 12, 18 and 24, 36, 48, 54 Mbit/s.
const RATES: [u8; 8] = [0x82, 0x84, 0x8b, 0x96, 0x0c, 0x12, 0x18, 0x24];
const MORE_RATES: [u8; 4] = [0x30, 0x48, 0x60, 0x6c];

/// Asks the networks in range (or the one named `ssid`, at most 32 bytes) to answer.
pub fn probe_request(own: Mac, ssid: &[u8], seq: u16) -> Vec<u8> {
    let mut f = header(MANAGEMENT, PROBE_REQUEST, 0, BROADCAST, own, BROADCAST, seq);
    element(&mut f, 0, &ssid[..ssid.len().min(32)]);
    element(&mut f, 1, &RATES);
    element(&mut f, 50, &MORE_RATES);
    f
}

/// Open System authentication (WPA2 does its own later).
pub fn authentication(own: Mac, bssid: Mac, seq: u16) -> Vec<u8> {
    let mut f = header(MANAGEMENT, AUTH, 0, bssid, own, bssid, seq);
    f.extend_from_slice(&[0, 0, 1, 0, 0, 0]);
    f
}

/// The association request; `secure` adds [`rsn::OURS`].
pub fn association_request(own: Mac, bss: &Bss, secure: bool, seq: u16) -> Vec<u8> {
    let mut f = header(MANAGEMENT, ASSOC_REQUEST, 0, bss.bssid, own, bss.bssid, seq);
    // ESS, short preamble and short slot; privacy when the network is secured.
    let capability: u16 = 0x0421 | if secure { 0x10 } else { 0 };
    f.extend_from_slice(&capability.to_le_bytes());
    f.extend_from_slice(&10u16.to_le_bytes());
    element(&mut f, 0, &bss.ssid);
    element(&mut f, 1, &RATES);
    element(&mut f, 50, &MORE_RATES);
    if secure {
        f.extend_from_slice(&rsn::OURS);
    }
    f
}

pub fn deauthentication(own: Mac, bssid: Mac, reason: u16, seq: u16) -> Vec<u8> {
    let mut f = header(MANAGEMENT, DEAUTH, 0, bssid, own, bssid, seq);
    f.extend_from_slice(&reason.to_le_bytes());
    f
}

/// An Ethernet frame as a data frame to the access point. `protect` sets the flag; the chip
/// adds the CCMP header and encrypts. `None`: not an Ethernet II frame.
pub fn data_to_ap(bssid: Mac, ethernet: &[u8], protect: bool, seq: u16) -> Option<Vec<u8>> {
    let (head, payload) = ethernet.split_first_chunk::<14>()?;
    let dst: Mac = core::array::from_fn(|i| head[i]);
    let src: Mac = core::array::from_fn(|i| head[6 + i]);
    // A length here would be an 802.3 frame.
    if u16::from_be_bytes([head[12], head[13]]) < 0x600 {
        return None;
    }
    let flags = TO_DS | if protect { PROTECTED } else { 0 };
    let mut f = header(DATA, 0, flags, bssid, src, dst, seq);
    f.extend_from_slice(&SNAP);
    f.extend_from_slice(&head[12..]);
    f.extend_from_slice(payload);
    Some(f)
}

/// The Ethernet frame in the body of a data frame from the access point.
pub fn data_from_ap(h: &Header, body: &[u8]) -> Option<Vec<u8>> {
    let (snap, rest) = body.split_first_chunk::<8>()?;
    if snap[..6] != SNAP || u16::from_be_bytes([snap[6], snap[7]]) < 0x600 {
        return None;
    }
    let mut e = Vec::with_capacity(14 + rest.len());
    e.extend_from_slice(&h.addr1);
    e.extend_from_slice(&h.addr3);
    e.extend_from_slice(&snap[6..]);
    e.extend_from_slice(rest);
    Some(e)
}
