//! What the system knows of its Wi-Fi: the driver fills it, `WLAN_INFO` reads it, and a
//! net watch fires when it changes. One device.

use core::sync::atomic::{AtomicBool, Ordering};

use sora_abi::{WlanInfo, WlanNetwork, net};

use crate::sync::{SpinLock, WaitQueue};

static INFO: SpinLock<WlanInfo> = SpinLock::new(WlanInfo {
    flags: 0,
    count: 0,
    scans: 0,
    mac: [0; 6],
    _pad: [0; 2],
    networks: [WlanNetwork {
        ssid: [0; 32],
        ssid_len: 0,
        channel: 0,
        security: 0,
        signal: 0,
        _pad: [0; 4],
    }; sora_abi::WLAN_NETWORKS],
});
static ASKED: AtomicBool = AtomicBool::new(false);
static WAKE: WaitQueue = WaitQueue::new();

fn change(f: impl FnOnce(&mut WlanInfo)) {
    f(&mut INFO.lock());
    crate::net::notify_watches();
}

pub fn info() -> WlanInfo {
    *INFO.lock()
}

pub fn present(mac: [u8; 6]) {
    change(|i| {
        i.flags |= net::WLAN_PRESENT;
        i.mac = mac;
    });
}

pub fn failed() {
    change(|i| {
        i.flags = i.flags & net::WLAN_PRESENT | net::WLAN_FAILED;
        i.count = 0;
    });
}

pub fn scan_started() {
    ASKED.store(false, Ordering::Release);
    change(|i| i.flags |= net::WLAN_SCANNING);
}

pub fn scan_finished(networks: impl Iterator<Item = WlanNetwork>) {
    change(|i| {
        let mut count = 0;
        for (to, from) in i.networks.iter_mut().zip(networks) {
            *to = from;
            count += 1;
        }
        i.count = count;
        i.scans = i.scans.wrapping_add(1);
        i.flags &= !net::WLAN_SCANNING;
    });
}

/// Asks the driver for a new scan; one asked for or under way counts.
pub fn request_scan() {
    {
        let mut i = INFO.lock();
        let ready = i.flags & (net::WLAN_PRESENT | net::WLAN_FAILED) == net::WLAN_PRESENT;
        if !ready || i.flags & net::WLAN_SCANNING != 0 {
            return;
        }
        i.flags |= net::WLAN_SCANNING;
    }
    ASKED.store(true, Ordering::Release);
    WAKE.wake_all();
    crate::net::notify_watches();
}

/// The driver sleeps here until a scan is asked for.
pub fn wait_scan_request() {
    WAKE.wait_until(|| ASKED.load(Ordering::Acquire));
}
