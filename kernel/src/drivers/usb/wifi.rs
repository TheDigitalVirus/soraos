//! MT7601U Wi-Fi sticks: the USB side of [`sora_mt7601u`]. So far the chip is woken, given
//! its firmware and asked for its address; the radio is not driven yet.
//!
//! The firmware is a file of the system image, which is mounted after USB is scanned: the
//! sticks found wait for the `mt7601u` stage, which starts them on a thread of their own.

use alloc::vec::Vec;
use core::time::Duration;

use sora_mt7601u::{Bus, CHUNK, Error, Firmware, OVERHEAD};

use super::xhci::{Controller, Device, SUCCESS};
use crate::drivers::virtio::dma::DmaBuf;
use crate::sync::SpinLock;
use crate::{info, sched, warn};

const FIRMWARE: &str = "/lib/firmware/mt7601u.bin";
/// Far more than the file has.
const MAX_FIRMWARE: usize = 256 * 1024;

struct Stick {
    ctrl: &'static Controller,
    dev: Device,
    /// Context index of the microcontroller's bulk OUT endpoint.
    out: u8,
}

static FOUND: SpinLock<Vec<Stick>> = SpinLock::new(Vec::new());

pub(super) fn found(ctrl: &'static Controller, dev: Device, out: u8) {
    FOUND.lock().push(Stick { ctrl, dev, out });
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
    match sora_mt7601u::start(&mut link, &fw) {
        Ok(chip) => {
            let m = chip.mac;
            info!(
                "wlan: MT7601U {:02x}:{:02x}:{:02x}:{:02x}:{:02x}:{:02x} {}: revision {:04x}, \
                 firmware {:04x} build {:04x}; the radio is not supported yet",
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
        }
        Err(e) => {
            warn!("wlan: MT7601U {}: {}", place, e);
            ctrl.abandon(slot);
            if link.stuck {
                // The controller may still read it.
                core::mem::forget(link.buffer);
            }
        }
    }
}

/// `LATE_INIT` stage, after the system image is mounted.
pub fn init() {
    let sticks = core::mem::take(&mut *FOUND.lock());
    if sticks.is_empty() {
        return;
    }
    let start = move || match firmware() {
        Ok(file) => sticks.into_iter().for_each(|s| run(s, &file)),
        Err(why) => warn!("wlan: {} {}; see `cargo xtask firmware`", FIRMWARE, why),
    };
    if sched::spawn("mt7601u", start).is_err() {
        warn!("wlan: no thread for the driver");
    }
}
