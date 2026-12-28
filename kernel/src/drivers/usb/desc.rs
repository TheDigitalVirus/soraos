//! USB descriptors: the HID boot, mass storage and CDC Ethernet interfaces of a
//! configuration.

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

/// The endpoints of a Wi-Fi stick's first interface: bulk IN for what it receives, the first
/// bulk OUT for its microcontroller and the third for the frames to send (MT7601U: in the
/// order commands, background, best effort).
pub fn wifi_bulks(cfg: &[u8]) -> Option<(BulkEndpoint, BulkEndpoint, BulkEndpoint)> {
    Some((
        bulk(cfg, 0x80, 0)?,
        bulk(cfg, 0, 0)?,
        bulk(cfg, 0, 2)?,
    ))
}

/// Bulk endpoint number `nth` of one direction, on the first interface.
fn bulk(cfg: &[u8], direction: u8, mut nth: usize) -> Option<BulkEndpoint> {
    let mut inside = false;
    for d in descriptors(cfg) {
        match *d {
            [_, INTERFACE, ..] if inside => break,
            [_, INTERFACE, _, 0, ..] => inside = true,
            [_, ENDPOINT, address, attributes, lo, hi, ..]
                if inside
                    && address & 0x80 == direction
                    && address & 0x0f != 0
                    && attributes & 3 == 2 =>
            {
                if nth > 0 {
                    nth -= 1;
                    continue;
                }
                let max_packet = u16::from_le_bytes([lo, hi]) & 0x7ff;
                return (max_packet != 0).then_some(BulkEndpoint {
                    number: address & 0x0f,
                    max_packet,
                    burst: 0,
                });
            }
            _ => {}
        }
    }
    None
}

/// A CDC Ethernet (ECM) function: a control interface and a data interface with two bulk
/// endpoints.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct EcmInterface {
    /// `bConfigurationValue` of the configuration it is in.
    pub configuration: u8,
    pub control: u8,
    /// The data interface, and its setting that has the endpoints.
    pub data: u8,
    pub alternate: u8,
    /// The string descriptor with the address, in hexadecimal.
    pub mac_string: u8,
    /// Where the device says that the cable came or went, and how often it is asked.
    pub interrupt: Option<BulkEndpoint>,
    pub interval: u8,
    pub bulk_in: BulkEndpoint,
    pub bulk_out: BulkEndpoint,
}

/// The CDC Ethernet function of a configuration descriptor, if it has a whole one.
pub fn ecm_interface(cfg: &[u8]) -> Option<EcmInterface> {
    const CLASS_SPECIFIC: u8 = 0x24;
    const ETHERNET: u8 = 0x0f;
    let configuration = *cfg.get(5)?;
    let mut control = None;
    let mut mac_string = None;
    let (mut interrupt, mut interval) = (None, 0);
    // The interface being read: (number, setting, class, subclass).
    let mut at = (0, 0, 0, 0);
    let mut data = None;
    let (mut bulk_in, mut bulk_out) = (BulkEndpoint::default(), BulkEndpoint::default());
    let complete = |i: &BulkEndpoint, o: &BulkEndpoint| {
        i.number != 0 && o.number != 0 && i.max_packet != 0 && o.max_packet != 0
    };
    for d in descriptors(cfg) {
        match *d {
            [_, INTERFACE, number, alternate, _, class, subclass, ..] => {
                if data.is_some() && complete(&bulk_in, &bulk_out) {
                    break;
                }
                at = (number, alternate, class, subclass);
                data = None;
                (bulk_in, bulk_out) = Default::default();
                // Communications, Ethernet networking.
                if (class, subclass) == (2, 6) {
                    control = Some(number);
                } else if class == 0x0a && control.is_some() {
                    data = Some((number, alternate));
                }
            }
            [_, CLASS_SPECIFIC, ETHERNET, index, ..] if (at.2, at.3) == (2, 6) => {
                mac_string = Some(index);
            }
            [_, ENDPOINT, address, attributes, lo, hi, every, ..] if address & 0x0f != 0 => {
                let e = BulkEndpoint {
                    number: address & 0x0f,
                    max_packet: u16::from_le_bytes([lo, hi]) & 0x7ff,
                    burst: 0,
                };
                let towards_host = address & 0x80 != 0;
                if (at.2, at.3) == (2, 6) && towards_host && attributes & 3 == 3 {
                    (interrupt, interval) = (Some(e), every);
                } else if data.is_some() && attributes & 3 == 2 {
                    *(if towards_host {
                        &mut bulk_in
                    } else {
                        &mut bulk_out
                    }) = e;
                }
            }
            _ => {}
        }
    }
    let (data, alternate) = data.filter(|_| complete(&bulk_in, &bulk_out))?;
    Some(EcmInterface {
        configuration,
        control: control?,
        data,
        alternate,
        mac_string: mac_string?,
        interrupt: interrupt.filter(|e| e.max_packet != 0),
        interval,
        bulk_in,
        bulk_out,
    })
}

