//! Hubs: where a device behind them is, and what a hub says of itself and of its ports.
//! SuperSpeed hubs are not driven (the USB 2 half of a USB 3 hub is).

use core::time::Duration;

/// Speeds, as the xHCI port registers and slot contexts number them.
pub const FULL: u32 = 1;
pub const LOW: u32 = 2;
pub const HIGH: u32 = 3;

/// Hubs between the root port and a device, at most (USB 2.0, and the route string).
const MAX_TIERS: u8 = 5;

/// Hub class features of a port.
pub const PORT_RESET: u8 = 4;
pub const PORT_POWER: u8 = 8;
pub const C_PORT_CONNECTION: u8 = 16;
pub const C_PORT_RESET: u8 = 20;

/// Where a device is on the bus, as a slot context says it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Location {
    /// The root hub port, from 1.
    pub root: u8,
    /// Four bits a tier: the port taken on each hub, the nearest to the root in the low bits.
    pub route: u32,
    /// Hubs on the way.
    pub tiers: u8,
    /// The high-speed hub that talks to a low- or full-speed device for the controller
    /// (its transaction translator): that hub's slot, and the port taken on it.
    pub tt: Option<(u8, u8)>,
}

impl Location {
    pub fn root(port: u8) -> Location {
        Location {
            root: port,
            route: 0,
            tiers: 0,
            tt: None,
        }
    }

    /// The device of `speed` on `port` of the hub that is here, has `slot` and runs at
    /// `hub_speed`. `None` past what a route can say.
    pub fn behind(&self, slot: u8, hub_speed: u32, port: u8, speed: u32) -> Option<Location> {
        if self.tiers >= MAX_TIERS || port == 0 || port > 15 {
            return None;
        }
        let tt = match speed {
            FULL | LOW if hub_speed == HIGH => Some((slot, port)),
            // Behind a slower hub the translator above it still does the work.
            FULL | LOW => self.tt,
            _ => None,
        };
        Some(Location {
            root: self.root,
            route: self.route | u32::from(port) << (4 * self.tiers),
            tiers: self.tiers + 1,
            tt,
        })
    }

    /// The first three words of the slot context (without the count of endpoint contexts).
    pub fn slot_context(&self, speed: u32) -> [u32; 3] {
        let tt = self
            .tt
            .map_or(0, |(slot, port)| u32::from(slot) | u32::from(port) << 8);
        [self.route | speed << 20, u32::from(self.root) << 16, tt]
    }
}

/// What the hub descriptor says.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Descriptor {
    pub ports: u8,
    /// From power on a port to power good.
    pub power_good: Duration,
    /// The translator's think time, as the slot context takes it (high-speed hubs).
    pub think_time: u32,
}

/// Parses a USB 2 hub descriptor.
pub fn descriptor(d: &[u8]) -> Option<Descriptor> {
    let &[len, 0x29, ports, characteristics, _, power, ..] = d else {
        return None;
    };
    (len >= 7 && ports > 0).then(|| Descriptor {
        ports,
        power_good: Duration::from_millis(2 * u64::from(power)),
        think_time: u32::from(characteristics >> 5 & 3),
    })
}

/// The answer to "get port status".
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PortStatus {
    pub connected: bool,
    pub enabled: bool,
    /// Of the device on the port; known once the port is enabled.
    pub speed: u32,
    /// A reset has ended since this was last cleared.
    pub reset_done: bool,
}

pub fn port_status(s: [u8; 4]) -> PortStatus {
    let status = u16::from_le_bytes([s[0], s[1]]);
    let change = u16::from_le_bytes([s[2], s[3]]);
    PortStatus {
        connected: status & 1 != 0,
        enabled: status & 1 << 1 != 0,
        speed: if status & 1 << 9 != 0 {
            LOW
        } else if status & 1 << 10 != 0 {
            HIGH
        } else {
            FULL
        },
        reset_done: change & 1 << 4 != 0,
    }
}

#[cfg(feature = "selftest")]
mod tests {
    use super::*;

    crate::ktest!(
        fn usb_hub_routes() {
            // A keyboard (low speed) on port 3 of a high-speed hub on root port 2: the hub
            // translates for it.
            let hub = Location::root(2);
            let kbd = hub.behind(5, HIGH, 3, LOW).expect("a place");
            assert_eq!((kbd.route, kbd.tiers, kbd.tt), (3, 1, Some((5, 3))));
            assert_eq!(kbd.slot_context(LOW), [3 | LOW << 20, 2 << 16, 5 | 3 << 8]);
            // A full-speed hub there, and a mouse behind it: the same translator.
            let inner = hub.behind(5, HIGH, 4, FULL).expect("a place");
            let mouse = inner.behind(6, FULL, 2, LOW).expect("a place");
            assert_eq!(
                (mouse.route, mouse.tiers, mouse.tt),
                (0x24, 2, Some((5, 4)))
            );
            // Fast devices need no translator, and a full-speed hub has none.
            assert_eq!(hub.behind(5, HIGH, 1, HIGH).expect("a place").tt, None);
            assert_eq!(hub.behind(5, FULL, 1, FULL).expect("a place").tt, None);
            // Five hubs, ports 1 to 15.
            let mut at = hub;
            for _ in 0..5 {
                at = at.behind(1, FULL, 15, FULL).expect("a place");
            }
            assert_eq!(at.route, 0xf_ffff);
            assert_eq!(at.behind(1, FULL, 1, FULL), None);
            assert_eq!(hub.behind(1, FULL, 16, FULL), None);
        }
    );

    crate::ktest!(
        fn usb_hub_descriptors() {
            let d = descriptor(&[9, 0x29, 4, 0xe9, 0, 50, 100, 0, 0xff]).expect("a hub");
            assert_eq!((d.ports, d.think_time), (4, 3));
            assert_eq!(d.power_good, Duration::from_millis(100));
            assert_eq!(descriptor(&[9, 0x2a, 4, 0, 0, 0, 0, 0, 0]), None);
            assert_eq!(descriptor(&[9, 0x29, 0, 0, 0, 0, 0, 0, 0]), None);
            assert_eq!(descriptor(&[9, 0x29, 4]), None);
            let s = port_status([0x03, 0x05, 0x10, 0]);
            assert!(s.connected && s.enabled && s.reset_done);
            assert_eq!(s.speed, HIGH);
            assert_eq!(port_status([0x01, 0x03, 0, 0]).speed, LOW);
            assert_eq!(port_status([0x01, 0x01, 0, 0]).speed, FULL);
        }
    );
}
