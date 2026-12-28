//! Realtek RTL8111H / RTL8168H gigabit Ethernet: registers, start-up and the two descriptor
//! rings. Pure: registers, delays and the rings are reached through [`Hw`].
//!
//! QEMU does not emulate this chip; the tests in `tests/chip.rs` script one. Linux's `r8169`
//! was the reference for the register values (no code taken).
//!
//! Left out: the PHY firmware and tuning tables (the chip negotiates without them), checksum
//! offload, VLAN tags, jumbo frames, multicast and every other revision of the chip.
#![no_std]
#![forbid(unsafe_code)]

/// Receive descriptors (and buffers).
pub const RX_SLOTS: usize = 128;
/// Transmit descriptors (and buffers).
pub const TX_SLOTS: usize = 64;
/// Bytes of every buffer, either way.
pub const BUF_SIZE: usize = 2048;

/// Register offsets.
pub mod reg {
    pub const MAC: usize = 0x00;
    pub const MULTICAST: usize = 0x08;
    pub const TX_DESC: usize = 0x20;
    pub const CHIP_CMD: usize = 0x37;
    pub const TX_POLL: usize = 0x38;
    pub const INTR_MASK: usize = 0x3c;
    pub const INTR_STATUS: usize = 0x3e;
    pub const TX_CONFIG: usize = 0x40;
    pub const RX_CONFIG: usize = 0x44;
    pub const CFG9346: usize = 0x50;
    pub const PHY_STATUS: usize = 0x6c;
    pub const MAC_OCP: usize = 0xb0;
    pub const GPHY_OCP: usize = 0xb8;
    pub const MCU: usize = 0xd3;
    pub const RX_MAX_SIZE: usize = 0xda;
    pub const CPLUS_CMD: usize = 0xe0;
    pub const INTR_MITIGATE: usize = 0xe2;
    pub const RX_DESC: usize = 0xe4;
    pub const MAX_TX_SIZE: usize = 0xec;
    pub const MISC: usize = 0xf0;
}

/// Bits of the interrupt status.
pub mod event {
    pub const RX_OK: u16 = 0x0001;
    pub const RX_ERR: u16 = 0x0002;
    pub const TX_OK: u16 = 0x0004;
    pub const TX_ERR: u16 = 0x0008;
    pub const RX_NO_DESC: u16 = 0x0010;
    pub const LINK_CHANGE: u16 = 0x0020;
    /// What raises an interrupt.
    pub const ALL: u16 = RX_OK | RX_ERR | TX_OK | TX_ERR | RX_NO_DESC | LINK_CHANGE;
}

/// The revision this driver knows, as bits of `TX_CONFIG`.
const XID_8168H: u32 = 0x541;
const XID_MASK: u32 = 0x7cf;

const CMD_RESET: u8 = 0x10;
const CMD_RX_TX: u8 = 0x0c;
const TX_POLL_NORMAL: u8 = 0x40;
const CFG_UNLOCK: u8 = 0xc0;
const CFG_LOCK: u8 = 0x00;
const PHY_LINK_UP: u8 = 0x02;

const MCU_OOB: u8 = 0x80;
const MCU_LINK_LIST_READY: u8 = 0x02;
const MCU_QUEUES_EMPTY: u8 = 0x30;
const MISC_RXDV_GATE: u32 = 1 << 19;
const OCP_WRITE: u32 = 1 << 31;

/// Unlimited PCIe bursts, interrupt per 128 bytes, several frames per fetch, no early receive.
const RX_CONFIG_BASE: u32 = 1 << 15 | 1 << 14 | 7 << 8 | 1 << 11;
/// Frames to our address, and broadcasts.
const RX_ACCEPT: u32 = 0x02 | 0x08;
/// Unlimited bursts, the standard inter-frame gap, automatic FIFO.
const TX_CONFIG: u32 = 7 << 8 | 3 << 24 | 1 << 7;
/// Longer frames are dropped by the chip.
const RX_MAX_FRAME: u16 = 1536;

const OWN: u32 = 1 << 31;
const END_OF_RING: u32 = 1 << 30;
const FIRST: u32 = 1 << 29;
const LAST: u32 = 1 << 28;
const RX_ERROR: u32 = 1 << 21;
const LENGTH: u32 = 0x3fff;
/// The frame check sequence the chip leaves at the end of what it received.
const FCS: usize = 4;

