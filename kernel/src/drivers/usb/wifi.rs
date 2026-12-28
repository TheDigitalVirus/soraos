//! MT7601U Wi-Fi sticks: the USB side of [`sora_mt7601u`]. The chip is started and searches
//! the channels for networks; when one is named (`/data/etc/wifi.conf`, or `wifi.ssid=` on
//! the command line) and heard, it is joined ([`sora_wifi::station`]) and carries `wlan0`.
//! The driver's thread owns the radio and what arrives; a second thread sends.
//!
//! The firmware is a file of the system image, which is mounted after USB is scanned: the
//! sticks found wait for the `mt7601u` stage, which starts them on a thread of their own.

use alloc::vec::Vec;
use core::time::Duration;

use sora_mt7601u::{Bus, CHANNELS, CHUNK, Error, Firmware, OVERHEAD, RX_BUFFER, Radio, TX_BUFFER};
use sora_wifi::config::Config;
use sora_wifi::frame::{Bss, parse_bss};
use sora_wifi::rsn::Security;
use sora_wifi::scan::{List, Network};
use sora_wifi::station::{Action, Crypto, State, Station};

use super::xhci::{Controller, Device, SUCCESS};
use crate::drivers::virtio::dma::DmaBuf;
use crate::drivers::wlan::{self, Outgoing};
use crate::sync::{Mutex, SpinLock};
use crate::time::Instant;
use crate::{info, sched, warn};

const FIRMWARE: &str = "/lib/firmware/mt7601u.bin";
const CONFIG: &str = "/data/etc/wifi.conf";
const MAX_CONFIG: usize = 4096;
/// Without a beacon of the access point for this long, it is gone.
const LOST: Duration = Duration::from_secs(10);
/// Between tries of a network that did not take us.
const RETRY: Duration = Duration::from_secs(15);
/// Far more than the file has.
const MAX_FIRMWARE: usize = 256 * 1024;
/// Receive buffers under way.
pub(super) const RX_BUFFERS: usize = 4;
/// Time on a channel: two beacon intervals, to hear each access point.
const DWELL: Duration = Duration::from_millis(210);

struct Stick {
    ctrl: &'static Controller,
    dev: Device,
    /// Context indices of the data's bulk IN and the microcontroller's bulk OUT endpoint.
    input: u8,
    out: u8,
    /// And of the bulk OUT endpoint of the frames to send.
    send: u8,
    received: &'static DmaBuf,
}

/// The network being joined or in use. The sending thread makes frames with it.
static STATION: Mutex<Option<Station>> = Mutex::new(None);

static FOUND: SpinLock<Vec<Stick>> = SpinLock::new(Vec::new());

pub(super) fn found(
    ctrl: &'static Controller,
    dev: Device,
    input: u8,
    out: u8,
    send: u8,
    received: &'static DmaBuf,
) {
    FOUND.lock().push(Stick {
        ctrl,
        dev,
        input,
        out,
        send,
        received,
    });
}

struct Link {
    stick: Stick,
    buffer: DmaBuf,
    /// A transfer that did not end still holds the buffer.
    stuck: bool,
}

impl Link {
    fn setup(kind: u8, request: u8, value: u16, index: u16) -> [u8; 8] {
        let ([v0, v1], [i0, i1]) = (value.to_le_bytes(), index.to_le_bytes());
        [kind, request, v0, v1, i0, i1, 0, 0]
    }
}

impl Bus for Link {
    fn read(&mut self, request: u8, value: u16, index: u16, buf: &mut [u8]) -> Result<(), Error> {
        let setup = Self::setup(0xc0, request, value, index);
        let s = &mut self.stick;
        s.ctrl
            .control_in(&mut s.dev, setup, buf)
            .map_err(|_| Error::Usb)
    }

    fn write(&mut self, request: u8, value: u16, index: u16, data: &[u8]) -> Result<(), Error> {
        let setup = Self::setup(0x40, request, value, index);
        let s = &mut self.stick;
        s.ctrl
            .control_out(&mut s.dev, setup, data)
            .map_err(|_| Error::Usb)
    }

    fn command(&mut self, data: &[u8]) -> Result<(), Error> {
        self.buffer.write_bytes(0, data);
        crate::arch::cpu::io_barrier();
        let segment = (self.buffer.pa(0).as_u64(), data.len() as u32);
        let s = &self.stick;
        match s.ctrl.bulk(s.dev.slot, s.out, &[segment]) {
            Ok(e) if e.code() == SUCCESS => Ok(()),
            Ok(_) => Err(Error::Usb),
            Err(_) => {
                self.stuck = true;
                Err(Error::Usb)
            }
        }
    }

    fn delay_ms(&mut self, ms: u32) {
        sched::sleep(Duration::from_millis(u64::from(ms)));
    }
}