/// Twelve hexadecimal digits as an Ethernet address of one card.
pub fn mac_address(text: &str) -> Option<[u8; 6]> {
    if text.len() != 12 || !text.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let mut mac = [0u8; 6];
    for (i, b) in mac.iter_mut().enumerate() {
        *b = u8::from_str_radix(&text[2 * i..2 * i + 2], 16).ok()?;
    }
    (mac[0] & 1 == 0 && mac != [0; 6]).then_some(mac)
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
        fn usb_wifi_bulks() {
            // Vendor interface: bulk IN first, then three OUT.
            #[rustfmt::skip]
            let cfg = [
                9, 2, 46, 0, 1, 1, 0, 0x80, 50,
                9, 4, 0, 0, 4, 0xff, 0xff, 0xff, 0,
                7, 5, 0x84, 2, 0, 2, 0,
                7, 5, 0x08, 2, 0, 2, 0,
                7, 5, 0x04, 2, 0, 2, 0,
                7, 5, 0x05, 2, 0, 2, 0,
            ];
            let (input, command, data) = wifi_bulks(&cfg).unwrap();
            assert_eq!((input.number, command.number, data.number), (4, 8, 5));
            assert_eq!(data.max_packet, 512);
            assert!(wifi_bulks(&cfg[..39]).is_none());
        }
    );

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
        fn usb_ethernet_interface() {
            // Configuration 1: control interface 0, data interface 1 whose setting 0 has
            // no endpoints.
            #[rustfmt::skip]
            let cfg = [
                9, 2, 80, 0, 2, 1, 0, 0xc0, 50,
                9, 4, 0, 0, 1, 2, 6, 0, 0,
                5, 0x24, 0, 0x10, 1,
                5, 0x24, 6, 0, 1,
                13, 0x24, 0x0f, 3, 0, 0, 0, 0, 0xea, 5, 0, 0, 0,
                7, 5, 0x81, 3, 16, 0, 32,
                9, 4, 1, 0, 0, 0x0a, 0, 0, 0,
                9, 4, 1, 1, 2, 0x0a, 0, 0, 0,
                7, 5, 0x82, 2, 64, 0, 0,
                7, 5, 0x02, 2, 64, 0, 0,
            ];
            let ep = |number, max_packet| BulkEndpoint {
                number,
                max_packet,
                burst: 0,
            };
            let want = EcmInterface {
                configuration: 1,
                control: 0,
                data: 1,
                alternate: 1,
                mac_string: 3,
                interrupt: Some(ep(1, 16)),
                interval: 32,
                bulk_in: ep(2, 64),
                bulk_out: ep(2, 64),
            };
            assert_eq!(ecm_interface(&cfg), Some(want));
            // Cut before the last endpoint there is no adapter, and no panic anywhere.
            for n in 0..cfg.len() {
                assert_eq!(ecm_interface(&cfg[..n]), None);
            }
            assert!(storage_interface(&cfg).is_none() && hid_interfaces(&cfg).is_empty());
            assert_eq!(
                mac_address("40A1b2C3d4E5"),
                Some([0x40, 0xa1, 0xb2, 0xc3, 0xd4, 0xe5])
            );
            for bad in [
                "",
                "40a1b2c3d4e",
                "+0a1b2c3d4e5",
                "41a1b2c3d4e5",
                "000000000000",
            ] {
                assert_eq!(mac_address(bad), None);
            }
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