/// The chip and the memory it shares with us. A descriptor is four little-endian words:
/// options, more options (unused), and the buffer's address, low then high.
pub trait Hw {
    fn read8(&self, off: usize) -> u8;
    fn read16(&self, off: usize) -> u16;
    fn read32(&self, off: usize) -> u32;
    fn write8(&self, off: usize, v: u8);
    fn write16(&self, off: usize, v: u16);
    fn write32(&self, off: usize, v: u32);
    fn delay_us(&self, us: u32);
    fn rx_read(&self, slot: usize, word: usize) -> u32;
    fn rx_write(&self, slot: usize, word: usize, v: u32);
    fn tx_read(&self, slot: usize, word: usize) -> u32;
    fn tx_write(&self, slot: usize, word: usize, v: u32);
    /// Orders writes to shared memory and registers against the ones that follow.
    fn barrier(&self);
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    /// A revision the driver does not know (its identifier). Nothing was written to it.
    Unsupported(u32),
    /// The reset did not complete.
    Reset,
}

/// A frame received into buffer `slot`: `len` bytes, or `None` if it was damaged. Either way
/// the slot is returned with [`Nic::repost`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Frame {
    pub slot: usize,
    pub len: Option<usize>,
}

/// A started chip: where the two rings are read and filled next.
#[derive(Debug)]
pub struct Nic {
    mac: [u8; 6],
    rx: usize,
    tx: usize,
    tx_addr: [u64; TX_SLOTS],
}

fn wait(hw: &impl Hw, us: u32, tries: u32, done: impl Fn() -> bool) -> bool {
    for _ in 0..tries {
        if done() {
            return true;
        }
        hw.delay_us(us);
    }
    done()
}

fn mac_ocp_modify(hw: &impl Hw, addr: u32, clear: u32, set: u32) {
    hw.write32(reg::MAC_OCP, addr << 15);
    let v = hw.read32(reg::MAC_OCP) & 0xffff;
    hw.write32(reg::MAC_OCP, OCP_WRITE | addr << 15 | (v & !clear) | set);
}

/// Writes a register of the PHY (`n` as in IEEE 802.3 clause 22, standard page).
fn phy_write(hw: &impl Hw, n: u32, v: u16) {
    hw.write32(
        reg::GPHY_OCP,
        OCP_WRITE | (0xa400 + n * 2) << 15 | u32::from(v),
    );
    wait(hw, 25, 40, || hw.read32(reg::GPHY_OCP) & OCP_WRITE == 0);
}

fn set_address(hw: &impl Hw, off: usize, at: u64) {
    hw.write32(off + 4, (at >> 32) as u32);
    hw.write32(off, at as u32);
}

fn end_of_ring(slot: usize, slots: usize) -> u32 {
    if slot == slots - 1 { END_OF_RING } else { 0 }
}

/// Takes the chip from the management firmware and leaves it stopped and reset.
fn take_over_and_reset(hw: &impl Hw) -> Result<(), Error> {
    hw.write16(reg::INTR_MASK, 0);
    hw.write32(reg::MISC, hw.read32(reg::MISC) | MISC_RXDV_GATE);
    hw.delay_us(2000);
    wait(hw, 100, 42, || {
        hw.read8(reg::MCU) & MCU_QUEUES_EMPTY == MCU_QUEUES_EMPTY
    });
    hw.write8(reg::CHIP_CMD, hw.read8(reg::CHIP_CMD) & !CMD_RX_TX);
    hw.delay_us(1000);
    hw.write8(reg::MCU, hw.read8(reg::MCU) & !MCU_OOB);
    let list_ready = || hw.read8(reg::MCU) & MCU_LINK_LIST_READY != 0;
    mac_ocp_modify(hw, 0xe8de, 1 << 14, 0);
    wait(hw, 100, 42, list_ready);
    mac_ocp_modify(hw, 0xe8de, 0, 1 << 15);
    wait(hw, 100, 42, list_ready);
    hw.write8(reg::CHIP_CMD, CMD_RESET);
    if !wait(hw, 100, 100, || hw.read8(reg::CHIP_CMD) & CMD_RESET == 0) {
        return Err(Error::Reset);
    }
    hw.write16(reg::INTR_STATUS, 0xffff);
    Ok(())
}

