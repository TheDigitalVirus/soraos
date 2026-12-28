//! The driver against a scripted RTL8111H: registers and the two descriptor rings.

use std::cell::{Cell, RefCell};

use sora_r8168::{Error, Hw, Nic, RX_SLOTS, TX_SLOTS, event, interrupt, link_up, reg};

const OWN: u32 = 1 << 31;
const EOR: u32 = 1 << 30;
const FS: u32 = 1 << 29;
const LS: u32 = 1 << 28;
const RES: u32 = 1 << 21;
const MAC: [u8; 6] = [0x04, 0x42, 0x1a, 0x11, 0x22, 0x33];
const RX_RING: u64 = 0x1_2345_0000;
const TX_RING: u64 = 0x1_2345_1000;

struct Chip {
    regs: RefCell<[u8; 256]>,
    rx: RefCell<[[u32; 4]; RX_SLOTS]>,
    tx: RefCell<[[u32; 4]; TX_SLOTS]>,
    /// (offset, value) of every register write, in order.
    writes: RefCell<Vec<(usize, u32)>>,
    /// Reset never completes.
    stuck: Cell<bool>,
    waited_us: Cell<u64>,
}

impl Chip {
    /// `xid`: the revision field of `TxConfig`.
    fn new(xid: u32) -> Chip {
        let mut regs = [0u8; 256];
        regs[..6].copy_from_slice(&MAC);
        regs[reg::TX_CONFIG..][..4].copy_from_slice(&(xid << 20).to_le_bytes());
        // What firmware leaves behind: receive gated off.
        regs[reg::MISC..][..4].copy_from_slice(&(1u32 << 19).to_le_bytes());
        // Management firmware owns the chip, the link list is ready, the queues are empty.
        regs[reg::MCU] = 0x80 | 0x02 | 0x30;
        Chip {
            regs: RefCell::new(regs),
            rx: RefCell::new([[0; 4]; RX_SLOTS]),
            tx: RefCell::new([[0; 4]; TX_SLOTS]),
            writes: RefCell::default(),
            stuck: Cell::new(false),
            waited_us: Cell::new(0),
        }
    }

    fn get(&self, off: usize, n: usize) -> u32 {
        let r = self.regs.borrow();
        (0..n).fold(0, |v, i| v | u32::from(r[off + i]) << (8 * i))
    }

    fn put(&self, off: usize, n: usize, v: u32) {
        self.writes.borrow_mut().push((off, v));
        let mut r = self.regs.borrow_mut();
        // The interrupt status is cleared by writing ones.
        if off == reg::INTR_STATUS {
            r[off] &= !(v as u8);
            r[off + 1] &= !((v >> 8) as u8);
            return;
        }
        for i in 0..n {
            r[off + i] = (v >> (8 * i)) as u8;
        }
        // The reset bit clears itself; so does the busy flag of a PHY write.
        if off == reg::CHIP_CMD && !self.stuck.get() {
            r[off] &= !0x10;
        }
        if off == reg::GPHY_OCP {
            r[off + 3] &= !0x80;
        }
    }

    fn position(&self, off: usize, pred: impl Fn(u32) -> bool) -> Option<usize> {
        self.writes
            .borrow()
            .iter()
            .position(|&(o, v)| o == off && pred(v))
    }

    /// The device receives: fills descriptor `i` as the chip would.
    fn deliver(&self, i: usize, status: u32) {
        let mut rx = self.rx.borrow_mut();
        rx[i][0] = (rx[i][0] & EOR) | status;
    }
}

