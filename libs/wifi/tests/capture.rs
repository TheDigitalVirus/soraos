//! The key derivation and the message checks against a real access point: a capture (pcap,
//! 802.11 link type) of a handshake, with the network's name and passphrase.
//!
//! ```sh
//! SORA_WPA_CAP=file.cap SORA_WPA_SSID=name SORA_WPA_PASS=secret \
//!     cargo test -p sora-wifi --test capture -- --ignored --nocapture
//! ```

use sora_wifi::Mac;
use sora_wifi::eapol::{self, KeyFrame};
use sora_wifi::frame::{self, Header};
use sora_wifi::wpa::{Ptk, psk};

#[test]
#[ignore = "needs SORA_WPA_CAP, SORA_WPA_SSID and SORA_WPA_PASS"]
fn a_captured_handshake_verifies() {
    let var = |name: &str| std::env::var(name).unwrap_or_else(|_| panic!("set {name}"));
    let file = std::fs::read(var("SORA_WPA_CAP")).unwrap();
    assert_eq!(&file[..4], [0xd4, 0xc3, 0xb2, 0xa1], "little-endian pcap");
    assert_eq!(file[20], 105, "802.11 link type");
    let pmk = psk(
        var("SORA_WPA_PASS").as_bytes(),
        var("SORA_WPA_SSID").as_bytes(),
    )
    .unwrap();

    // The last ANonce seen and the key of the last second message, per station.
    let mut anonce = None;
    let mut key: Option<(Mac, Ptk)> = None;
    let (mut verified, mut unwrapped) = (0, 0);
    let mut at = 24;
    while at + 16 <= file.len() {
        let len = u32::from_le_bytes(file[at + 8..at + 12].try_into().unwrap()) as usize;
        let f = &file[at + 16..at + 16 + len];
        at += 16 + len;
        let Some(h) = Header::parse(f) else { continue };
        if h.kind != frame::DATA || h.flags & frame::PROTECTED != 0 {
            continue;
        }
        let Some(body) = f.get(h.len..) else { continue };
        if !body.starts_with(&[0xaa, 0xaa, 3, 0, 0, 0, 0x88, 0x8e]) {
            continue;
        }
        let Some(m) = KeyFrame::parse(&body[8..]) else {
            continue;
        };
        let from_ap = h.flags & frame::FROM_DS != 0;
        let (ap, sta) = if from_ap {
            (h.addr2, h.addr1)
        } else {
            (h.addr1, h.addr2)
        };
        if from_ap && m.info & eapol::MIC == 0 {
            anonce = Some((sta, *m.nonce));
            continue;
        }
        if !from_ap
            && m.nonce != &[0; 32]
            && let Some((_, a)) = anonce.filter(|(s, _)| *s == sta)
        {
            key = Some((sta, Ptk::derive(&pmk, &ap, &sta, &a, m.nonce)));
        }
        let Some((_, ptk)) = key.as_ref().filter(|(s, _)| *s == sta) else {
            continue;
        };
        assert!(
            ptk.verifies(&m),
            "MIC of the message with information {:#06x}",
            m.info
        );
        verified += 1;
        if from_ap && m.info & eapol::ENCRYPTED != 0 {
            let data = ptk.open(m.data).expect("key data unwraps");
            assert!(
                frame::elements(&data).any(|(id, _)| id == 48),
                "RSN element inside"
            );
            unwrapped += 1;
        }
    }
    eprintln!("{verified} MICs verified, {unwrapped} key data unwrapped");
    assert!(verified >= 3 && unwrapped >= 1);
}
