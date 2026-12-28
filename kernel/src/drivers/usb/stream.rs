//! An endpoint with several transfers under way at once: the buffers of a network adapter,
//! which receives whenever it likes.
//!
//! A buffer is either with the controller (`posted`) or with the driver: `finished` holds
//! the ones it has not taken yet. The memory is a `'static` buffer, so nothing the
//! controller writes into is ever reused.

use alloc::collections::VecDeque;

use super::ring::{self, Ring, Trb};
use super::xhci::{SHORT_PACKET, SUCCESS};
use crate::drivers::virtio::dma::DmaBuf;
use crate::warn;

struct Posted {
    /// The bus addresses of its TRBs (the second is the first where there is one).
    first: u64,
    last: u64,
    buffer: usize,
    len: usize,
}

pub(super) struct Stream {
    pub slot: u8,
    pub dci: u8,
    ring: Ring,
    max_packet: usize,
    mem: &'static DmaBuf,
    /// Bytes of one buffer.
    size: usize,
    posted: VecDeque<Posted>,
    finished: VecDeque<(usize, usize)>,
    /// A transfer failed: nothing more is queued.
    pub stopped: bool,
}

impl Stream {
    /// A stream over the `size`-byte buffers of `mem`, all of them the driver's.
    pub fn new(
        slot: u8,
        dci: u8,
        ring: Ring,
        max_packet: usize,
        mem: &'static DmaBuf,
        size: usize,
        buffers: usize,
    ) -> Stream {
        Stream {
            slot,
            dci,
            ring,
            max_packet,
            mem,
            size,
            posted: VecDeque::with_capacity(buffers),
            finished: VecDeque::with_capacity(buffers),
            stopped: false,
        }
    }

    /// Queues `len` bytes of `buffer`. Sending a whole number of packets ends with an empty
    /// one, or the device would wait for more of the frame.
    pub fn post(&mut self, buffer: usize, len: usize) {
        if self.stopped {
            return;
        }
        let len = len.min(self.size);
        let at = self.mem.pa(buffer * self.size).as_u64();
        let towards_host = self.dci & 1 != 0;
        let empty_packet = !towards_host && len > 0 && len.is_multiple_of(self.max_packet);
        let flags = if empty_packet {
            0
        } else {
            ring::ISP | ring::IOC
        };
        let first = self
            .ring
            .push(Trb::new(ring::NORMAL, at, len as u32, flags));
        let last = if empty_packet {
            self.ring.push(Trb::new(ring::NORMAL, at, 0, ring::IOC))
        } else {
            first
        };
        self.posted.push_back(Posted {
            first,
            last,
            buffer,
            len,
        });
    }

    /// A transfer event of this endpoint; whether the driver has something to look at.
    pub fn complete(&mut self, e: Trb) -> bool {
        let ours = |p: &Posted| e.param == p.first || e.param == p.last;
        if self.stopped || !self.posted.front().is_some_and(ours) {
            return false;
        }
        let Some(p) = self.posted.pop_front() else {
            return false;
        };
        if e.code() != SUCCESS && e.code() != SHORT_PACKET {
            warn!(
                "usb: slot {}: endpoint {} stopped (code {})",
                self.slot,
                self.dci,
                e.code()
            );
            self.stopped = true;
            return true;
        }
        let moved = p.len.saturating_sub(e.residue());
        self.finished.push_back((p.buffer, moved));
        true
    }

    /// Puts a buffer the controller never had with the finished ones.
    pub fn free(&mut self, buffer: usize) {
        self.finished.push_back((buffer, 0));
    }

    /// Whether there is something to take, or nothing more will come.
    pub fn ready(&self) -> bool {
        self.stopped || !self.finished.is_empty()
    }

    pub fn take(&mut self) -> Option<(usize, usize)> {
        self.finished.pop_front()
    }
}
