//! WPA2-Personal: the key from the passphrase, the key hierarchy (IEEE 802.11 12.7.1) and the
//! supplicant's side of the 4-way and group key handshakes (12.7.6, 12.7.7).

use alloc::vec::Vec;

use sora_crypto::cipher::{Aes128, keywrap};
use sora_crypto::hash::Sha1;
use sora_crypto::kdf::pbkdf2;
use sora_crypto::mac::HmacSha1;
use sora_crypto::zeroize::Zeroize;

use crate::Mac;
use crate::eapol::{self, KeyFrame};
use crate::{frame, rsn};

/// The pre-shared key of a network: from a passphrase of 8 to 63 printable ASCII characters,
/// or the key itself as 64 hexadecimal digits. Takes 4096 rounds of PBKDF2.
pub fn psk(secret: &[u8], ssid: &[u8]) -> Option<[u8; 32]> {
    let mut key = [0; 32];
    if secret.len() == 64 {
        for (k, pair) in key.iter_mut().zip(secret.as_chunks::<2>().0) {
            let digit = |c: u8| (c as char).to_digit(16);
            *k = (digit(pair[0])? * 16 + digit(pair[1])?) as u8;
        }
    } else if (8..=63).contains(&secret.len()) && secret.iter().all(|c| (0x20..0x7f).contains(c)) {
        pbkdf2::<Sha1>(secret, ssid, 4096, &mut key);
    } else {
        return None;
    }
    Some(key)
}

/// The pairwise transient key of one handshake.
#[derive(PartialEq, Eq)]
pub struct Ptk {
    /// Signs the handshake's messages.
    kck: [u8; 16],
    /// Unwraps the key data.
    kek: [u8; 16],
    /// Encrypts data frames: what the chip is given.
    pub tk: [u8; 16],
}

impl Ptk {
    /// PRF-384 over the addresses and nonces, each pair in byte order.
    pub fn derive(pmk: &[u8; 32], a: &Mac, b: &Mac, m: &[u8; 32], n: &[u8; 32]) -> Ptk {
        let mut out = [0u8; 60];
        for (i, block) in out.as_chunks_mut::<20>().0.iter_mut().enumerate() {
            let mut h = HmacSha1::new(pmk);
            h.update(b"Pairwise key expansion\0");
            h.update(a.min(b));
            h.update(a.max(b));
            h.update(m.min(n));
            h.update(m.max(n));
            h.update(&[i as u8]);
            *block = h.finalize().into_bytes();
        }
        let part = |at: usize| -> [u8; 16] { core::array::from_fn(|i| out[at + i]) };
        let ptk = Ptk {
            kck: part(0),
            kek: part(16),
            tk: part(32),
        };
        out.zeroize();
        ptk
    }

    /// Writes the MIC of a message whose MIC field is zero.
    pub fn sign(&self, message: &mut [u8]) {
        let mic = HmacSha1::mac(&self.kck, message).into_bytes();
        message[eapol::MIC_AT].copy_from_slice(&mic[..16]);
    }

    /// Whether the message's MIC is this key's.
    pub fn verifies(&self, f: &KeyFrame) -> bool {
        let mut h = HmacSha1::new(&self.kck);
        h.update(&f.whole[..eapol::MIC_AT.start]);
        h.update(&[0; 16]);
        h.update(&f.whole[eapol::MIC_AT.end..]);
        let mic = h.finalize().into_bytes();
        sora_crypto::ct::eq_bytes(&mic[..16], f.mic).into_bool()
    }

    /// The key data of a message, decrypted. `None`: it does not unwrap.
    pub fn open(&self, data: &[u8]) -> Option<Vec<u8>> {
        let mut out = alloc::vec![0; data.len()];
        let n = keywrap::unwrap(&Aes128::new(&self.kek), data, &mut out).ok()?;
        out.truncate(n);
        Some(out)
    }