fn firmware() -> Result<Vec<u8>, &'static str> {
    let (node, _) = crate::fs::lookup(FIRMWARE).map_err(|_| "is not in the system image")?;
    let size = usize::try_from(node.size()).map_err(|_| "is too large")?;
    if size > MAX_FIRMWARE {
        return Err("is too large");
    }
    let mut bytes = alloc::vec![0; size];
    match node.read_at(0, &mut bytes) {
        Ok(n) if n == size => Ok(bytes),
        _ => Err("cannot be read"),
    }
}

fn run(stick: Stick, file: &[u8]) {
    let place = stick.dev.place();
    let (ctrl, slot) = (stick.ctrl, stick.dev.slot);
    let fw = match Firmware::parse(file) {
        Ok(fw) => fw,
        Err(e) => {
            warn!("wlan: {}: {}", FIRMWARE, e);
            return;
        }
    };
    let Some(buffer) = DmaBuf::new(CHUNK + OVERHEAD) else {
        warn!("wlan: {}: no memory", place);
        return;
    };
    let mut link = Link {
        stick,
        buffer,
        stuck: false,
    };
    let result = sora_mt7601u::start(&mut link, &fw).and_then(|chip| {
        let m = chip.mac;
        info!(
            "wlan: MT7601U {:02x}:{:02x}:{:02x}:{:02x}:{:02x}:{:02x} {}: revision {:04x}, \
             firmware {:04x} build {:04x}",
            m[0],
            m[1],
            m[2],
            m[3],
            m[4],
            m[5],
            place,
            chip.mac_version & 0xffff,
            fw.version,
            fw.build
        );
        for b in 0..RX_BUFFERS {
            ctrl.stream_post(slot, link.stick.input, b, RX_BUFFER);
        }
        let radio = Radio::start(&mut link, m)?;
        wlan::present(m);
        wlan::add_interface(m);
        let send = link.stick.send;
        if sched::spawn("wlan-tx", move || transmit(ctrl, slot, send)).is_err() {
            warn!("wlan: no thread to send with");
        }
        serve(&mut link, radio, m)
    });
    if let Err(e) = result {
        warn!("wlan: MT7601U {}: {}", place, e);
        wlan::failed();
        ctrl.abandon(slot);
        if link.stuck {
            // The controller may still read it.
            core::mem::forget(link.buffer);
        }
    }
}

fn security(s: Security) -> u8 {
    use sora_abi::net;
    match s {
        Security::Open => net::SECURITY_OPEN,
        Security::Wep => net::SECURITY_WEP,
        Security::Wpa => net::SECURITY_WPA,
        Security::Wpa2 => net::SECURITY_WPA2,
        Security::Wpa2Tkip => net::SECURITY_WPA2_TKIP,
        Security::Wpa3 => net::SECURITY_WPA3,
        Security::Enterprise => net::SECURITY_ENTERPRISE,
        _ => net::SECURITY_OTHER,
    }
}

/// The 802.11 frame carries the handshake, which goes at the slowest rate as management does.
fn is_slow(frame: &[u8]) -> bool {
    frame.first().is_some_and(|b| b & 0x0c == 0) || frame.get(30..32) == Some(&[0x88, 0x8e])
}

/// The sending thread: everything that goes to the data endpoint goes through it.
fn transmit(ctrl: &'static Controller, slot: u8, endpoint: u8) {
    let Some(buffer) = DmaBuf::new(TX_BUFFER) else {
        warn!("wlan: no memory to send with");
        return;
    };
    let mut copy = alloc::vec![0u8; TX_BUFFER];
    loop {
        let (frame, protect) = match wlan::next_to_send() {
            Outgoing::Frame { frame, protect } => (frame, protect),
            Outgoing::Ethernet(e) => {
                match STATION.lock().as_mut().and_then(|s| s.send(&e)) {
                    Some(Action::Transmit { frame, protect }) => (frame, protect),
                    _ => {
                        wlan::sent();
                        continue;
                    }
                }
            }
        };
        if let Some(n) = sora_mt7601u::transmit(&frame, protect, is_slow(&frame), &mut copy) {
            buffer.write_bytes(0, &copy[..n]);
            crate::arch::cpu::io_barrier();
            match ctrl.bulk(slot, endpoint, &[(buffer.pa(0).as_u64(), n as u32)]) {
                Ok(e) if e.code() == SUCCESS => {}
                Ok(_) => warn!("wlan: a frame was not sent"),
                Err(why) => {
                    warn!("wlan: sending stops: {}", why);
                    wlan::failed();
                    ctrl.abandon(slot);
                    // The controller may still read it.
                    core::mem::forget(buffer);
                    return;
                }
            }
        }
        wlan::sent();
    }
}

