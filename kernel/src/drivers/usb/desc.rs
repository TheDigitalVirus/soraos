//! USB descriptors: the HID boot interfaces of a configuration.

use alloc::vec::Vec;

const INTERFACE: u8 = 4;
const ENDPOINT: u8 = 5;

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

/// The boot interfaces of a configuration descriptor (with everything that follows it), each
/// with its first interrupt IN endpoint. Only alternate setting 0.
pub fn hid_interfaces(cfg: &[u8]) -> Vec<HidInterface> {
    let mut found = Vec::new();
    let mut current: Option<(u8, Boot)> = None;
    let mut rest = cfg;
    while let [len, kind, ..] = *rest {
        let len = usize::from(len);
        if len < 2 || len > rest.len() {
            break;
        }
        let d = &rest[..len];
        rest = &rest[len..];
        match (kind, d) {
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
        }
    );
}
