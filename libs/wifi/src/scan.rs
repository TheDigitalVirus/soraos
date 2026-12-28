//! The networks a scan has heard: one entry per name and kind of protection, with the
//! strongest signal it was heard with. Names come from the air: any bytes.

use alloc::vec::Vec;

use crate::frame::Bss;
use crate::rsn::Security;

/// Networks kept; past that, a weaker one gives way to a stronger one.
pub const MAX_NETWORKS: usize = 32;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Network {
    pub ssid: Vec<u8>,
    pub bssid: [u8; 6],
    pub channel: u8,
    pub security: Security,
    /// dBm.
    pub signal: i8,
}

#[derive(Default)]
pub struct List {
    networks: Vec<Network>,
}

impl List {
    pub fn new() -> List {
        List::default()
    }

    /// A beacon heard on `channel` with `signal`. Hidden networks are left out.
    pub fn add(&mut self, bss: &Bss, channel: u8, signal: i8) {
        if bss.ssid.len() > 32 || bss.ssid.iter().all(|&b| b == 0) {
            return;
        }
        let found = Network {
            ssid: bss.ssid.clone(),
            bssid: bss.bssid,
            channel: if bss.channel == 0 {
                channel
            } else {
                bss.channel
            },
            security: bss.security,
            signal,
        };
        let same = |n: &&mut Network| n.ssid == found.ssid && n.security == found.security;
        if let Some(n) = self.networks.iter_mut().find(same) {
            if found.signal > n.signal {
                *n = found;
            }
        } else if self.networks.len() < MAX_NETWORKS {
            self.networks.push(found);
        } else if let Some(weakest) = self.networks.iter_mut().min_by_key(|n| n.signal)
            && weakest.signal < found.signal
        {
            *weakest = found;
        }
    }

    /// The strongest first.
    pub fn finish(mut self) -> Vec<Network> {
        self.networks
            .sort_by(|a, b| b.signal.cmp(&a.signal).then_with(|| a.ssid.cmp(&b.ssid)));
        self.networks
    }
}
