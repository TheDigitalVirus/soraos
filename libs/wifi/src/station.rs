//! A station and one access point: authentication, association, the WPA2 handshake, then
//! Ethernet frames both ways. Time is in milliseconds and is given by the caller.

use alloc::vec::Vec;

use crate::Mac;
use crate::frame::{self, Bss, Header};
use crate::rsn::Security;
use crate::wpa::{Step, Supplicant};

/// Each authentication or association attempt.
const ANSWER_MS: u64 = 500;
const ATTEMPTS: u8 = 4;
/// The whole handshake: a wrong passphrase ends here.
const HANDSHAKE_MS: u64 = 5000;
/// Reason codes (802.11 table 9-49).
const REASON_LEAVING: u16 = 3;
const REASON_ELEMENT_DIFFERS: u16 = 17;

/// What the chip did to a received frame.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Crypto {
    /// Nothing: it arrived unprotected (or could not be decrypted).
    Clear,
    /// Decrypted; CCMP header and MIC removed.
    Stripped,
    /// Decrypted, MIC removed, the 8 bytes of CCMP header still before the data: the packet
    /// number is checked here.
    Decrypted,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Failure {
    /// A network we cannot join, or a key given to an open one (or the other way round).
    Unsupported(Security),
    NoAnswer,
    /// The status code of the refusal.
    Refused(u16),
    /// The handshake did not finish: most likely a wrong passphrase.
    Handshake,
    /// The access point ended the link, with this reason code.
    Dropped(u16),
    Downgrade,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Action {
    /// An 802.11 frame to send; `protect`: encrypt it with the pairwise key.
    Transmit {
        frame: Vec<u8>,
        protect: bool,
    },
    PairwiseKey([u8; 16]),
    GroupKey {
        index: u8,
        key: [u8; 16],
    },
    Connected,
    /// An Ethernet frame that arrived.
    Deliver(Vec<u8>),
    /// The end: this `Station` does nothing more.
    Failed(Failure),
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum State {
    Idle,
    Authenticating,
    Associating,
    Handshaking,
    Connected,
    Over,
}

pub struct Station {
    own: Mac,
    bss: Bss,
    state: State,
    supplicant: Option<Supplicant>,
    deadline: Option<u64>,
    attempts: u8,
    sequence: u16,
    /// The last received sequence number per traffic class (one more for frames without).
    seen: [Option<u16>; 17],
    /// The highest packet number per traffic class, for each of the two keys.
    packets: [[u64; 17]; 2],
}

impl Station {
    /// `psk`: from [`crate::wpa::psk`] for a WPA2 network, `None` for an open one.
    pub fn new(own: Mac, bss: Bss, psk: Option<[u8; 32]>) -> Result<Station, Failure> {
        let supplicant = match (bss.security, psk) {
            (Security::Open, None) => None,
            (Security::Wpa2, Some(psk)) => Some(Supplicant::new(psk, own, bss.bssid, &bss.rsn)),
            (security, _) => return Err(Failure::Unsupported(security)),
        };
        Ok(Station {
            own,
            bss,
            state: State::Idle,
            supplicant,
            deadline: None,
            attempts: 0,
            sequence: 0,
            seen: [None; 17],
            packets: [[0; 17]; 2],
        })
    }

    pub fn state(&self) -> State {
        self.state
    }

    pub fn bss(&self) -> &Bss {
        &self.bss
    }

    /// When [`timeout`](Self::timeout) wants to be called.
    pub fn deadline(&self) -> Option<u64> {
        self.deadline
    }

    fn next_sequence(&mut self) -> u16 {
        self.sequence = (self.sequence + 1) & 0x0fff;
        self.sequence
    }

    pub fn start(&mut self, now: u64) -> Vec<Action> {
        if self.state != State::Idle {
            return Vec::new();
        }
        self.state = State::Authenticating;
        alloc::vec![self.request(now)]
    }

    /// The request of the current step, and its deadline.
    fn request(&mut self, now: u64) -> Action {
        self.attempts += 1;
        self.deadline = Some(now + ANSWER_MS);
        let seq = self.next_sequence();
        let frame = if self.state == State::Authenticating {
            frame::authentication(self.own, self.bss.bssid, seq)
        } else {
            frame::association_request(self.own, &self.bss, self.supplicant.is_some(), seq)
        };
        Action::Transmit {
            frame,
            protect: false,
        }
    }

    fn fail(&mut self, why: Failure) -> Vec<Action> {
        self.state = State::Over;
        self.deadline = None;
        alloc::vec![Action::Failed(why)]
    }

    fn goodbye(&mut self, reason: u16) -> Action {
        let seq = self.next_sequence();
        Action::Transmit {
            frame: frame::deauthentication(self.own, self.bss.bssid, reason, seq),
            protect: false,
        }
    }

    pub fn timeout(&mut self, now: u64) -> Vec<Action> {
        if self.deadline.is_none_or(|d| now < d) {
            return Vec::new();
        }
        match self.state {
            State::Authenticating | State::Associating if self.attempts < ATTEMPTS => {
                alloc::vec![self.request(now)]
            }
            State::Authenticating | State::Associating => self.fail(Failure::NoAnswer),
            State::Handshaking => {
                let mut out = alloc::vec![self.goodbye(REASON_LEAVING)];
                out.extend(self.fail(Failure::Handshake));
                out
            }
            _ => {
                self.deadline = None;
                Vec::new()
            }
        }
    }

    /// Leaves the network.
    pub fn leave(&mut self) -> Vec<Action> {
        if matches!(self.state, State::Idle | State::Over) {
            return Vec::new();
        }
        let out = alloc::vec![self.goodbye(REASON_LEAVING)];
        self.state = State::Over;
        self.deadline = None;
        out
    }

    /// An Ethernet frame to send. `None`: not connected, not from our address, or not
    /// Ethernet II.
    pub fn send(&mut self, ethernet: &[u8]) -> Option<Action> {
        if self.state != State::Connected || ethernet.get(6..12) != Some(&self.own[..]) {
            return None;
        }
        let protect = self.supplicant.is_some();
        let seq = self.next_sequence();
        let frame = frame::data_to_ap(self.bss.bssid, ethernet, protect, seq)?;
        Some(Action::Transmit { frame, protect })
    }

    /// An 802.11 frame from the air. `nonce` gives 32 random bytes when the handshake needs
    /// them.
    pub fn receive(
        &mut self,
        f: &[u8],
        crypto: Crypto,
        now: u64,
        nonce: &mut dyn FnMut() -> [u8; 32],
    ) -> Vec<Action> {
        let Some(h) = Header::parse(f) else {
            return Vec::new();
        };
        let to_us = h.addr1 == self.own;
        if matches!(self.state, State::Idle | State::Over)
            || h.addr2 != self.bss.bssid
            || !(to_us || h.addr1[0] & 1 != 0)
            || h.flags & frame::MORE_FRAGMENTS != 0
            || h.sequence & 0x0f != 0
        {
            return Vec::new();
        }
        if to_us && self.repeated(&h) {
            return Vec::new();
        }
        let body = &f[h.len..];
        match h.kind {
            frame::MANAGEMENT => self.management(&h, body, now),
            _ => self.data(&h, body, crypto, nonce),
        }
    }

    fn class(h: &Header) -> usize {
        h.qos.map_or(16, |q| usize::from(q & 0x0f))
    }

    /// A retransmission of a frame already taken (its acknowledgement was lost).
    fn repeated(&mut self, h: &Header) -> bool {
        if h.kind != frame::DATA {
            return false;
        }
        let class = Self::class(h);
        let repeat = h.flags & frame::RETRY != 0 && self.seen[class] == Some(h.sequence);
        self.seen[class] = Some(h.sequence);
        repeat
    }

    fn management(&mut self, h: &Header, body: &[u8], now: u64) -> Vec<Action> {
        let word = |at: usize| Some(u16::from_le_bytes(*body.get(at..at + 2)?.first_chunk()?));
        match h.subtype {
            frame::DEAUTH | frame::DISASSOC => {
                let reason = word(0).unwrap_or(0);
                self.fail(Failure::Dropped(reason))
            }
            frame::AUTH if self.state == State::Authenticating && h.addr1 == self.own => {
                // Algorithm, transaction number, status.
                if word(0) != Some(0) || word(2) != Some(2) {
                    return Vec::new();
                }
                match word(4) {
                    Some(0) => {
                        self.state = State::Associating;
                        self.attempts = 0;
                        alloc::vec![self.request(now)]
                    }
                    Some(status) => self.fail(Failure::Refused(status)),
                    None => Vec::new(),
                }
            }
            frame::ASSOC_RESPONSE if self.state == State::Associating && h.addr1 == self.own => {
                // Capability, status, association ID.
                match word(2) {
                    Some(0) if self.supplicant.is_some() => {
                        self.state = State::Handshaking;
                        self.deadline = Some(now + HANDSHAKE_MS);
                        Vec::new()
                    }
                    Some(0) => {
                        self.state = State::Connected;
                        self.deadline = None;
                        alloc::vec![Action::Connected]
                    }
                    Some(status) => self.fail(Failure::Refused(status)),
                    None => Vec::new(),
                }
            }
            _ => Vec::new(),
        }
    }

    fn data(
        &mut self,
        h: &Header,
        mut body: &[u8],
        crypto: Crypto,
        nonce: &mut dyn FnMut() -> [u8; 32],
    ) -> Vec<Action> {
        // Only plain data and QoS data carry a frame; no aggregates were asked for.
        if h.flags & (frame::FROM_DS | frame::TO_DS) != frame::FROM_DS
            || h.subtype & !8 != 0
            || h.qos.is_some_and(|q| q & 0x80 != 0)
            || !matches!(self.state, State::Handshaking | State::Connected)
            // Our own broadcast, sent back by the access point.
            || h.addr3 == self.own
        {
            return Vec::new();
        }
        let protected = h.flags & frame::PROTECTED != 0;
        if protected != (crypto != Crypto::Clear) {
            return Vec::new();
        }
        if crypto == Crypto::Decrypted {
            let Some((ccmp, rest)) = body.split_first_chunk::<8>() else {
                return Vec::new();
            };
            let packet =
                u64::from_le_bytes([ccmp[0], ccmp[1], ccmp[4], ccmp[5], ccmp[6], ccmp[7], 0, 0]);
            let group = usize::from(h.addr1[0] & 1);
            let last = &mut self.packets[group][Self::class(h)];
            if packet <= *last {
                return Vec::new();
            }
            *last = packet;
            body = rest;
        }
        let Some(ethernet) = frame::data_from_ap(h, body) else {
            return Vec::new();
        };
        if ethernet[12..14] == frame::ETHERTYPE_EAPOL.to_be_bytes() {
            // Protected or not: the handshake's messages carry their own proof.
            return if h.addr1 == self.own {
                self.eapol(&ethernet[14..], protected, nonce)
            } else {
                Vec::new()
            };
        }
        // In a secured network nothing else is taken in the clear.
        if self.state != State::Connected || (self.supplicant.is_some() && !protected) {
            return Vec::new();
        }
        alloc::vec![Action::Deliver(ethernet)]
    }

    fn eapol(
        &mut self,
        message: &[u8],
        protected: bool,
        nonce: &mut dyn FnMut() -> [u8; 32],
    ) -> Vec<Action> {
        let Some(supplicant) = &mut self.supplicant else {
            return Vec::new();
        };
        let steps = supplicant.receive(message, nonce);
        let mut out = Vec::new();
        for step in steps {
            match step {
                Step::Send(answer) => {
                    let mut e = Vec::with_capacity(14 + answer.len());
                    e.extend_from_slice(&self.bss.bssid);
                    e.extend_from_slice(&self.own);
                    e.extend_from_slice(&frame::ETHERTYPE_EAPOL.to_be_bytes());
                    e.extend_from_slice(&answer);
                    let seq = self.next_sequence();
                    if let Some(frame) = frame::data_to_ap(self.bss.bssid, &e, protected, seq) {
                        out.push(Action::Transmit {
                            frame,
                            protect: protected,
                        });
                    }
                }
                Step::PairwiseKey(key) => {
                    self.packets[0] = [0; 17];
                    out.push(Action::PairwiseKey(key));
                }
                Step::GroupKey { index, key, packet } => {
                    self.packets[1] = [packet; 17];
                    out.push(Action::GroupKey { index, key });
                }
                Step::Done => {
                    if self.state == State::Handshaking {
                        self.state = State::Connected;
                        self.deadline = None;
                        out.push(Action::Connected);
                    }
                }
                Step::Downgrade => {
                    out.push(self.goodbye(REASON_ELEMENT_DIFFERS));
                    out.extend(self.fail(Failure::Downgrade));
                }
            }
        }
        out
    }
}
