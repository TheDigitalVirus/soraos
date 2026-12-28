//! The system's side of its Wi-Fi, whatever the chip: what it knows of it (the driver fills
//! it, `WLAN_INFO` reads it, a net watch fires when it changes) and the network interface
//! `wlan0`, which hands the driver what there is to send and takes what arrived. One device.

use alloc::collections::VecDeque;
use alloc::vec::Vec;
use core::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use core::time::Duration;

use sora_abi::{WlanInfo, WlanNetwork, net};

use crate::drivers::net::NetDevice;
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
        connected: 0,
        _pad: [0; 3],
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
    set_link(false);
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

/// The driver sleeps here until a scan is asked for, at most `timeout`.
pub fn wait_scan_request(timeout: Option<Duration>) {
    let asked = || ASKED.load(Ordering::Acquire);
    match timeout {
        Some(t) => {
            WAKE.wait_timeout(asked, t);
        }
        None => WAKE.wait_until(asked),
    }
}

/// Joined to the network `ssid` on `channel`: the link is up.
pub fn connected(ssid: &[u8], channel: u8) {
    set_link(true);
    change(|i| {
        i.flags |= net::WLAN_CONNECTED;
        for n in i.networks.iter_mut().take(i.count as usize) {
            let same = n.channel == channel && n.ssid.get(..usize::from(n.ssid_len)) == Some(ssid);
            n.connected = u8::from(same);
        }
    });
}

pub fn disconnected() {
    set_link(false);
    change(|i| {
        i.flags &= !net::WLAN_CONNECTED;
        i.networks.iter_mut().for_each(|n| n.connected = 0);
    });
}

/// A search asked for while joined: the radio stays where it is.
pub fn scan_declined() {
    if ASKED.swap(false, Ordering::AcqRel) {
        change(|i| i.flags &= !net::WLAN_SCANNING);
    }
}

// ---- the interface ---------------------------------------------------------------------------

/// Frames waiting to be sent or to be read, at most.
const QUEUE: usize = 64;
/// Longest Ethernet frame of the interface.
const MAX_ETHERNET: usize = 1514;

pub enum Outgoing {
    /// From the network stack, to be made an 802.11 frame.
    Ethernet(Vec<u8>),
    /// An 802.11 frame of the station's own.
    Frame { frame: Vec<u8>, protect: bool },
}

static TX: SpinLock<VecDeque<Outgoing>> = SpinLock::new(VecDeque::new());
static TX_WAKE: WaitQueue = WaitQueue::new();
/// A frame taken from the queue is on its way.
static SENDING: AtomicBool = AtomicBool::new(false);
static RX: SpinLock<VecDeque<Vec<u8>>> = SpinLock::new(VecDeque::new());
static DROPPED: AtomicU64 = AtomicU64::new(0);
static UP: AtomicBool = AtomicBool::new(false);

fn set_link(up: bool) {
    if UP.swap(up, Ordering::AcqRel) != up {
        if !up {
            TX.lock().clear();
            RX.lock().clear();
        }
        crate::drivers::net::wake();
    }
}

/// Queues a frame for the driver; a full queue drops it.
pub fn send(frame: Outgoing) {
    {
        let mut q = TX.lock();
        if q.len() >= QUEUE {
            DROPPED.fetch_add(1, Ordering::Relaxed);
            return;
        }
        q.push_back(frame);
    }
    TX_WAKE.wake_all();
}

/// The next frame to send, sleeping until there is one. [`sent`] follows it.
pub fn next_to_send() -> Outgoing {
    loop {
        TX_WAKE.wait_until(|| !TX.lock().is_empty());
        let mut q = TX.lock();
        if let Some(frame) = q.pop_front() {
            SENDING.store(true, Ordering::Release);
            // The stack found no room: there is some now.
            if q.len() == QUEUE - 1 {
                crate::drivers::net::wake();
            }
            return frame;
        }
    }
}

pub fn sent() {
    SENDING.store(false, Ordering::Release);
}

/// Nothing queued and nothing on its way.
pub fn drained() -> bool {
    TX.lock().is_empty() && !SENDING.load(Ordering::Acquire)
}

/// An Ethernet frame that arrived.
pub fn deliver(frame: Vec<u8>) {
    {
        let mut q = RX.lock();
        if q.len() >= QUEUE || frame.len() > MAX_ETHERNET {
            DROPPED.fetch_add(1, Ordering::Relaxed);
            return;
        }
        q.push_back(frame);
    }
    crate::drivers::net::wake();
}

struct Interface {
    mac: [u8; 6],
    /// The buffer of the next frame; the stack fills one at a time.
    slot: SpinLock<Vec<u8>>,
}

impl NetDevice for Interface {
    fn name(&self) -> &str {
        "wlan0"
    }
    fn mac(&self) -> [u8; 6] {
        self.mac
    }
    fn link_up(&self) -> bool {
        UP.load(Ordering::Acquire)
    }
    fn mtu(&self) -> usize {
        1500
    }
    fn receive(&self, budget: usize, f: &mut dyn FnMut(&[u8])) -> usize {
        let mut n = 0;
        while n < budget {
            let Some(frame) = RX.lock().pop_front() else {
                break;
            };
            f(&frame);
            n += 1;
        }
        n
    }
    fn tx_slot(&self) -> Option<(*mut u8, usize)> {
        if TX.lock().len() >= QUEUE {
            return None;
        }
        let mut slot = self.slot.lock();
        Some((slot.as_mut_ptr(), slot.len()))
    }
    fn tx_commit(&self, len: usize) {
        let frame = {
            let slot = self.slot.lock();
            let Some(bytes) = slot.get(..len) else { return };
            let mut frame = Vec::new();
            if frame.try_reserve_exact(len).is_err() {
                DROPPED.fetch_add(1, Ordering::Relaxed);
                return;
            }
            frame.extend_from_slice(bytes);
            frame
        };
        if self.link_up() {
            send(Outgoing::Ethernet(frame));
        }
    }
    fn tx_flush(&self) {}
    fn rx_dropped(&self) -> u64 {
        DROPPED.load(Ordering::Relaxed)
    }
}

/// Makes the interface `wlan0`, without a link until a network is joined.
pub fn add_interface(mac: [u8; 6]) {
    let interface = alloc::boxed::Box::leak(alloc::boxed::Box::new(Interface {
        mac,
        slot: SpinLock::new(alloc::vec![0; MAX_ETHERNET]),
    }));
    crate::drivers::net::register(interface);
}