impl Hw for Chip {
    fn read8(&self, off: usize) -> u8 {
        self.get(off, 1) as u8
    }
    fn read16(&self, off: usize) -> u16 {
        self.get(off, 2) as u16
    }
    fn read32(&self, off: usize) -> u32 {
        self.get(off, 4)
    }
    fn write8(&self, off: usize, v: u8) {
        self.put(off, 1, v.into());
    }
    fn write16(&self, off: usize, v: u16) {
        self.put(off, 2, v.into());
    }
    fn write32(&self, off: usize, v: u32) {
        self.put(off, 4, v);
    }
    fn delay_us(&self, us: u32) {
        self.waited_us.set(self.waited_us.get() + u64::from(us));
    }
    fn rx_read(&self, i: usize, word: usize) -> u32 {
        self.rx.borrow()[i][word]
    }
    fn rx_write(&self, i: usize, word: usize, v: u32) {
        self.rx.borrow_mut()[i][word] = v;
    }
    fn tx_read(&self, i: usize, word: usize) -> u32 {
        self.tx.borrow()[i][word]
    }
    fn tx_write(&self, i: usize, word: usize, v: u32) {
        self.tx.borrow_mut()[i][word] = v;
    }
    fn barrier(&self) {}
}

fn rx_buffer(i: usize) -> u64 {
    0x2_0000_0000 + 2048 * i as u64
}

fn tx_buffer(i: usize) -> u64 {
    0x3_0000_0000 + 2048 * i as u64
}

fn start(chip: &Chip) -> Nic {
    Nic::start(chip, RX_RING, TX_RING, rx_buffer, tx_buffer).expect("start")
}

#[test]
fn another_revision_is_left_alone() {
    let chip = Chip::new(0x609);
    let got = Nic::start(&chip, RX_RING, TX_RING, rx_buffer, tx_buffer);
    assert_eq!(got.err(), Some(Error::Unsupported(0x609)));
    assert!(chip.writes.borrow().is_empty());
}

#[test]
fn a_reset_that_does_not_end_is_an_error_after_a_bounded_wait() {
    let chip = Chip::new(0x541);
    chip.stuck.set(true);
    let got = Nic::start(&chip, RX_RING, TX_RING, rx_buffer, tx_buffer);
    assert_eq!(got.err(), Some(Error::Reset));
    assert!(chip.waited_us.get() < 1_000_000);
}

#[test]
fn start_programs_the_rings_before_it_enables_the_chip() {
    let chip = Chip::new(0x541);
    let nic = start(&chip);
    assert_eq!(nic.mac(), MAC);
    assert_eq!(chip.get(reg::RX_DESC, 4), RX_RING as u32);
    assert_eq!(chip.get(reg::RX_DESC + 4, 4), (RX_RING >> 32) as u32);
    assert_eq!(chip.get(reg::TX_DESC, 4), TX_RING as u32);
    assert_eq!(chip.get(reg::TX_DESC + 4, 4), (TX_RING >> 32) as u32);
    let reset = chip.position(reg::CHIP_CMD, |v| v & 0x10 != 0).unwrap();
    let ring = chip.position(reg::RX_DESC, |_| true).unwrap();
    let enable = chip.position(reg::CHIP_CMD, |v| v == 0x0c).unwrap();
    assert!(reset < ring && ring < enable);
    // Receive ungated, the firmware's ownership taken, frames for us and broadcasts only.
    assert_eq!(chip.get(reg::MISC, 4) & 1 << 19, 0);
    assert_eq!(chip.get(reg::MCU, 1) & 0x80, 0);
    assert_eq!(chip.get(reg::RX_CONFIG, 4) & 0x3f, 0x0a);
    assert_eq!(chip.get(reg::CFG9346, 1), 0, "configuration left unlocked");
    // The PHY is told to negotiate: firmware may have left it powered down.
    assert!(
        chip.position(reg::GPHY_OCP, |v| v == 0x8000_0000 | 0xa400 << 15 | 0x1200)
            .is_some()
    );
    assert_ne!(chip.get(reg::INTR_MASK, 2) as u16 & event::RX_OK, 0);
    // Every receive buffer is the chip's, the last one closes the ring.
    let rx = chip.rx.borrow();
    for (i, d) in rx.iter().enumerate() {
        let eor = if i == RX_SLOTS - 1 { EOR } else { 0 };
        assert_eq!(d[0], OWN | eor | 2048);
        assert_eq!(u64::from(d[2]) | u64::from(d[3]) << 32, rx_buffer(i));
    }
}

