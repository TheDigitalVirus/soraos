//! The station against a simulated access point. The simulation shares the key derivation
//! with the station; `tests/capture.rs` checks that against real access points.

use sora_wifi::Mac;
use sora_wifi::eapol::{self, KeyFrame};
use sora_wifi::frame::{self, Header};
use sora_wifi::rsn::{self, Security};
use sora_wifi::station::{Action, Crypto, Failure, State, Station};
use sora_wifi::wpa::{Ptk, psk};

const AP: Mac = [0x02, 0, 0, 0, 0, 0xa0];
const STA: Mac = [0x02, 0, 0, 0, 0, 0x51];
const PEER: Mac = [0x02, 0, 0, 0, 0, 0x77];
const SSID: &[u8] = b"oficina";
const PASS: &[u8] = b"correta e longa";
const GTK: [u8; 16] = [0x6b; 16];

fn mgmt(subtype: u8, to: Mac, body: &[u8]) -> Vec<u8> {
    let mut f = vec![subtype << 4, 0, 0, 0];
    f.extend_from_slice(&to);
    f.extend_from_slice(&AP);
    f.extend_from_slice(&AP);
    f.extend_from_slice(&[0, 0]);
    f.extend_from_slice(body);
    f
}

fn beacon(rsn: &[u8], capability: u16) -> Vec<u8> {
    let mut b = vec![0; 8];
    b.extend_from_slice(&[100, 0]);
    b.extend_from_slice(&capability.to_le_bytes());
    b.extend_from_slice(&[0, SSID.len() as u8]);
    b.extend_from_slice(SSID);
    b.extend_from_slice(&[1, 2, 0x82, 0x84, 3, 1, 6]);
    b.extend_from_slice(rsn);
    mgmt(frame::BEACON, frame::BROADCAST, &b)
}

struct Ap {
    announced: Vec<u8>,
    pmk: [u8; 32],
    anonce: [u8; 32],
    ptk: Option<Ptk>,
    replay: u64,
    sequence: u16,
}

impl Ap {
    fn new() -> Ap {
        Ap {
            announced: rsn::OURS.to_vec(),
            pmk: psk(PASS, SSID).unwrap(),
            anonce: [0xa1; 32],
            ptk: None,
            replay: 0,
            sequence: 0,
        }
    }

    /// A data frame from the AP carrying `payload` to `to`.
    fn data(&mut self, to: Mac, from: Mac, kind: u16, payload: &[u8], protected: bool) -> Vec<u8> {
        self.sequence += 1;
        let flags = frame::FROM_DS | if protected { frame::PROTECTED } else { 0 };
        let mut f = vec![0x08, flags, 0, 0];
        f.extend_from_slice(&to);
        f.extend_from_slice(&AP);
        f.extend_from_slice(&from);
        f.extend_from_slice(&(self.sequence << 4).to_le_bytes());
        f.extend_from_slice(&[0xaa, 0xaa, 3, 0, 0, 0]);
        f.extend_from_slice(&kind.to_be_bytes());
        f.extend_from_slice(payload);
        f
    }

    fn eapol(&mut self, message: &[u8], protected: bool) -> Vec<u8> {
        self.data(STA, AP, frame::ETHERTYPE_EAPOL, message, protected)
    }

    fn first(&mut self) -> Vec<u8> {
        self.replay += 1;
        let info = eapol::VERSION_AES | eapol::PAIRWISE | eapol::ACK;
        let m = eapol::build(info, 16, self.replay, &self.anonce, &[]);
        self.eapol(&m, false)
    }

    /// Checks message 2 and derives the key from it, as an access point would.
    fn take_second(&mut self, m: &[u8]) -> bool {
        let f = KeyFrame::parse(m).unwrap();
        assert_eq!(f.info, 0x010a);
        assert_eq!(f.replay, self.replay);
        assert_eq!(f.data, rsn::OURS);
        let ptk = Ptk::derive(&self.pmk, &AP, &STA, &self.anonce, f.nonce);
        let good = ptk.verifies(&f);
        self.ptk = good.then_some(ptk);
        good
    }