    /// The other side of [`open`](Self::open), for an access point (the tests'). Pads as the
    /// standard says.
    pub fn seal(&self, data: &[u8]) -> Option<Vec<u8>> {
        let mut plain = data.to_vec();
        if plain.len() < 16 || !plain.len().is_multiple_of(8) {
            plain.push(0xdd);
            plain.resize(plain.len().next_multiple_of(8).max(16), 0);
        }
        let mut out = alloc::vec![0; plain.len() + 8];
        keywrap::wrap(&Aes128::new(&self.kek), &plain, &mut out).ok()?;
        plain.zeroize();
        Some(out)
    }
}

impl Drop for Ptk {
    fn drop(&mut self) {
        self.kck.zeroize();
        self.kek.zeroize();
        self.tk.zeroize();
    }
}

/// The group key in the key data: its index (1 to 3) and the CCMP key.
fn group_key(data: &[u8]) -> Option<(u8, [u8; 16])> {
    frame::elements(data).find_map(|(id, e)| {
        // A GTK KDE: OUI 00-0F-AC, type 1, key index, reserved, key.
        let rest = e.strip_prefix(&[0x00, 0x0f, 0xac, 1])?;
        let (&[index, _], key) = rest.split_first_chunk::<2>()?;
        let key: [u8; 16] = key.try_into().ok()?;
        (id == 221 && index & 3 != 0).then_some((index & 3, key))
    })
}

#[derive(Debug, PartialEq, Eq)]
pub enum Step {
    /// Send this EAPOL message to the access point, protected as the one it answers was.
    Send(Vec<u8>),
    /// Give the chip the pairwise key (after sending what comes before).
    PairwiseKey([u8; 16]),
    GroupKey {
        index: u8,
        key: [u8; 16],
        /// The packet number the group's frames have reached.
        packet: u64,
    },
    /// The handshake is complete.
    Done,
    /// The access point's handshake does not announce what its beacon did: someone changed
    /// one of them. Leave the network.
    Downgrade,
}

/// The station's side of the handshakes with one access point.
pub struct Supplicant {
    pmk: [u8; 32],
    own: Mac,
    ap: Mac,
    /// The RSN element of the access point's beacon.
    announced: Vec<u8>,
    /// From the last first message: its ANonce, our SNonce and the key they give. Not yet
    /// trusted: anyone can send a first message.
    pending: Option<([u8; 32], [u8; 32], Ptk)>,
    /// Proved by a third message.
    current: Option<Ptk>,
    /// The highest replay counter of a message whose MIC verified.
    replay: Option<u64>,
    group: Option<(u8, [u8; 16])>,
}

impl Supplicant {
    pub fn new(pmk: [u8; 32], own: Mac, ap: Mac, announced: &[u8]) -> Supplicant {
        Supplicant {
            pmk,
            own,
            ap,
            announced: announced.to_vec(),
            pending: None,
            current: None,
            replay: None,
            group: None,
        }
    }

    /// Takes an EAPOL message from the access point. One that fails a check gives nothing.
    /// `nonce` gives 32 fresh random bytes; it is asked for once per new ANonce.
    pub fn receive(&mut self, message: &[u8], nonce: &mut dyn FnMut() -> [u8; 32]) -> Vec<Step> {
        self.handle(message, nonce).unwrap_or_default()
    }

    fn handle(&mut self, message: &[u8], nonce: &mut dyn FnMut() -> [u8; 32]) -> Option<Vec<Step>> {
        let f = KeyFrame::parse(message)?;
        if f.info & eapol::VERSION_MASK != eapol::VERSION_AES
            || f.info & eapol::ACK == 0
            || f.info & (eapol::ERROR | eapol::REQUEST) != 0
            || self.replay.is_some_and(|r| f.replay <= r)
        {
            return None;
        }
        let pairwise = f.info & eapol::PAIRWISE != 0;
        if pairwise && f.info & eapol::MIC == 0 {
            return Some(alloc::vec![Step::Send(self.first(&f, nonce))]);
        }
        if f.info & (eapol::MIC | eapol::SECURE | eapol::ENCRYPTED)
            != eapol::MIC | eapol::SECURE | eapol::ENCRYPTED
        {
            return None;
        }
        if pairwise {
            self.third(&f)
        } else {
            self.group_message(&f)
        }
    }