#[test]
fn received_frames_lose_their_crc_and_bad_ones_are_dropped() {
    let chip = Chip::new(0x541);
    let mut nic = start(&chip);
    assert_eq!(nic.receive(&chip), None);
    chip.deliver(0, FS | LS | 64);
    chip.deliver(1, FS | LS | RES | 64); // damaged
    chip.deliver(2, FS | 2048); // a piece of a frame too long for one buffer
    chip.deliver(3, FS | LS | 0x3fff); // longer than the buffer it claims to be in
    chip.deliver(4, FS | LS | 3); // shorter than its CRC
    chip.deliver(5, FS | LS | 1518);
    let mut got = Vec::new();
    while let Some(f) = nic.receive(&chip) {
        got.push((f.slot, f.len));
        nic.repost(&chip, f.slot);
    }
    let want = [
        (0, Some(60)),
        (1, None),
        (2, None),
        (3, None),
        (4, None),
        (5, Some(1514)),
    ];
    assert_eq!(got, want);
    assert_eq!(chip.rx.borrow()[0][0], OWN | 2048);
}

#[test]
fn the_receive_ring_wraps() {
    let chip = Chip::new(0x541);
    let mut nic = start(&chip);
    for n in 0..RX_SLOTS * 2 + 3 {
        let i = n % RX_SLOTS;
        chip.deliver(i, FS | LS | 64);
        let f = nic.receive(&chip).expect("frame");
        assert_eq!(f.slot, i);
        nic.repost(&chip, f.slot);
    }
    assert_eq!(chip.rx.borrow()[RX_SLOTS - 1][0], OWN | EOR | 2048);
}

#[test]
fn the_transmit_ring_fills_and_drains() {
    let chip = Chip::new(0x541);
    let mut nic = start(&chip);
    for n in 0..TX_SLOTS {
        let slot = nic.reserve(&chip).expect("room");
        assert_eq!(slot, n);
        assert_eq!(
            nic.reserve(&chip),
            Some(n),
            "reserving again gives the same buffer"
        );
        nic.commit(&chip, 60 + n);
    }
    assert_eq!(nic.reserve(&chip), None);
    let last = chip.tx.borrow()[TX_SLOTS - 1];
    assert_eq!(last[0], OWN | EOR | FS | LS | (60 + TX_SLOTS as u32 - 1));
    assert_eq!(
        u64::from(last[2]) | u64::from(last[3]) << 32,
        tx_buffer(TX_SLOTS - 1)
    );
    nic.flush(&chip);
    assert_eq!(chip.get(reg::TX_POLL, 1), 0x40);
    // The chip sends the first one.
    chip.tx.borrow_mut()[0][0] &= !OWN;
    assert_eq!(nic.reserve(&chip), Some(0));
    nic.commit(&chip, 9999);
    assert_eq!(
        chip.tx.borrow()[0][0] & 0x3fff,
        2048,
        "no longer than the buffer"
    );
}

#[test]
fn link_and_interrupt_status() {
    let chip = Chip::new(0x541);
    start(&chip);
    assert!(!link_up(&chip));
    chip.regs.borrow_mut()[reg::PHY_STATUS] = 0x02 | 0x10 | 0x01;
    assert!(link_up(&chip));
    chip.regs.borrow_mut()[reg::INTR_STATUS] = 0x21;
    assert_eq!(interrupt(&chip), event::RX_OK | event::LINK_CHANGE);
    let acked = chip.position(reg::INTR_STATUS, |v| v == 0x21).unwrap();
    let reopened = (reg::INTR_MASK, u32::from(event::ALL));
    assert!(acked < chip.writes.borrow().len() - 1);
    assert_eq!(chip.writes.borrow().last(), Some(&reopened));
}