    fn key_data(&self, gtk: [u8; 16], index: u8) -> Vec<u8> {
        let mut d = self.announced.clone();
        d.extend_from_slice(&[0xdd, 22, 0x00, 0x0f, 0xac, 1, index, 0]);
        d.extend_from_slice(&gtk);
        d
    }

    fn signed(&mut self, info: u16, gtk: [u8; 16], index: u8) -> Vec<u8> {
        self.replay += 1;
        let data = self.key_data(gtk, index);
        let ptk = self.ptk.as_ref().unwrap();
        let sealed = ptk.seal(&data).unwrap();
        let mut m = eapol::build(info, 16, self.replay, &self.anonce, &sealed);
        ptk.sign(&mut m);
        m
    }

    fn third(&mut self) -> Vec<u8> {
        let m = self.signed(0x13ca, GTK, 1);
        self.eapol(&m, false)
    }

    fn check_answer(&self, m: &[u8], info: u16) {
        let f = KeyFrame::parse(m).unwrap();
        assert_eq!(f.info, info);
        assert_eq!(f.replay, self.replay);
        assert!(self.ptk.as_ref().unwrap().verifies(&f));
    }
}

/// The frame of the one transmission in `actions`.
fn sent(actions: &[Action]) -> (Vec<u8>, bool) {
    let mut found = actions.iter().filter_map(|a| match a {
        Action::Transmit { frame, protect } => Some((frame.clone(), *protect)),
        _ => None,
    });
    let one = found.next().expect("a transmission");
    assert!(found.next().is_none(), "one transmission");
    one
}

/// The EAPOL message of the one transmission.
fn sent_eapol(actions: &[Action]) -> Vec<u8> {
    let (f, _) = sent(actions);
    let h = Header::parse(&f).unwrap();
    assert_eq!((h.addr1, h.addr2, h.addr3), (AP, STA, AP));
    assert_eq!(
        f[h.len + 6..h.len + 8],
        frame::ETHERTYPE_EAPOL.to_be_bytes()
    );
    f[h.len + 8..].to_vec()
}

fn nonce() -> [u8; 32] {
    [0x5e; 32]
}

fn hear(s: &mut Station, f: &[u8]) -> Vec<Action> {
    let protected = f[1] & frame::PROTECTED != 0;
    let crypto = if protected {
        Crypto::Stripped
    } else {
        Crypto::Clear
    };
    s.receive(f, crypto, 10, &mut nonce)
}

fn station(pass: &[u8]) -> Station {
    let bss = frame::parse_bss(&beacon(&rsn::OURS, 0x0411)).unwrap();
    assert_eq!(
        (bss.ssid.as_slice(), bss.channel, bss.security),
        (SSID, 6, Security::Wpa2)
    );
    Station::new(STA, bss, psk(pass, SSID)).unwrap()
}

/// Up to the start of the 4-way handshake.
fn associate(s: &mut Station) {
    let (auth, _) = sent(&s.start(0));
    assert_eq!(Header::parse(&auth).unwrap().subtype, frame::AUTH);
    let (assoc, _) = sent(&hear(s, &mgmt(frame::AUTH, STA, &[0, 0, 2, 0, 0, 0])));
    assert_eq!(Header::parse(&assoc).unwrap().subtype, frame::ASSOC_REQUEST);
    assert!(assoc.windows(rsn::OURS.len()).any(|w| w == rsn::OURS));
    assert!(hear(s, &mgmt(frame::ASSOC_RESPONSE, STA, &[1, 4, 0, 0, 1, 0xc0])).is_empty());
    assert_eq!(s.state(), State::Handshaking);
}

