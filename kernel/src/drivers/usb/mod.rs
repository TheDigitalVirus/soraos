//! USB: the xHCI host controllers of the PCI bus and what is plugged into them, hubs
//! included: HID boot keyboards and mice, whose events go to [`input`](super::input) as evdev
//! events, mass storage, which becomes block devices `usb0`, `usb1`, ..., and Ethernet
//! adapters of the CDC ECM class, which become network cards.
//!
//! * [`xhci`] — the controller: rings, commands, control and bulk transfers, enumeration and
//!   the interrupt endpoints.
//! * [`desc`] — what a configuration descriptor offers.
//! * [`hid`] — boot protocol reports to evdev events.
//! * [`hub`] — where a device behind hubs is, and what a hub says.
//! * [`msc`] — disks: SCSI over the bulk-only transport.
//! * [`net`] — Ethernet adapters (CDC ECM).
//! * [`stream`] — endpoints with several transfers under way, for [`net`].
//! * [`wifi`] — MT7601U sticks (the chip itself is `sora-mt7601u`).
//! * [`ring`] — the rings the driver and a controller talk through.
//!
//! Devices are found once, at boot.
//!
//! Not done: SuperSpeed hubs (a USB 3 disk behind a USB 3 hub is not seen), hot-plug (a
//! device plugged in later is ignored, one unplugged stays listed), keyboard LEDs, HID report
//! descriptors (only the boot protocol's keyboard and mouse), UAS.

mod desc;
mod hid;
mod hub;
mod msc;
mod net;
mod ring;
mod stream;
mod wifi;
pub mod xhci;

pub use wifi::init as start_wifi;
pub use xhci::init;