impl Nic {
    /// Resets the chip, gives it the rings at `rx_ring` and `tx_ring` (bus addresses, aligned
    /// to 256 bytes) with their buffers, and starts it with interrupts unmasked.
    pub fn start(
        hw: &impl Hw,
        rx_ring: u64,
        tx_ring: u64,
        rx_buffer: impl Fn(usize) -> u64,
        tx_buffer: impl Fn(usize) -> u64,
    ) -> Result<Nic, Error> {
        let xid = (hw.read32(reg::TX_CONFIG) >> 20) & XID_MASK;
        if xid != XID_8168H {
            return Err(Error::Unsupported(xid));
        }
        let mac = core::array::from_fn(|i| hw.read8(reg::MAC + i));
        take_over_and_reset(hw)?;

        for slot in 0..RX_SLOTS {
            let at = rx_buffer(slot);
            hw.rx_write(slot, 1, 0);
            hw.rx_write(slot, 2, at as u32);
            hw.rx_write(slot, 3, (at >> 32) as u32);
            hw.barrier();
            hw.rx_write(slot, 0, OWN | end_of_ring(slot, RX_SLOTS) | BUF_SIZE as u32);
        }
        for slot in 0..TX_SLOTS {
            for word in 0..4 {
                hw.tx_write(slot, word, 0);
            }
        }
        hw.barrier();

        hw.write8(reg::CFG9346, CFG_UNLOCK);
        // Normal mode and interrupt timer kept; no checksum offload, no VLAN stripping.
        hw.write16(reg::CPLUS_CMD, hw.read16(reg::CPLUS_CMD) & 0x2003);
        hw.write8(reg::MAX_TX_SIZE, 0x27);
        hw.write16(reg::INTR_MITIGATE, 0);
        hw.write16(reg::RX_MAX_SIZE, RX_MAX_FRAME);
        set_address(hw, reg::TX_DESC, tx_ring);
        set_address(hw, reg::RX_DESC, rx_ring);
        hw.write8(reg::CFG9346, CFG_LOCK);
        hw.write32(reg::MISC, hw.read32(reg::MISC) & !MISC_RXDV_GATE);

        hw.write8(reg::CHIP_CMD, CMD_RX_TX);
        hw.write32(reg::RX_CONFIG, RX_CONFIG_BASE | RX_ACCEPT);
        hw.write32(reg::TX_CONFIG, TX_CONFIG);
        hw.write32(reg::MULTICAST, 0);
        hw.write32(reg::MULTICAST + 4, 0);
        // Auto-negotiation on, and restarted.
        phy_write(hw, 0, 0x1200);
        hw.write16(reg::INTR_MASK, event::ALL);

        Ok(Nic {
            mac,
            rx: 0,
            tx: 0,
            tx_addr: core::array::from_fn(tx_buffer),
        })
    }

    pub fn mac(&self) -> [u8; 6] {
        self.mac
    }

    /// The next frame received, if there is one.
    pub fn receive(&mut self, hw: &impl Hw) -> Option<Frame> {
        let slot = self.rx;
        let status = hw.rx_read(slot, 0);
        if status & OWN != 0 {
            return None;
        }
        hw.barrier();
        self.rx = (slot + 1) % RX_SLOTS;
        let whole = status & (FIRST | LAST) == FIRST | LAST && status & RX_ERROR == 0;
        let total = (status & LENGTH) as usize;
        let len = (whole && total > FCS && total <= BUF_SIZE).then(|| total - FCS);
        Some(Frame { slot, len })
    }

    /// Gives buffer `slot` back to the chip, once its frame has been read.
    pub fn repost(&mut self, hw: &impl Hw, slot: usize) {
        hw.barrier();
        hw.rx_write(slot, 0, OWN | end_of_ring(slot, RX_SLOTS) | BUF_SIZE as u32);
    }

    /// The buffer to write the next frame into; `None` while the ring is full.
    pub fn reserve(&mut self, hw: &impl Hw) -> Option<usize> {
        (hw.tx_read(self.tx, 0) & OWN == 0).then_some(self.tx)
    }

    /// Queues the first `len` bytes of the reserved buffer; [`Nic::flush`] starts the chip
    /// on what is queued.
    pub fn commit(&mut self, hw: &impl Hw, len: usize) {
        let slot = self.tx;
        let at = self.tx_addr[slot];
        hw.tx_write(slot, 1, 0);
        hw.tx_write(slot, 2, at as u32);
        hw.tx_write(slot, 3, (at >> 32) as u32);
        hw.barrier();
        let len = len.min(BUF_SIZE) as u32;
        hw.tx_write(
            slot,
            0,
            OWN | end_of_ring(slot, TX_SLOTS) | FIRST | LAST | len,
        );
        self.tx = (slot + 1) % TX_SLOTS;
    }

    pub fn flush(&mut self, hw: &impl Hw) {
        hw.barrier();
        hw.write8(reg::TX_POLL, TX_POLL_NORMAL);
    }
}

pub fn link_up(hw: &impl Hw) -> bool {
    hw.read8(reg::PHY_STATUS) & PHY_LINK_UP != 0
}

/// In the interrupt: what happened, acknowledged. The mask is closed around it, so that an
/// event arriving meanwhile raises a new message (MSI is an edge).
pub fn interrupt(hw: &impl Hw) -> u16 {
    hw.write16(reg::INTR_MASK, 0);
    let events = hw.read16(reg::INTR_STATUS);
    // All ones: the chip is gone from the bus.
    if events == 0xffff {
        return 0;
    }
    hw.write16(reg::INTR_STATUS, events);
    hw.write16(reg::INTR_MASK, event::ALL);
    events
}