fn connect() -> (Station, Ap, [u8; 16]) {
    let (mut s, mut ap) = (station(PASS), Ap::new());
    associate(&mut s);
    let m2 = sent_eapol(&hear(&mut s, &ap.first()));
    assert!(ap.take_second(&m2));
    let out = hear(&mut s, &ap.third());
    ap.check_answer(&sent_eapol(&out), 0x030a);
    let tk = ap.ptk.as_ref().unwrap().tk;
    // Message 4 goes out in the clear, before the chip has the key.
    assert!(matches!(out[0], Action::Transmit { protect: false, .. }));
    assert_eq!(
        out[1..],
        [
            Action::PairwiseKey(tk),
            Action::GroupKey { index: 1, key: GTK },
            Action::Connected
        ]
    );
    assert_eq!(s.state(), State::Connected);
    assert_eq!(s.deadline(), None);
    (s, ap, tk)
}

#[test]
fn joins_a_wpa2_network_and_carries_frames() {
    let (mut s, mut ap, _) = connect();
    let mut eth = [AP, STA].concat();
    eth.extend_from_slice(&[0x08, 0x00, 1, 2, 3]);
    eth[..6].copy_from_slice(&PEER);
    let (f, protect) = sent(&[s.send(&eth).unwrap()]);
    let h = Header::parse(&f).unwrap();
    assert!(protect && h.flags == frame::TO_DS | frame::PROTECTED);
    assert_eq!((h.addr1, h.addr2, h.addr3), (AP, STA, PEER));
    assert_eq!(&f[h.len..], [0xaa, 0xaa, 3, 0, 0, 0, 0x08, 0x00, 1, 2, 3]);

    let down = ap.data(STA, PEER, 0x0806, &[9, 9], true);
    let mut want = [STA, PEER].concat();
    want.extend_from_slice(&[0x08, 0x06, 9, 9]);
    assert_eq!(hear(&mut s, &down), [Action::Deliver(want)]);
    // Unprotected data is refused, and so is a claim of protection the chip did not confirm.
    let clear = ap.data(STA, PEER, 0x0806, &[9], false);
    assert!(hear(&mut s, &clear).is_empty());
    let unread = ap.data(STA, PEER, 0x0806, &[9], true);
    assert!(s.receive(&unread, Crypto::Clear, 10, &mut nonce).is_empty());
    // Our own broadcast coming back.
    assert!(hear(&mut s, &ap.data(frame::BROADCAST, STA, 0x0806, &[9], true)).is_empty());
    // Not from our address: not sent.
    eth[11] ^= 1;
    assert!(s.send(&eth).is_none());
}

#[test]
fn a_packet_number_is_taken_once() {
    let (mut s, mut ap, _) = connect();
    let mut frame_with = |ap: &mut Ap, number: u8| {
        let mut f = ap.data(STA, PEER, 0x0800, &[number], true);
        f.splice(24..24, [number, 0, 0, 0x20, 0, 0, 0, 0]);
        s.receive(&f, Crypto::Decrypted, 10, &mut nonce).len()
    };
    let got: Vec<usize> = [5, 6, 6, 4, 7]
        .iter()
        .map(|&n| frame_with(&mut ap, n))
        .collect();
    assert_eq!(got, [1, 1, 0, 0, 1]);
}

#[test]
fn a_retransmission_is_delivered_once() {
    let (mut s, mut ap, _) = connect();
    let mut f = ap.data(STA, PEER, 0x0800, &[1], true);
    assert_eq!(hear(&mut s, &f).len(), 1);
    f[1] |= frame::RETRY;
    assert!(hear(&mut s, &f).is_empty());
}

#[test]
fn a_repeated_third_message_installs_nothing() {
    let (mut s, mut ap, _) = connect();
    let out = hear(&mut s, &ap.third());
    ap.check_answer(&sent_eapol(&out), 0x030a);
    assert_eq!(out.len(), 1, "{out:?}");
    // The very same message again (same replay counter) gets nothing at all.
    let again = ap.third();
    hear(&mut s, &again);
    let mut replayed = again.clone();
    replayed[22] = replayed[22].wrapping_add(0x10);
    assert!(hear(&mut s, &replayed).is_empty());
}