/// Waits at most `timeout` for a transfer of the data endpoint and hands its frames to `f`.
fn take(
    link: &mut Link,
    radio: &Radio,
    timeout: Duration,
    copy: &mut [u8],
    f: &mut dyn FnMut(sora_mt7601u::Received<'_>),
) -> Result<(), Error> {
    let (ctrl, slot, input) = (link.stick.ctrl, link.stick.dev.slot, link.stick.input);
    let Some((buffer, len)) = ctrl.stream_wait(slot, input, timeout) else {
        if !ctrl.stream_runs(slot, input) {
            return Err(Error::Usb);
        }
        return Ok(());
    };
    let n = len.min(copy.len()).min(RX_BUFFER);
    link.stick.received.read_bytes(buffer * RX_BUFFER, &mut copy[..n]);
    ctrl.stream_post(slot, input, buffer, RX_BUFFER);
    radio.receive(&copy[..n], f);
    Ok(())
}

/// Listens on one channel until the dwell is over. The strongest access point of the network
/// `wanted` is kept in `found`.
fn listen(
    link: &mut Link,
    radio: &Radio,
    channel: u8,
    list: &mut List,
    wanted: Option<&[u8]>,
    found: &mut Option<(i8, Bss)>,
    copy: &mut [u8],
) -> Result<(), Error> {
    let end = Instant::now() + DWELL;
    // Bounded: a flood of frames must not keep the radio here.
    for _ in 0..512 {
        let now = Instant::now();
        if now >= end {
            break;
        }
        take(link, radio, end - now, copy, &mut |r| {
            let Some(mut bss) = parse_bss(r.frame) else {
                return;
            };
            list.add(&bss, channel, r.signal);
            if wanted == Some(&bss.ssid[..]) && found.as_ref().is_none_or(|(s, _)| r.signal > *s) {
                if bss.channel == 0 {
                    bss.channel = channel;
                }
                *found = Some((r.signal, bss));
            }
        })?;
    }
    Ok(())
}

type Scanned = (Vec<Network>, Option<Bss>);

fn scan(
    link: &mut Link,
    radio: &mut Radio,
    wanted: Option<&[u8]>,
    copy: &mut [u8],
) -> Result<Scanned, Error> {
    let mut list = List::new();
    let mut found = None;
    radio.listen(link, true)?;
    for channel in CHANNELS {
        radio.tune(link, channel)?;
        listen(link, radio, channel, &mut list, wanted, &mut found, copy)?;
    }
    radio.listen(link, false)?;
    Ok((list.finish(), found.map(|(_, bss)| bss)))
}

fn publish(found: &[Network]) {
    info!("wlan: {} networks", found.len());
    for n in found {
        info!(
            "wlan:   {:?} channel {} {} dBm {:?}",
            alloc::string::String::from_utf8_lossy(&n.ssid),
            n.channel,
            n.signal,
            n.security
        );
    }
    let networks = found.iter().map(|n| {
        let mut to = sora_abi::WlanNetwork {
            ssid_len: n.ssid.len() as u8,
            channel: n.channel,
            security: security(n.security),
            signal: n.signal,
            ..Default::default()
        };
        to.ssid[..n.ssid.len()].copy_from_slice(&n.ssid);
        to
    });
    wlan::scan_finished(networks);
}

/// The network named by the file and the command line, read anew each time.
fn config() -> Option<Config> {
    let mut bytes = alloc::vec![0; MAX_CONFIG];
    let n = crate::fs::lookup(CONFIG)
        .ok()
        .and_then(|(node, _)| node.read_at(0, &mut bytes).ok())
        .unwrap_or(0);
    let file = core::str::from_utf8(&bytes[..n]).unwrap_or("");
    sora_wifi::config::parse(file, crate::bootargs::get())
}

/// Does what the station asks. `Ok(false)`: the link is over.
fn perform(
    link: &mut Link,
    radio: &mut Radio,
    actions: Vec<Action>,
    bss: &Bss,
) -> Result<bool, Error> {
    let mut on = true;
    for action in actions {
        match action {
            Action::Transmit { frame, protect } => wlan::send(Outgoing::Frame { frame, protect }),
            Action::PairwiseKey(key) => {
                // What was queued before the key goes out as it was meant to.
                for _ in 0..100 {
                    if wlan::drained() {
                        break;
                    }
                    link.delay_ms(1);
                }
                radio.pairwise_key(link, &key)?;
            }
            Action::GroupKey { index, key } => radio.group_key(link, index, &key)?,
            Action::Connected => {
                info!(
                    "wlan: connected to {:?}",
                    alloc::string::String::from_utf8_lossy(&bss.ssid)
                );
                wlan::connected(&bss.ssid, bss.channel);
            }
            Action::Deliver(ethernet) => wlan::deliver(ethernet),
            Action::Failed(why) => {
                warn!("wlan: the link ended: {:?}", why);
                on = false;
            }
        }
    }
    Ok(on)
}

/// Joins `bss` and stays with it for as long as it takes us.
fn join(
    link: &mut Link,
    radio: &mut Radio,
    mac: [u8; 6],
    bss: &Bss,
    config: &Config,
    copy: &mut [u8],
) -> Result<(), Error> {
    let psk = match (&config.key, bss.security) {
        (None, _) => None,
        (Some(key), _) => match sora_wifi::wpa::psk(key, &bss.ssid) {
            Some(psk) => Some(psk),
            None => {
                warn!("wlan: the passphrase must have 8 to 63 characters");
                return Ok(());
            }
        },
    };
    let mut nonce = [0u8; 32];
    if psk.is_some() && crate::random::fill(&mut nonce).is_err() {
        warn!("wlan: no entropy source: a secured network cannot be joined");
        return Ok(());
    }
    let station = match Station::new(mac, bss.clone(), psk) {
        Ok(s) => s,
        Err(why) => {
            warn!("wlan: this network cannot be joined: {:?}", why);
            return Ok(());
        }
    };
    info!(
        "wlan: joining {:?} on channel {}",
        alloc::string::String::from_utf8_lossy(&bss.ssid),
        bss.channel
    );
    radio.tune(link, bss.channel)?;
    radio.join(link, bss.bssid)?;
    radio.listen(link, true)?;
    let start = Instant::now();
    let millis = |at: Instant| (at - start).as_millis() as u64;
    let actions = {
        let mut guard = STATION.lock();
        guard.insert(station).start(millis(Instant::now()))
    };
    let mut on = perform(link, radio, actions, bss)?;
    let mut heard = Instant::now();
    let mut frames: Vec<(Vec<u8>, Crypto)> = Vec::new();
    while on {
        take(link, radio, Duration::from_millis(100), copy, &mut |r| {
            let crypto = match (r.decrypted, r.has_iv) {
                (false, _) => Crypto::Clear,
                (true, false) => Crypto::Stripped,
                (true, true) => Crypto::Decrypted,
            };
            // Address 2 is the sender; most of the air is other people's.
            if r.frame.get(10..16) == Some(&bss.bssid[..]) {
                if r.frame.first() == Some(&0x80) {
                    heard = Instant::now();
                } else if frames.try_reserve(1).is_ok() {
                    frames.push((r.frame.to_vec(), crypto));
                }
            }
        })?;
        let now = millis(Instant::now());
        let mut actions = Vec::new();
        {
            let mut guard = STATION.lock();
            let Some(station) = guard.as_mut() else { break };
            for (frame, crypto) in frames.drain(..) {
                actions.extend(station.receive(&frame, crypto, now, &mut || {
                    // Seeded above: this cannot fail.
                    let _ = crate::random::fill(&mut nonce);
                    nonce
                }));
            }
            actions.extend(station.timeout(now));
            if heard.elapsed() > LOST && station.state() != State::Over {
                warn!("wlan: the access point is gone");
                actions.extend(station.leave());
                on = false;
            }
        }
        on &= perform(link, radio, actions, bss)?;
        wlan::scan_declined();
    }
    // What says goodbye still goes out.
    for _ in 0..100 {
        if wlan::drained() {
            break;
        }
        link.delay_ms(1);
    }
    *STATION.lock() = None;
    wlan::disconnected();
    radio.leave(link)
}

/// Searches; joins the network named if it was heard, and searches again when that ends.
fn serve(link: &mut Link, mut radio: Radio, mac: [u8; 6]) -> Result<(), Error> {
    let mut copy = alloc::vec![0u8; RX_BUFFER];
    loop {
        let config = config();
        wlan::scan_started();
        let wanted = config.as_ref().map(|c| &c.ssid[..]);
        let (found, bss) = scan(link, &mut radio, wanted, &mut copy)?;
        publish(&found);
        if let (Some(config), Some(bss)) = (&config, &bss) {
            join(link, &mut radio, mac, bss, config, &mut copy)?;
        }
        // With a network to join, try again by itself.
        wlan::wait_scan_request(config.is_some().then_some(RETRY));
    }
}

/// `LATE_INIT` stage, after the system image is mounted.
pub fn init() {
    let sticks = core::mem::take(&mut *FOUND.lock());
    if sticks.is_empty() {
        return;
    }
    let start = move || match firmware() {
        // One radio is driven: the first stick found.
        Ok(file) => sticks.into_iter().take(1).for_each(|s| run(s, &file)),
        Err(why) => warn!("wlan: {} {}; see `cargo xtask firmware`", FIRMWARE, why),
    };
    if sched::spawn("mt7601u", start).is_err() {
        warn!("wlan: no thread for the driver");
    }
}
