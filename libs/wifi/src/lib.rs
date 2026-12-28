//! # sora-wifi — joining a WiFi network
//!
//! The part of an 802.11 station that needs no radio: reading beacons, joining an open or a
//! WPA2-Personal network and carrying Ethernet frames over it. A pure library (`no_std` +
//! `alloc`, no syscalls): the driver feeds it frames and the time, and does what the returned
//! [`station::Action`]s say. Encryption of data frames is the chip's (CCMP in hardware).
//!
//! | module | what |
//! |---|---|
//! | [`frame`] | 802.11 headers, beacons, the frames a station sends, data as Ethernet |
//! | [`rsn`] | the security a network announces, and whether it is one we can join |
//! | [`eapol`] | EAPOL-Key messages |
//! | [`wpa`] | passphrase to key, key derivation, the supplicant's handshakes |
//! | [`scan`] | the list of networks a scan has heard |
//! | [`config`] | which network to join, as the system is told |
//! | [`station`] | the states from authentication to a connected link |
//!
//! Not here: WPA3 (SAE), WPA and TKIP, 802.1X, management frame protection, 802.11n rates and
//! aggregation (the association asks for none, so an access point sends plain frames), power
//! saving, roaming.
//!
//! Everything received is hostile: lengths are checked, a message that fails a check is
//! dropped, and a key is never installed twice (a repeated third message would otherwise
//! restart the packet numbers).

#![no_std]
#![forbid(unsafe_code)]

extern crate alloc;

pub mod config;
pub mod eapol;
pub mod frame;
pub mod rsn;
pub mod scan;
pub mod station;
pub mod wpa;

/// An IEEE 802 address.
pub type Mac = [u8; 6];
