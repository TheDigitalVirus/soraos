//! USB descriptors: the HID boot and mass storage interfaces of a configuration.

use alloc::vec::Vec;

const INTERFACE: u8 = 4;
const ENDPOINT: u8 = 5;
/// The SuperSpeed companion of the endpoint before it.
const COMPANION: u8 = 0x30;

/// Interface class mass storage, subclass "SCSI commands", protocol "bulk only".
const STORAGE: (u8, u8, u8) = (8, 6, 0x50);

/// Interface class HID, subclass "boot interface".
const HID: u8 = 3;
const BOOT: u8 = 1;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Boot {
    Keyboard,
    Mouse,
}

/// A HID interface with a boot protocol, and the endpoint its reports come by.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HidInterface {
    pub number: u8,
    pub boot: Boot,
    /// Endpoint number (1..=15) of the interrupt IN endpoint.
    pub endpoint: u8,
    pub max_packet: u16,
    /// `bInterval`.
    pub interval: u8,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct BulkEndpoint {
    /// Endpoint number (1..=15).
    pub number: u8,
    pub max_packet: u16,
    /// Packets in a SuperSpeed burst, less one.
    pub burst: u8,
}

/// A mass storage interface that takes SCSI commands over two bulk endpoints.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StorageInterface {
    pub number: u8,
    pub bulk_in: BulkEndpoint,
    pub bulk_out: BulkEndpoint,
}

/// The descriptors of a configuration, one by one, up to the first whose length is wrong.
fn descriptors(mut rest: &[u8]) -> impl Iterator<Item = &[u8]> {
    core::iter::from_fn(move || {
        let len = usize::from(*rest.first()?);
        if len < 2 || len > rest.len() {
            return None;
        }
        let (d, after) = rest.split_at(len);
        rest = after;
        Some(d)
    })
}

/// The first bulk-only mass storage interface (alternate setting 0) with both its endpoints.
pub fn storage_interface(cfg: &[u8]) -> Option<StorageInterface> {
    let mut number = None;
    let (mut bulk_in, mut bulk_out) = (BulkEndpoint::default(), BulkEndpoint::default());
    // The endpoint a companion descriptor would be of: true for the IN one.
    let mut last = None;
    for d in descriptors(cfg) {
        match *d {
            [_, INTERFACE, n, alternate, _, class, subclass, protocol, ..] => {
                if bulk_in.number != 0 && bulk_out.number != 0 {
                    break;
                }
                let is = alternate == 0 && (class, subclass, protocol) == STORAGE;
                number = is.then_some(n);
                (bulk_in, bulk_out, last) = (Default::default(), Default::default(), None);
            }
            [_, ENDPOINT, address, attributes, lo, hi, ..] => {
                last = None;
                if number.is_some() && address & 0x0f != 0 && attributes & 3 == 2 {
                    let e = BulkEndpoint {
                        number: address & 0x0f,
                        max_packet: u16::from_le_bytes([lo, hi]) & 0x7ff,
                        burst: 0,
                    };
                    let towards_host = address & 0x80 != 0;
                    *(if towards_host {
                        &mut bulk_in
                    } else {
                        &mut bulk_out
                    }) = e;
                    last = Some(towards_host);
                }
            }
            [_, COMPANION, burst, ..] => {
                if let Some(towards_host) = last.take() {
                    let e = if towards_host {
                        &mut bulk_in
                    } else {
                        &mut bulk_out
                    };
                    e.burst = burst.min(15);
                }
            }
            _ => {}
        }
    }
    let complete = bulk_in.number != 0 && bulk_out.number != 0;
    let sized = bulk_in.max_packet != 0 && bulk_out.max_packet != 0;
    number
        .filter(|_| complete && sized)
        .map(|number| StorageInterface {
            number,
            bulk_in,
            bulk_out,
        })
}