#[test]
fn the_group_key_changes() {
    let (mut s, mut ap, _) = connect();
    let m = ap.signed(0x1382, [0x22; 16], 2);
    let f = ap.eapol(&m, true);
    let out = hear(&mut s, &f);
    let (_, protect) = sent(&out);
    assert!(protect);
    ap.check_answer(&sent_eapol(&out), 0x0302);
    assert_eq!(
        out[1..],
        [Action::GroupKey {
            index: 2,
            key: [0x22; 16]
        }]
    );
}

#[test]
fn a_forged_message_changes_nothing() {
    let (mut s, mut ap, _) = connect();
    let good = ap.signed(0x1382, [0x22; 16], 2);
    for at in 0..good.len() {
        let mut bad = good.clone();
        bad[at] ^= 0x01;
        let f = ap.eapol(&bad, true);
        let out = hear(&mut s, &f);
        // The EAPOL version byte is covered by the MIC like the rest.
        assert!(out.is_empty(), "byte {at}: {out:?}");
    }
    let f = ap.eapol(&good, true);
    assert_eq!(hear(&mut s, &f).len(), 2);
}

#[test]
fn a_wrong_passphrase_times_out() {
    let (mut s, mut ap) = (station(b"errada e longa"), Ap::new());
    associate(&mut s);
    let m2 = sent_eapol(&hear(&mut s, &ap.first()));
    assert!(!ap.take_second(&m2));
    assert!(s.timeout(100).is_empty());
    let out = s.timeout(s.deadline().unwrap());
    assert_eq!(out.last(), Some(&Action::Failed(Failure::Handshake)));
    assert_eq!(s.state(), State::Over);
    assert!(hear(&mut s, &ap.first()).is_empty());
}

#[test]
fn a_different_element_in_the_handshake_ends_it() {
    let (mut s, mut ap) = (station(PASS), Ap::new());
    associate(&mut s);
    let m2 = sent_eapol(&hear(&mut s, &ap.first()));
    ap.take_second(&m2);
    ap.announced[21] = 0x0c;
    let out = hear(&mut s, &ap.third());
    assert!(!out.iter().any(|a| matches!(a, Action::PairwiseKey(_))));
    assert_eq!(out.last(), Some(&Action::Failed(Failure::Downgrade)));
}

#[test]
fn no_answer_is_tried_four_times() {
    let mut s = station(PASS);
    let mut out = s.start(0);
    let mut requests = 0;
    while let Some(d) = s.deadline() {
        sent(&out);
        requests += 1;
        out = s.timeout(d);
    }
    assert_eq!(requests, 4);
    assert_eq!(out, [Action::Failed(Failure::NoAnswer)]);
}

#[test]
fn a_refusal_and_a_deauthentication_end_it() {
    let mut s = station(PASS);
    s.start(0);
    let out = hear(&mut s, &mgmt(frame::AUTH, STA, &[0, 0, 2, 0, 13, 0]));
    assert_eq!(out, [Action::Failed(Failure::Refused(13))]);
    let (mut s, ..) = connect();
    let out = hear(&mut s, &mgmt(frame::DEAUTH, STA, &[7, 0]));
    assert_eq!(out, [Action::Failed(Failure::Dropped(7))]);
}

