//! Network interface devices: the [`NetDevice`] trait and a registry the network subsystem
//! (`crate::net`) takes its interface from. Backed by virtio-net.
//!
//! Cards are named `eth0`, `eth1`, ... in the order they are found. There is one interface:
//! it is on the first card with a link ([`preferred`]), and moves when that changes.
//!
//! Both directions are interrupt driven: a device calls [`wake`] (from its IRQ handler) when frames arrived, transmit room came back after
//! the queue was full, or the link changed. All frame handling happens in the network
//! thread, never in IRQ context. Received frames that find no buffer are dropped by the
//! device (QEMU counts them); transmits that find the ring full are refused (`tx_slot`
//! returns `None`) and the stack retries once room comes back.

use crate::sync::SpinLock;
use alloc::vec::Vec;

pub trait NetDevice: Send + Sync {
    fn name(&self) -> &str;
    fn mac(&self) -> [u8; 6];
    /// Carrier (link status); always true for devices that cannot tell.
    fn link_up(&self) -> bool;
    /// Largest frame payload (IP packet) the device carries.
    fn mtu(&self) -> usize;
    /// Hands every received frame (Ethernet header first) to `f`, at most `budget` of
    /// them, and returns how many. Called by one thread at a time.
    fn receive(&self, budget: usize, f: &mut dyn FnMut(&[u8])) -> usize;
    /// Reserves a buffer for one outgoing frame: `(pointer, capacity >= 1514)`, or `None`
    /// while the transmit ring is full ([`wake`] runs once room is back). Calling it again
    /// without [`tx_commit`](Self::tx_commit) returns the same buffer. The buffer belongs
    /// to the caller until `tx_commit`; callers serialise (the network stack lock), and
    /// whoever turns the pointer into a slice must not keep it past `tx_commit`.
    fn tx_slot(&self) -> Option<(*mut u8, usize)>;
    /// Queues the first `len` bytes of the buffer from `tx_slot`; sent at the next
    /// [`tx_flush`](Self::tx_flush).
    fn tx_commit(&self, len: usize);
    /// Notifies the device of committed frames (one doorbell for a batch).
    fn tx_flush(&self);
    /// Frames dropped by the driver itself (ring overflow, oversized).
    fn rx_dropped(&self) -> u64;
}

static DEVICES: SpinLock<Vec<&'static dyn NetDevice>> = SpinLock::new(Vec::new());

/// The name for one more wired card. Drivers probe one at a time.
pub fn next_name() -> alloc::string::String {
    let wired = DEVICES.lock().iter().filter(|d| d.name().starts_with("eth")).count();
    alloc::format!("eth{wired}")
}

/// Adds a card. One found after the network stack started is picked up by it.
pub fn register(dev: &'static dyn NetDevice) {
    DEVICES.lock().push(dev);
    wake();
}

/// Whether the card has a link to carry the network.
pub fn link_up(dev: &'static dyn NetDevice) -> bool {
    #[cfg(feature = "selftest")]
    if unplugged(dev) {
        return false;
    }
    dev.link_up()
}

/// The card the interface should be on: the first with a link. `None`: no card has one.
pub fn preferred() -> Option<&'static dyn NetDevice> {
    (0..).map_while(get).find(|d| link_up(*d))
}

/// The network device number `i`, in the order they were found (`eth0`, `eth1`, ...).
pub fn get(i: usize) -> Option<&'static dyn NetDevice> {
    DEVICES.lock().get(i).copied()
}

/// Self-tests only: the cards whose cable is "unplugged", one bit per device.
#[cfg(feature = "selftest")]
static UNPLUGGED: core::sync::atomic::AtomicU32 = core::sync::atomic::AtomicU32::new(0);

#[cfg(feature = "selftest")]
fn unplugged(dev: &'static dyn NetDevice) -> bool {
    let mask = UNPLUGGED.load(core::sync::atomic::Ordering::Acquire);
    (0..32).any(|i| mask & (1 << i) != 0 && get(i).is_some_and(|d| core::ptr::addr_eq(d, dev)))
}

#[cfg(feature = "selftest")]
pub fn test_unplug(i: usize, unplugged: bool) {
    use core::sync::atomic::Ordering;
    if unplugged {
        UNPLUGGED.fetch_or(1 << i, Ordering::AcqRel);
    } else {
        UNPLUGGED.fetch_and(!(1 << i), Ordering::AcqRel);
    }
    wake();
}

/// Called by drivers (IRQ context) when there is work for the network thread.
pub fn wake() {
    crate::net::kick();
}