/// The boot interfaces of a configuration descriptor (with everything that follows it), each
/// with its first interrupt IN endpoint. Only alternate setting 0.
pub fn hid_interfaces(cfg: &[u8]) -> Vec<HidInterface> {
    let mut found = Vec::new();
    let mut current: Option<(u8, Boot)> = None;
    for d in descriptors(cfg) {
        match (d[1], d) {
            (INTERFACE, &[_, _, number, alternate, _, class, subclass, protocol, ..]) => {
                let boot = match protocol {
                    1 => Some(Boot::Keyboard),
                    2 => Some(Boot::Mouse),
                    _ => None,
                };
                current = boot
                    .filter(|_| alternate == 0 && class == HID && subclass == BOOT)
                    .map(|b| (number, b));
            }
            (ENDPOINT, &[_, _, address, attributes, lo, hi, interval, ..]) => {
                // Interrupt, towards the host.
                let wanted = address & 0x80 != 0 && address & 0x0f != 0 && attributes & 3 == 3;
                if wanted && let Some((number, boot)) = current.take() {
                    found.push(HidInterface {
                        number,
                        boot,
                        endpoint: address & 0x0f,
                        max_packet: u16::from_le_bytes([lo, hi]) & 0x7ff,
                        interval,
                    });
                }
            }
            _ => {}
        }
    }
    found
}

#[cfg(feature = "selftest")]
mod tests {
    use super::*;

    crate::ktest!(
        fn usb_hid_interfaces() {
            // A receiver with a keyboard, a mouse and a vendor interface.
            #[rustfmt::skip]
            let cfg = [
                9, 2, 84, 0, 3, 1, 0, 0xa0, 50,
                9, 4, 0, 0, 1, 3, 1, 1, 0,
                9, 0x21, 0x11, 1, 0, 1, 0x22, 65, 0,
                7, 5, 0x81, 3, 8, 0, 10,
                9, 4, 1, 0, 2, 3, 1, 2, 0,
                7, 5, 0x02, 3, 8, 0, 10,
                7, 5, 0x83, 3, 4, 0, 7,
                9, 4, 2, 0, 1, 0xff, 0, 0, 0,
                7, 5, 0x84, 3, 32, 0, 1,
            ];
            let found = hid_interfaces(&cfg);
            assert_eq!(
                found,
                [
                    HidInterface {
                        number: 0,
                        boot: Boot::Keyboard,
                        endpoint: 1,
                        max_packet: 8,
                        interval: 10
                    },
                    HidInterface {
                        number: 1,
                        boot: Boot::Mouse,
                        endpoint: 3,
                        max_packet: 4,
                        interval: 7
                    },
                ]
            );
            // Cut anywhere, or with a length that lies: no panic.
            for n in 0..cfg.len() {
                assert!(hid_interfaces(&cfg[..n]).len() <= 2);
            }
            assert!(hid_interfaces(&[0, 4, 0, 0]).is_empty());
            assert!(hid_interfaces(&[200, 4, 0, 0]).is_empty());
            assert!(storage_interface(&cfg).is_none());
        }
    );

    crate::ktest!(
        fn usb_storage_interface() {
            // A SuperSpeed stick that also offers UAS as alternate setting 1.
            #[rustfmt::skip]
            let cfg = [
                9, 2, 85, 0, 1, 1, 0, 0x80, 50,
                9, 4, 0, 0, 2, 8, 6, 0x50, 0,
                7, 5, 0x81, 2, 0, 4, 0,
                6, 0x30, 7, 0, 0, 0,
                7, 5, 0x02, 2, 0, 4, 0,
                6, 0x30, 3, 0, 0, 0,
                9, 4, 0, 1, 4, 8, 6, 0x62, 0,
                7, 5, 0x83, 2, 0, 4, 0,
                7, 5, 0x04, 2, 0, 4, 0,
            ];
            let ep = |number, burst| BulkEndpoint {
                number,
                max_packet: 1024,
                burst,
            };
            let want = StorageInterface {
                number: 0,
                bulk_in: ep(1, 7),
                bulk_out: ep(2, 3),
            };
            assert_eq!(storage_interface(&cfg), Some(want));
            // Without both endpoints there is no disk; and no panic wherever it is cut.
            assert_eq!(storage_interface(&cfg[..31]), None);
            for n in 0..cfg.len() {
                let _ = storage_interface(&cfg[..n]);
            }
            assert!(hid_interfaces(&cfg).is_empty());
        }
    );
}