#[test]
fn what_we_cannot_join_is_refused_by_name() {
    let with = |rsn: &[u8], capability| frame::parse_bss(&beacon(rsn, capability)).unwrap();
    let mut tkip = rsn::OURS;
    tkip[7] = 2;
    let mut sae = rsn::OURS;
    sae[19] = 8;
    let mut enterprise = rsn::OURS;
    enterprise[19] = 1;
    let mut pmf = rsn::OURS;
    pmf[20] = 0x40;
    for (rsn, capability, want) in [
        (&tkip[..], 0x0411, Security::Wpa2Tkip),
        (&sae[..], 0x0411, Security::Wpa3),
        (&enterprise[..], 0x0411, Security::Enterprise),
        (&pmf[..], 0x0411, Security::Other),
        (&[48, 3, 1, 0, 9][..], 0x0411, Security::Other),
        (&[][..], 0x0411, Security::Wep),
        (&[221, 4, 0, 0x50, 0xf2, 1][..], 0x0411, Security::Wpa),
    ] {
        let bss = with(rsn, capability);
        assert_eq!(bss.security, want);
        assert_eq!(
            Station::new(STA, bss, Some([0; 32])).err(),
            Some(Failure::Unsupported(want))
        );
    }
    // An open network takes no key, and a secured one needs it.
    assert!(Station::new(STA, with(&[], 0x0401), None).is_ok());
    assert!(Station::new(STA, with(&[], 0x0401), Some([0; 32])).is_err());
    assert!(Station::new(STA, with(&rsn::OURS, 0x0411), None).is_err());
}

#[test]
fn the_passphrase_or_the_key_itself() {
    assert!(psk(b"short", SSID).is_none());
    assert!(psk(&[b'a'; 64][..63], SSID).is_some());
    assert_eq!(psk(&[b'a'; 64], SSID), Some([0xaa; 32]));
    assert!(psk(&[b'g'; 64], SSID).is_none());
    assert!(psk("senha com é".as_bytes(), SSID).is_none());
}

/// Cut and changed frames never panic.
#[test]
fn damaged_frames() {
    let (mut s, mut ap, _) = connect();
    let m = ap.signed(0x1382, [0x22; 16], 2);
    let frames = [
        beacon(&rsn::OURS, 0x0411),
        ap.eapol(&m, false),
        ap.data(STA, PEER, 0x0800, &[1; 40], true),
    ];
    let mut seed = 1u32;
    let mut random = |n: usize| {
        seed ^= seed << 13;
        seed ^= seed >> 17;
        seed ^= seed << 5;
        seed as usize % n
    };
    for f in &frames {
        for len in 0..f.len() {
            frame::parse_bss(&f[..len]);
            s.receive(&f[..len], Crypto::Clear, 10, &mut nonce);
        }
        for _ in 0..20_000 {
            let mut bad = f.clone();
            for _ in 0..1 + random(4) {
                let at = random(bad.len());
                bad[at] = random(256) as u8;
            }
            frame::parse_bss(&bad);
            for crypto in [Crypto::Clear, Crypto::Stripped, Crypto::Decrypted] {
                s.receive(&bad, crypto, 10, &mut nonce);
            }
        }
    }
}

/// Also the third message: unwrapping its key data is not proof of who sent the rest.
#[test]
fn a_forged_third_message_changes_nothing() {
    let (mut s, mut ap) = (station(PASS), Ap::new());
    associate(&mut s);
    let m2 = sent_eapol(&hear(&mut s, &ap.first()));
    ap.take_second(&m2);
    let good = ap.signed(0x13ca, GTK, 1);
    for at in 0..good.len() {
        let mut bad = good.clone();
        bad[at] ^= 0x01;
        let f = ap.eapol(&bad, false);
        let out = hear(&mut s, &f);
        // Without its MIC bit (byte 5) it is a first message, which anyone may send: answered,
        // and nothing else.
        if at == 5 {
            sent_eapol(&out);
            assert_eq!(out.len(), 1);
        } else {
            assert!(out.is_empty(), "byte {at}: {out:?}");
        }
    }
    // The replay counter did not move: the real message is still taken.
    let f = ap.eapol(&good, false);
    assert_eq!(hear(&mut s, &f).last(), Some(&Action::Connected));
}
