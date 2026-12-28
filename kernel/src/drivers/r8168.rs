//! Realtek RTL8111H / RTL8168H (PCIe 10ec:8168): the PCI side of `sora-r8168`, which holds
//! the chip's registers and rings. QEMU has no such device: this file runs on real hardware
//! only.
//!
//! The interrupt acknowledges and wakes the network thread; transmit completions raise one
//! too, which is also what tells a sender that found the ring full.

use alloc::boxed::Box;
use alloc::string::String;
use core::sync::atomic::{AtomicU64, Ordering};
use core::time::Duration;

use sora_r8168::{BUF_SIZE, Hw, Nic, RX_SLOTS, TX_SLOTS};

use crate::arch::cpu;
use crate::drivers::net::{self, NetDevice};
use crate::drivers::pci::{self, PciDevice};
use crate::drivers::virtio::dma::DmaBuf;
use crate::mm::mmio::MmioRegion;
use crate::sync::SpinLock;
use crate::time::Instant;
use crate::{info, warn};

const VENDOR: u16 = 0x10ec;
const DEVICE: u16 = 0x8168;
/// The registers' memory BAR (BAR0 is the same in I/O space).
const BAR: usize = 2;
const DESC: usize = 16;
/// Shortest frame on the wire, without its check sequence.
const MIN_FRAME: usize = 60;

struct Bus {
    regs: MmioRegion,
    rx_ring: DmaBuf,
    tx_ring: DmaBuf,
}

impl Hw for Bus {
    fn read8(&self, off: usize) -> u8 {
        self.regs.read8(off)
    }
    fn read16(&self, off: usize) -> u16 {
        self.regs.read16(off)
    }
    fn read32(&self, off: usize) -> u32 {
        self.regs.read32(off)
    }
    fn write8(&self, off: usize, v: u8) {
        self.regs.write8(off, v);
    }
    fn write16(&self, off: usize, v: u16) {
        self.regs.write16(off, v);
    }
    fn write32(&self, off: usize, v: u32) {
        self.regs.write32(off, v);
    }
    fn delay_us(&self, us: u32) {
        let until = Instant::now() + Duration::from_micros(us.into());
        while Instant::now() < until {
            core::hint::spin_loop();
        }
    }
    fn rx_read(&self, slot: usize, word: usize) -> u32 {
        self.rx_ring.read(slot * DESC + 4 * word)
    }
    fn rx_write(&self, slot: usize, word: usize, v: u32) {
        self.rx_ring.write(slot * DESC + 4 * word, v);
    }
    fn tx_read(&self, slot: usize, word: usize) -> u32 {
        self.tx_ring.read(slot * DESC + 4 * word)
    }
    fn tx_write(&self, slot: usize, word: usize, v: u32) {
        self.tx_ring.write(slot * DESC + 4 * word, v);
    }
    fn barrier(&self) {
        cpu::io_barrier();
    }
}

struct Card {
    name: String,
    bus: Bus,
    nic: SpinLock<Nic>,
    rx_mem: DmaBuf,
    tx_mem: DmaBuf,
    mac: [u8; 6],
    rx_dropped: AtomicU64,
}

fn interrupt(_intid: u32, ctx: usize) {
    // SAFETY: registered by `start` with a leaked `Card`.
    let card = unsafe { &*(ctx as *const Card) };
    if sora_r8168::interrupt(&card.bus) != 0 {
        net::wake();
    }
}

impl NetDevice for Card {
    fn name(&self) -> &str {
        &self.name
    }

    fn mac(&self) -> [u8; 6] {
        self.mac
    }

    fn link_up(&self) -> bool {
        sora_r8168::link_up(&self.bus)
    }

    fn mtu(&self) -> usize {
        1500
    }