    /// Message 1 of 4: derive a key and answer with our nonce.
    fn first(&mut self, f: &KeyFrame, nonce: &mut dyn FnMut() -> [u8; 32]) -> Vec<u8> {
        let snonce = match &self.pending {
            Some((anonce, snonce, _)) if anonce == f.nonce => *snonce,
            _ => nonce(),
        };
        let ptk = Ptk::derive(&self.pmk, &self.own, &self.ap, f.nonce, &snonce);
        let info = eapol::VERSION_AES | eapol::PAIRWISE | eapol::MIC;
        let mut answer = eapol::build(info, 0, f.replay, &snonce, &rsn::OURS);
        ptk.sign(&mut answer);
        self.pending = Some((*f.nonce, snonce, ptk));
        answer
    }

    /// Message 3 of 4: the access point proves it has the key and sends the group's.
    fn third(&mut self, f: &KeyFrame) -> Option<Vec<Step>> {
        let (anonce, _, ptk) = self.pending.as_ref()?;
        if f.info & eapol::INSTALL == 0 || anonce != f.nonce || !ptk.verifies(f) {
            return None;
        }
        let mut data = ptk.open(f.data)?;
        self.replay = Some(f.replay);
        let announced = frame::elements(&data)
            .find(|&(id, _)| id == rsn::ELEMENT)
            .is_some_and(|(_, e)| self.announced.get(2..) == Some(e));
        let group = group_key(&data);
        data.zeroize();
        if !announced {
            return Some(alloc::vec![Step::Downgrade]);
        }
        let group = group?;
        let info = eapol::VERSION_AES | eapol::PAIRWISE | eapol::MIC | eapol::SECURE;
        let mut answer = eapol::build(info, 0, f.replay, &[0; 32], &[]);
        ptk.sign(&mut answer);
        let mut steps = alloc::vec![Step::Send(answer)];
        // A repeated message 3 is answered again, but installs nothing (KRACK).
        if self.current.as_ref().is_none_or(|c| c.tk != ptk.tk) {
            steps.push(Step::PairwiseKey(ptk.tk));
            let (_, _, ptk) = self.pending.as_ref()?;
            self.current = Some(Ptk {
                kck: ptk.kck,
                kek: ptk.kek,
                tk: ptk.tk,
            });
        }
        self.install_group(group, f.rsc, &mut steps);
        steps.push(Step::Done);
        Some(steps)
    }

    /// Message 1 of 2: a new group key.
    fn group_message(&mut self, f: &KeyFrame) -> Option<Vec<Step>> {
        let ptk = self.current.as_ref()?;
        if !ptk.verifies(f) {
            return None;
        }
        let mut data = ptk.open(f.data)?;
        self.replay = Some(f.replay);
        let group = group_key(&data);
        data.zeroize();
        let info = eapol::VERSION_AES | eapol::MIC | eapol::SECURE;
        let mut answer = eapol::build(info, 0, f.replay, &[0; 32], &[]);
        ptk.sign(&mut answer);
        let mut steps = alloc::vec![Step::Send(answer)];
        self.install_group(group?, f.rsc, &mut steps);
        Some(steps)
    }

    fn install_group(&mut self, group: (u8, [u8; 16]), rsc: &[u8; 8], steps: &mut Vec<Step>) {
        if self.group != Some(group) {
            self.group = Some(group);
            let mut packet = [0; 8];
            packet[..6].copy_from_slice(&rsc[..6]);
            steps.push(Step::GroupKey {
                index: group.0,
                key: group.1,
                packet: u64::from_le_bytes(packet),
            });
        }
    }
}

impl Drop for Supplicant {
    fn drop(&mut self) {
        self.pmk.zeroize();
        if let Some((_, key)) = &mut self.group {
            key.zeroize();
        }
    }
}
