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
        let (mut wifi, wifi_mac) = wifi();
        let address = interface.addr.filter(|_| interface.link_up).map(|(a, _)| a.0);
        // The system has one interface: it is on the cable or on the Wi-Fi.
        let on_wifi = wifi.present && interface.mac == wifi_mac;
        if on_wifi {
            wifi.address = address.filter(|_| wifi.connected);
        }
        let cable = match address {
            _ if !interface.present => Cable::Absent,
            _ if on_wifi => Cable::Down,
            Some(a) => Cable::Up(a),
            None => Cable::Down,
        };
        Some(NetworkStatus { cable, wifi })
    }

    /// Asks for the networks to be searched for again.
    pub fn scan(&self) {
        // What comes of it arrives through the watch.
        let _ = net::wlan(true);
    }
}

/// The Wi-Fi device and its address on the air.
fn wifi() -> (Wifi, [u8; 6]) {
    let Ok(info) = net::wlan(false) else {
        return Default::default();
    };
    let count = (info.count as usize).min(info.networks.len());
    let networks = info.networks[..count].iter().map(|n| {
        let len = usize::from(n.ssid_len).min(n.ssid.len());
        WifiNetwork {
            name: String::from_utf8_lossy(&n.ssid[..len]).into_owned(),
            secured: n.security != nabi::SECURITY_OPEN,
            signal: n.signal,
            connected: n.connected != 0,
        }
    });
    let wifi = Wifi {
        present: info.flags & nabi::WLAN_PRESENT != 0,
        failed: info.flags & nabi::WLAN_FAILED != 0,
        scanning: info.flags & nabi::WLAN_SCANNING != 0,
        connected: info.flags & nabi::WLAN_CONNECTED != 0,
        address: None,
        networks: networks.collect(),
    };
    let mut mac = [0; 6];
    mac.copy_from_slice(&info.mac[..6]);
    (wifi, mac)
}
