//! Transfer request blocks and the producer rings that hold them.

use crate::arch::cpu;
use crate::drivers::virtio::dma::DmaBuf;
use crate::mm::PAGE_SIZE;

/// TRBs of a ring (one page); the last of a producer ring is the link back to the first.
pub const RING_TRBS: usize = PAGE_SIZE / 16;

pub const NORMAL: u32 = 1;
pub const SETUP: u32 = 2;
pub const DATA: u32 = 3;
pub const STATUS: u32 = 4;
pub const LINK: u32 = 6;

// Control bits.
const CYCLE: u32 = 1;
const TOGGLE_CYCLE: u32 = 1 << 1;
/// Interrupt on a short packet.
pub const ISP: u32 = 1 << 2;
/// The next TRB belongs to the same transfer.
pub const CH: u32 = 1 << 4;
/// Interrupt on completion.
pub const IOC: u32 = 1 << 5;
/// Immediate data: the parameter is the data.
pub const IDT: u32 = 1 << 6;

/// A transfer request block.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Trb {
    pub param: u64,
    pub status: u32,
    pub control: u32,
}

impl Trb {
    pub fn new(kind: u32, param: u64, status: u32, flags: u32) -> Trb {
        Trb {
            param,
            status,
            control: kind << 10 | flags,
        }
    }

    pub fn kind(&self) -> u32 {
        self.control >> 10 & 0x3f
    }

    /// The completion code of an event.
    pub fn code(&self) -> u32 {
        self.status >> 24
    }

    /// Bytes not transferred, of a transfer event.
    pub fn residue(&self) -> usize {
        (self.status & 0xff_ffff) as usize
    }

    /// The slot of an event.
    pub fn slot(&self) -> u8 {
        (self.control >> 24) as u8
    }

    /// The endpoint (device context index) of a transfer event.
    pub fn endpoint(&self) -> u8 {
        (self.control >> 16 & 0x1f) as u8
    }

    /// Reads TRB `i` of a page; the cycle bit tells whether its producer has written it.
    pub fn read(mem: &DmaBuf, i: usize, cycle: bool) -> Option<Trb> {
        let at = 16 * i;
        let control = mem.read::<u32>(at + 12);
        if (control & CYCLE != 0) != cycle {
            return None;
        }
        // The rest is read after the cycle bit that vouches for it.
        cpu::io_barrier();
        Some(Trb {
            param: mem.read::<u64>(at),
            status: mem.read::<u32>(at + 8),
            control,
        })
    }

    fn write(self, mem: &DmaBuf, i: usize) {
        let at = 16 * i;
        mem.write::<u64>(at, self.param);
        mem.write::<u32>(at + 8, self.status);
        // The cycle bit hands the TRB over: everything else is there first.
        cpu::io_barrier();
        mem.write::<u32>(at + 12, self.control);
    }
}

/// A command or transfer ring.
pub struct Ring {
    mem: DmaBuf,
    next: usize,
    cycle: bool,
}

impl Ring {
    pub fn new() -> Option<Ring> {
        Some(Ring {
            mem: DmaBuf::new(PAGE_SIZE)?,
            next: 0,
            cycle: true,
        })
    }

    /// Bus address of the first TRB.
    pub fn base(&self) -> u64 {
        self.mem.pa(0).as_u64()
    }

    /// Where the next TRB goes, with the cycle state: a dequeue pointer for an empty ring.
    pub fn position(&self) -> u64 {
        self.mem.pa(16 * self.next).as_u64() | u64::from(self.cycle)
    }

    /// Adds a TRB (whose cycle bit is set here); returns its bus address.
    pub fn push(&mut self, mut t: Trb) -> u64 {
        t.control = (t.control & !CYCLE) | u32::from(self.cycle);
        t.write(&self.mem, self.next);
        let at = self.mem.pa(16 * self.next).as_u64();
        self.next += 1;
        if self.next == RING_TRBS - 1 {
            // A transfer that goes over the end goes through the link.
            let flags = TOGGLE_CYCLE | (t.control & CH) | u32::from(self.cycle);
            Trb::new(LINK, self.base(), 0, flags).write(&self.mem, self.next);
            self.next = 0;
            self.cycle = !self.cycle;
        }
        at
    }
}

#[cfg(feature = "selftest")]
mod tests {
    use super::*;

    crate::ktest!(
        fn usb_ring_wraps() {
            let mut r = Ring::new().expect("a page");
            let base = r.base();
            let mut cycle = true;
            for i in 0..3 * (RING_TRBS - 1) {
                let slot = i % (RING_TRBS - 1);
                let at = r.push(Trb::new(NORMAL, i as u64, 8, IOC));
                assert_eq!(at, base + 16 * slot as u64);
                let t = Trb::read(&r.mem, slot, cycle).expect("written");
                assert_eq!((t.kind(), t.param, t.status), (NORMAL, i as u64, 8));
                assert!(Trb::read(&r.mem, slot, !cycle).is_none());
                if slot == RING_TRBS - 2 {
                    let link = Trb::read(&r.mem, RING_TRBS - 1, cycle).expect("a link");
                    assert_eq!((link.kind(), link.param), (LINK, base));
                    assert_eq!(link.control & TOGGLE_CYCLE, TOGGLE_CYCLE);
                    cycle = !cycle;
                    assert_eq!(r.position(), base | u64::from(cycle));
                }
            }
            // A chain over the end: the link is part of it.
            for _ in 0..RING_TRBS - 1 {
                r.push(Trb::new(NORMAL, 0, 8, CH));
            }
            let link = Trb::read(&r.mem, RING_TRBS - 1, cycle).expect("a link");
            assert_eq!(link.control & CH, CH);
        }
    );
}