    fn receive(&self, budget: usize, f: &mut dyn FnMut(&[u8])) -> usize {
        let mut n = 0;
        while n < budget {
            // Not held across `f`: what it does with the frame may send one.
            let Some(frame) = self.nic.lock().receive(&self.bus) else {
                break;
            };
            match frame.len {
                Some(len) => {
                    let va = self.rx_mem.va(frame.slot * BUF_SIZE);
                    // SAFETY: the chip returned this descriptor, so it does not write the
                    // buffer until `repost` below; `len <= BUF_SIZE` (checked by the
                    // library); the slice does not outlive this iteration.
                    f(unsafe { core::slice::from_raw_parts(va as *const u8, len) });
                }
                None => {
                    self.rx_dropped.fetch_add(1, Ordering::Relaxed);
                }
            }
            self.nic.lock().repost(&self.bus, frame.slot);
            n += 1;
        }
        n
    }

    fn tx_slot(&self) -> Option<(*mut u8, usize)> {
        let slot = self.nic.lock().reserve(&self.bus)?;
        Some((self.tx_mem.va(slot * BUF_SIZE) as *mut u8, BUF_SIZE))
    }

    fn tx_commit(&self, len: usize) {
        let mut nic = self.nic.lock();
        let Some(slot) = nic.reserve(&self.bus) else {
            return;
        };
        let len = len.min(BUF_SIZE);
        if len < MIN_FRAME {
            let zeros = [0u8; MIN_FRAME];
            self.tx_mem
                .write_bytes(slot * BUF_SIZE + len, &zeros[len..]);
        }
        nic.commit(&self.bus, len.max(MIN_FRAME));
    }

    fn tx_flush(&self) {
        self.nic.lock().flush(&self.bus);
    }

    fn rx_dropped(&self) -> u64 {
        self.rx_dropped.load(Ordering::Relaxed)
    }
}

fn start(d: &'static PciDevice) -> Result<(), &'static str> {
    const NO_MEMORY: &str = "no memory";
    d.enable().map_err(|_| "cannot be enabled")?;
    let bus = Bus {
        regs: d.map_bar(BAR).map_err(|_| "BAR2 does not map")?,
        rx_ring: DmaBuf::new(RX_SLOTS * DESC).ok_or(NO_MEMORY)?,
        tx_ring: DmaBuf::new(TX_SLOTS * DESC).ok_or(NO_MEMORY)?,
    };
    let rx_mem = DmaBuf::new(RX_SLOTS * BUF_SIZE).ok_or(NO_MEMORY)?;
    let tx_mem = DmaBuf::new(TX_SLOTS * BUF_SIZE).ok_or(NO_MEMORY)?;
    let nic = Nic::start(
        &bus,
        bus.rx_ring.pa(0).as_u64(),
        bus.tx_ring.pa(0).as_u64(),
        |slot| rx_mem.pa(slot * BUF_SIZE).as_u64(),
        |slot| tx_mem.pa(slot * BUF_SIZE).as_u64(),
    )
    .map_err(|e| match e {
        sora_r8168::Error::Unsupported(xid) => {
            warn!("r8168: chip revision {:#x} is not supported", xid);
            "left alone"
        }
        sora_r8168::Error::Reset => "the chip does not reset",
    })?;
    let card: &'static Card = Box::leak(Box::new(Card {
        name: net::next_name(),
        mac: nic.mac(),
        nic: SpinLock::new(nic),
        bus,
        rx_mem,
        tx_mem,
        rx_dropped: AtomicU64::new(0),
    }));
    let kind = d
        .hook_interrupt(interrupt, card as *const Card as usize)
        .map_err(|_| "no interrupt it can use")?;
    // An event from before the message was enabled would never raise one, and none after it
    // would either: acknowledge what is pending.
    sora_r8168::interrupt(&card.bus);
    net::register(card);
    let m = card.mac;
    info!(
        "r8168: {} {:02x}:{:02x}:{:02x}:{:02x}:{:02x}:{:02x}, {}",
        card.name, m[0], m[1], m[2], m[3], m[4], m[5], kind
    );
    Ok(())
}

/// Late-init stage `r8168`: starts every such card.
pub fn init() {
    for d in pci::devices()
        .iter()
        .filter(|d| d.ids.vendor == VENDOR && d.ids.device == DEVICE)
    {
        if d.claim("r8168").is_err() {
            continue;
        }
        if let Err(e) = start(d) {
            d.disable_bus_master();
            warn!("r8168: {}: {}", d.address, e);
        }
    }
}
