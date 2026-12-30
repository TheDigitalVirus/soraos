//! Device drivers and the kernel-internal device APIs built on them.
//!
//! * [`display`] — the primary display ([`display::DisplayDevice`]: mode, framebuffer pages,
//!   `present(rects)`, hardware cursor). Backed by virtio-gpu, else a linear framebuffer
//!   ([`lfb`]: firmware `simple-framebuffer`, QEMU `ramfb` through [`fw_cfg`]).
//! * [`input`] — unified, timestamped evdev-style event stream ([`input::InputQueue`]).
//!   Backed by virtio-input (keyboard, tablet, mouse), [`usb`] (keyboard, mouse) and, on a PC,
//!   PS/2.
//! * [`block`] — [`block::BlockDevice`] trait + registry. Backed by virtio-blk, by [`nvme`]
//!   and [`ahci`] (SATA), and by [`partition`] for SORAOS GPT partitions (the data volume of a UEFI boot disk).
//! * [`audio`] — sound out: the streams of programs mixed for one device. Backed by
//!   virtio-sound and [`hda`] (PCs).
//! * [`entropy`] — random bytes from the host (virtio-rng), when present.
//! * [`rtc`] — wall-clock time from the real-time clock (PL031 or CMOS), when present.
//! * [`pci`] — PCI host bridges (ECAM), enumeration, BAR assignment, INTx, MSI and MSI-X.
//! * [`virtio`] — the virtio-mmio and virtio-pci transports, split virtqueues and the
//!   per-device drivers.
//!
//! Everything here is brought up by the `pci` late-init stage ([`pci::init`]: scan and resource
//! assignment, no drivers), then the `virtio` stage ([`virtio::init`]: devices on both buses),
//! the `nvme` stage ([`nvme::init`]: NVMe disks), the `ahci` stage ([`ahci::init`]: SATA disks)
//! and the `usb` stage ([`usb::init`]: USB keyboards and mice), then the `display` stage
//! ([`display::init`]) picks a framebuffer fallback if virtio-gpu is absent.

pub mod ahci;
pub mod audio;
pub mod block;
#[cfg(feature = "selftest")]
mod disk_tests;
pub mod display;
pub mod entropy;
pub mod fw_cfg;
#[cfg(feature = "selftest")]
mod gfxdemo;
pub mod hda;
pub mod input;
pub mod lfb;
pub mod net;
pub mod nvme;
pub mod observer;
pub mod partition;
pub mod pci;
pub mod r8168;
pub mod rtc;
pub mod usb;
pub mod virtio;
pub mod wlan;
