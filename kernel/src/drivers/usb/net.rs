//! Ethernet adapters of the CDC ECM class: one frame per bulk transfer, and notifications
//! of the cable on an interrupt endpoint.
//!
//! Receive buffers are all posted; the network thread takes the filled ones and posts them
//! again. Transmit buffers come back as their transfers end. Any of these wakes the network
//! thread.

use alloc::boxed::Box;
use alloc::string::String;
use core::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use super::ring::Ring;
use super::stream::Stream;
use super::xhci::Controller;
use crate::arch::cpu;
use crate::drivers::net::{self, NetDevice};
use crate::drivers::virtio::dma::DmaBuf;
use crate::info;
use crate::sync::SpinLock;

const BUFFER: usize = 2048;
const RX_BUFFERS: usize = 32;
const TX_BUFFERS: usize = 16;
const NOTICE: usize = 64;
const NOTICES: usize = 4;
/// Longest frame an adapter is given or may give.
const MAX_FRAME: usize = 1514;
/// CDC notification "network connection": the value says whether there is one.
const NETWORK_CONNECTION: u8 = 0;

/// An endpoint ready for its stream: context index, ring and packet size.
pub(super) type Pipe = (u8, Ring, usize);

struct Adapter {
    name: String,
    ctrl: &'static Controller,
    slot: u8,
    mac: [u8; 6],
    rx: u8,
    tx: u8,
    notify: Option<u8>,
    rx_mem: &'static DmaBuf,
    tx_mem: &'static DmaBuf,
    notify_mem: &'static DmaBuf,
    /// The transmit buffer handed out and not yet committed.
    reserved: SpinLock<Option<usize>>,
    /// Up until the device says otherwise: not every one says anything.
    link: AtomicBool,
    rx_dropped: AtomicU64,
}

impl Adapter {
    fn read_notices(&self) {
        let Some(dci) = self.notify else { return };
        while let Some((buffer, len)) = self.ctrl.stream_take(self.slot, dci) {
            let mut n = [0u8; 8];
            if len >= n.len() {
                cpu::io_barrier();
                self.notify_mem.read_bytes(buffer * NOTICE, &mut n);
                if n[1] == NETWORK_CONNECTION {
                    self.link.store(n[2] != 0, Ordering::Release);
                }
            }
            self.ctrl.stream_post(self.slot, dci, buffer, NOTICE);
        }
    }
}

impl NetDevice for Adapter {
    fn name(&self) -> &str {
        &self.name
    }

    fn mac(&self) -> [u8; 6] {
        self.mac
    }

    fn link_up(&self) -> bool {
        self.read_notices();
        self.link.load(Ordering::Acquire) && self.ctrl.stream_runs(self.slot, self.rx)
    }

    fn mtu(&self) -> usize {
        1500
    }

    fn receive(&self, budget: usize, f: &mut dyn FnMut(&[u8])) -> usize {
        let mut n = 0;
        while n < budget {
            let Some((buffer, len)) = self.ctrl.stream_take(self.slot, self.rx) else {
                break;
            };
            if len > 0 && len <= MAX_FRAME {
                cpu::io_barrier();
                let va = self.rx_mem.va(buffer * BUFFER);
                // SAFETY: the transfer into this buffer has ended (it was taken from the
                // stream), so the controller does not write it until it is posted below;
                // `len <= BUFFER`; the slice does not outlive this iteration.
                f(unsafe { core::slice::from_raw_parts(va as *const u8, len) });
            } else {
                self.rx_dropped.fetch_add(1, Ordering::Relaxed);
            }
            self.ctrl.stream_post(self.slot, self.rx, buffer, BUFFER);
            n += 1;
        }
        n
    }

    fn tx_slot(&self) -> Option<(*mut u8, usize)> {
        let mut reserved = self.reserved.lock();
        if reserved.is_none() {
            *reserved = self
                .ctrl
                .stream_take(self.slot, self.tx)
                .map(|(buffer, _)| buffer);
        }
        let buffer = (*reserved)?;
        Some((self.tx_mem.va(buffer * BUFFER) as *mut u8, MAX_FRAME))
    }

    fn tx_commit(&self, len: usize) {
        let Some(buffer) = self.reserved.lock().take() else {
            return;
        };
        cpu::io_barrier();
        self.ctrl
            .stream_post(self.slot, self.tx, buffer, len.min(MAX_FRAME));
    }

    // Each commit rings the doorbell.
    fn tx_flush(&self) {}

    fn rx_dropped(&self) -> u64 {
        self.rx_dropped.load(Ordering::Relaxed)
    }
}

/// Starts an adapter whose endpoints `ctrl` has configured: `streams` are the receive one
/// and the transmit one.
pub(super) fn attach(
    ctrl: &'static Controller,
    slot: u8,
    place: &str,
    mac: [u8; 6],
    streams: alloc::vec::Vec<Pipe>,
    notify: Option<Pipe>,
) -> Result<(), &'static str> {
    let memory = |bytes| -> Result<&'static DmaBuf, &'static str> {
        Ok(Box::leak(Box::new(DmaBuf::new(bytes).ok_or("no memory")?)))
    };
    let rx_mem = memory(RX_BUFFERS * BUFFER)?;
    let tx_mem = memory(TX_BUFFERS * BUFFER)?;
    let notify_mem = memory(NOTICES * NOTICE)?;
    let mut streams = streams.into_iter();
    let (Some((rx, rx_ring, rx_mps)), Some((tx, tx_ring, tx_mps))) =
        (streams.next(), streams.next())
    else {
        return Err("an endpoint is missing");
    };

    let mut receive = Stream::new(slot, rx, rx_ring, rx_mps, rx_mem, BUFFER, RX_BUFFERS);
    for b in 0..RX_BUFFERS {
        receive.post(b, BUFFER);
    }
    ctrl.add_stream(receive);
    ctrl.add_stream(Stream::new(
        slot, tx, tx_ring, tx_mps, tx_mem, BUFFER, TX_BUFFERS,
    ));
    let notify = notify.map(|(dci, ring, mps)| {
        let mut s = Stream::new(slot, dci, ring, mps, notify_mem, NOTICE, NOTICES);
        for b in 0..NOTICES {
            s.post(b, NOTICE);
        }
        ctrl.add_stream(s);
        ctrl.ring(slot, dci);
        dci
    });
    // The transmit buffers start as the driver's own.
    for b in 0..TX_BUFFERS {
        ctrl.stream_free(slot, tx, b);
    }
    ctrl.ring(slot, rx);

    let adapter: &'static Adapter = Box::leak(Box::new(Adapter {
        name: net::next_name(),
        ctrl,
        slot,
        mac,
        rx,
        tx,
        notify,
        rx_mem,
        tx_mem,
        notify_mem,
        reserved: SpinLock::new(None),
        link: AtomicBool::new(true),
        rx_dropped: AtomicU64::new(0),
    }));
    net::register(adapter);
    let m = mac;
    info!(
        "usb: {} {:02x}:{:02x}:{:02x}:{:02x}:{:02x}:{:02x} {}",
        adapter.name, m[0], m[1], m[2], m[3], m[4], m[5], place
    );
    Ok(())
}
