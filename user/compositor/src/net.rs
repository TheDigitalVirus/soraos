//! What the panel shows of the network. The kernel's net watch fires when the cable's state or
//! the Wi-Fi list changes: nothing is polled.

use alloc::string::String;

use sora_rt::abi::net as nabi;
use sora_rt::handle::{AsHandle, Handle};
use sora_rt::net::{self, Watch};
use sora_wm::{Cable, NetworkStatus, Wifi, WifiNetwork};

pub struct Network {
    watch: Option<Watch>,
}

impl Network {
    pub fn watch() -> Network {
        Network {
            watch: Watch::new().ok(),
        }
    }

    /// What to wait on.
    pub fn handle(&self) -> Option<&Handle> {
        self.watch.as_ref().map(Watch::as_handle)
    }

    /// How things are now; arms the watch again. `None` without a watch.
    pub fn read(&mut self) -> Option<NetworkStatus> {
        // The interface first: it clears the signal, so a change made meanwhile fires again.
        let interface = self.watch.as_ref()?.interface().ok()?;
        let cable = match interface.addr {
            _ if !interface.present => Cable::Absent,
            Some((a, _)) if interface.link_up => Cable::Up(a.0),
            _ => Cable::Down,
        };
        Some(NetworkStatus {
            cable,
            wifi: wifi(),
        })
    }

    /// Asks for the networks to be searched for again.
    pub fn scan(&self) {
        // What comes of it arrives through the watch.
        let _ = net::wlan(true);
    }
}

fn wifi() -> Wifi {
    let Ok(info) = net::wlan(false) else {
        return Wifi::default();
    };
    let count = (info.count as usize).min(info.networks.len());
    let networks = info.networks[..count].iter().map(|n| {
        let len = usize::from(n.ssid_len).min(n.ssid.len());
        WifiNetwork {
            name: String::from_utf8_lossy(&n.ssid[..len]).into_owned(),
            secured: n.security != nabi::SECURITY_OPEN,
            signal: n.signal,
        }
    });
    Wifi {
        present: info.flags & nabi::WLAN_PRESENT != 0,
        failed: info.flags & nabi::WLAN_FAILED != 0,
        scanning: info.flags & nabi::WLAN_SCANNING != 0,
        networks: networks.collect(),
    }
}
