//! MT7601U Wi-Fi sticks: the USB side of [`sora_mt7601u`]. The chip is started, then
//! listens for the networks' beacons on each channel whenever a scan is asked for. Nothing
//! is transmitted yet: joining a network comes later.
//!
//! The firmware is a file of the system image, which is mounted after USB is scanned: the
//! sticks found wait for the `mt7601u` stage, which starts them on a thread of their own.

use alloc::vec::Vec;
use core::time::Duration;

use sora_mt7601u::{Bus, CHANNELS, CHUNK, Error, Firmware, OVERHEAD, RX_BUFFER, Radio};
use sora_wifi::frame::parse_bss;
use sora_wifi::rsn::Security;
use sora_wifi::scan::{List, Network};

use super::xhci::{Controller, Device, SUCCESS};
use crate::drivers::virtio::dma::DmaBuf;
use crate::drivers::wlan;
use crate::sync::SpinLock;
use crate::time::Instant;
use crate::{info, sched, warn};

const FIRMWARE: &str = "/lib/firmware/mt7601u.bin";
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
    received: &'static DmaBuf,
}

static FOUND: SpinLock<Vec<Stick>> = SpinLock::new(Vec::new());

pub(super) fn found(
    ctrl: &'static Controller,
    dev: Device,
    input: u8,
    out: u8,
    received: &'static DmaBuf,
) {
    FOUND.lock().push(Stick {
        ctrl,
        dev,
        input,
        out,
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
        serve(&mut link, radio)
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

/// Listens on one channel until the dwell is over.
fn listen(
    link: &mut Link,
    radio: &Radio,
    channel: u8,
    list: &mut List,
    copy: &mut [u8],
) -> Result<(), Error> {
    let (ctrl, slot, input) = (link.stick.ctrl, link.stick.dev.slot, link.stick.input);
    let memory = link.stick.received;
    let end = Instant::now() + DWELL;
    // Bounded: a flood of frames must not keep the radio here.
    for _ in 0..512 {
        let now = Instant::now();
        if now >= end {
            break;
        }
        let Some((buffer, len)) = ctrl.stream_wait(slot, input, end - now) else {
            if !ctrl.stream_runs(slot, input) {
                return Err(Error::Usb);
            }
            continue;
        };
        let n = len.min(copy.len()).min(RX_BUFFER);
        memory.read_bytes(buffer * RX_BUFFER, &mut copy[..n]);
        ctrl.stream_post(slot, input, buffer, RX_BUFFER);
        radio.receive(&copy[..n], &mut |r| {
            if let Some(bss) = parse_bss(r.frame) {
                list.add(&bss, channel, r.signal);
            }
        });
    }
    Ok(())
}

fn scan(link: &mut Link, radio: &mut Radio, copy: &mut [u8]) -> Result<Vec<Network>, Error> {
    let mut list = List::new();
    radio.listen(link, true)?;
    for channel in CHANNELS {
        radio.tune(link, channel)?;
        listen(link, radio, channel, &mut list, copy)?;
    }
    radio.listen(link, false)?;
    Ok(list.finish())
}

/// Scans once, then whenever one is asked for.
fn serve(link: &mut Link, mut radio: Radio) -> Result<(), Error> {
    let mut copy = alloc::vec![0u8; RX_BUFFER];
    loop {
        wlan::scan_started();
        let found = scan(link, &mut radio, &mut copy)?;
        info!("wlan: {} networks", found.len());
        for n in &found {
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
        wlan::wait_scan_request();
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
