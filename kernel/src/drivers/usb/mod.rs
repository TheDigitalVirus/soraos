//! USB: the xHCI host controllers of the PCI bus, and the HID boot keyboards and mice plugged
//! into their root ports. Their events go to [`input`](super::input) as evdev events.
//!
//! * [`xhci`] — the controller: rings, commands, control transfers, enumeration and the
//!   interrupt endpoints.
//! * [`desc`] — what a configuration descriptor offers.
//! * [`hid`] — boot protocol reports to evdev events.
//! * [`ring`] — the rings the driver and a controller talk through.
//!
//! Devices are found once, at boot.
//!
//! Not done: hubs (a device behind one is not seen), mass storage, hot-plug (a device plugged in
//! later is ignored, one unplugged stays listed), keyboard LEDs, HID report descriptors (only
//! the boot protocol's keyboard and mouse).

mod desc;
mod hid;
mod ring;
pub mod xhci;

pub use xhci::init;
