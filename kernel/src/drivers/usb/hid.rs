//! HID boot protocol reports to evdev events.
//!
//! A keyboard reports the keys held: a byte of modifiers, a reserved byte and up to six key
//! usages. A mouse reports its buttons and how far it moved; a fourth byte, where there is one,
//! is the wheel.

use crate::drivers::input::ev;

/// The most events one report gives (keyboard: 8 modifiers, 6 keys up, 6 down, the SYN).
pub const MAX_EVENTS: usize = 21;

/// Events of one report, as (type, code, value).
pub struct Events {
    list: [(u16, u16, i32); MAX_EVENTS],
    len: usize,
}

impl Events {
    pub const fn new() -> Self {
        Events {
            list: [(0, 0, 0); MAX_EVENTS],
            len: 0,
        }
    }

    pub fn as_slice(&self) -> &[(u16, u16, i32)] {
        &self.list[..self.len]
    }

    fn push(&mut self, ev_type: u16, code: u16, value: i32) {
        if self.len < MAX_EVENTS {
            self.list[self.len] = (ev_type, code, value);
            self.len += 1;
        }
    }

    /// Ends the packet, if there is one.
    fn sync(&mut self) {
        if self.len > 0 {
            self.push(ev::EV_SYN, ev::SYN_REPORT, 0);
        }
    }
}

/// The evdev codes of the modifier bits, from bit 0: left Ctrl, Shift, Alt, Meta, then right.
const MODIFIERS: [u16; 8] = [29, 42, 56, 125, 97, 54, 100, 126];

/// The evdev codes of usages 0x04..=0x67 of the keyboard page.
#[rustfmt::skip]
const KEYS: [u16; 100] = [
    // A to Z.
    30, 48, 46, 32, 18, 33, 34, 35, 23, 36, 37, 38, 50, 49, 24, 25, 16, 19, 31, 20, 22, 47, 17,
    45, 21, 44,
    // 1 to 9, 0.
    2, 3, 4, 5, 6, 7, 8, 9, 10, 11,
    // Enter, Esc, Backspace, Tab, Space, - = [ ] \, the ISO key by Enter, ; ' ` , . /, Caps.
    28, 1, 14, 15, 57, 12, 13, 26, 27, 43, 43, 39, 40, 41, 51, 52, 53, 58,
    // F1 to F12.
    59, 60, 61, 62, 63, 64, 65, 66, 67, 68, 87, 88,
    // Print Screen, Scroll Lock, Pause, Insert, Home, Page Up, Delete, End, Page Down.
    99, 70, 119, 110, 102, 104, 111, 107, 109,
    // Right, Left, Down, Up.
    106, 105, 108, 103,
    // Num Lock, keypad / * - + Enter, 1 to 9, 0, the decimal point.
    69, 98, 55, 74, 78, 96, 79, 80, 81, 75, 76, 77, 71, 72, 73, 82, 83,
    // The ISO key by left Shift, Menu, Power, keypad =.
    86, 127, 116, 117,
];

/// The evdev code of a keyboard page usage (modifiers come as bits, not here).
fn key(usage: u8) -> Option<u16> {
    Some(match usage {
        0x04..=0x67 => KEYS[usize::from(usage - 0x04)],
        0x7f => 113, // mute
        0x80 => 115, // volume up
        0x81 => 114, // volume down
        0x85 => 121, // keypad comma (ABNT2)
        0x87 => 89,  // International1: the ABNT2 / ? key, Japanese Ro
        0x88 => 93,
        0x89 => 124,
        0x8a => 92,
        0x8b => 94,
        0x90 => 122,
        0x91 => 123,
        _ => return None,
    })
}

/// Keys with no auto-repeat: the lock keys and Pause.
fn repeats(code: u16) -> bool {
    !matches!(code, 58 | 69 | 70 | 119)
}

/// How many different keys a boot keyboard can send.
pub const KEY_COUNT: u32 = 118;

/// The usage that says more keys are held than the report has room for.
const ROLLOVER: u8 = 1;

/// A keyboard: what it held in the last report.
#[derive(Default)]
pub struct Keyboard {
    modifiers: u8,
    keys: [u8; 6],
    /// The key that auto-repeats: the last one pressed, while held.
    repeat: Option<u16>,
}

impl Keyboard {
    /// Takes a report, and gives what changed.
    pub fn report(&mut self, r: &[u8]) -> Events {
        let mut out = Events::new();
        let [modifiers, _, ref rest @ ..] = *r else {
            return out;
        };
        let changed = modifiers ^ self.modifiers;
        for (i, code) in MODIFIERS.into_iter().enumerate() {
            if changed & (1 << i) != 0 {
                out.push(ev::EV_KEY, code, i32::from(modifiers & (1 << i) != 0));
            }
        }
        self.modifiers = modifiers;
        let mut keys = [0u8; 6];
        let n = rest.len().min(6);
        keys[..n].copy_from_slice(&rest[..n]);
        // Too many keys at once: the list says nothing, what was held still is.
        if !keys.contains(&ROLLOVER) {
            for u in self.keys {
                if u != 0
                    && !keys.contains(&u)
                    && let Some(code) = key(u)
                {
                    out.push(ev::EV_KEY, code, 0);
                    if self.repeat == Some(code) {
                        self.repeat = None;
                    }
                }
            }
            for u in keys {
                if u != 0
                    && !self.keys.contains(&u)
                    && let Some(code) = key(u)
                {
                    out.push(ev::EV_KEY, code, 1);
                    self.repeat = repeats(code).then_some(code);
                }
            }
            self.keys = keys;
        }
        out.sync();
        out
    }

    /// The key to repeat while nothing changes.
    pub fn repeating(&self) -> Option<u16> {
        self.repeat
    }

    /// The events of one repetition.
    pub fn repetition(&self) -> Events {
        let mut out = Events::new();
        if let Some(code) = self.repeat {
            out.push(ev::EV_KEY, code, 2);
        }
        out.sync();
        out
    }
}

const BUTTONS: [u16; 3] = [ev::BTN_LEFT, ev::BTN_RIGHT, ev::BTN_MIDDLE];

/// A mouse: the buttons it held in the last report.
#[derive(Default)]
pub struct Mouse {
    buttons: u8,
}

impl Mouse {
    /// Takes a report, and gives what changed.
    pub fn report(&mut self, r: &[u8]) -> Events {
        let mut out = Events::new();
        let [buttons, x, y, ref rest @ ..] = *r else {
            return out;
        };
        let wheel = rest.first().map_or(0, |&w| i32::from(w as i8));
        // Motion first: a click lands where the pointer is now.
        for (code, v) in [
            (ev::REL_X, i32::from(x as i8)),
            (ev::REL_Y, i32::from(y as i8)),
            (ev::REL_WHEEL, wheel),
        ] {
            if v != 0 {
                out.push(ev::EV_REL, code, v);
            }
        }
        let changed = buttons ^ self.buttons;
        for (i, code) in BUTTONS.into_iter().enumerate() {
            if changed & (1 << i) != 0 {
                out.push(ev::EV_KEY, code, i32::from(buttons & (1 << i) != 0));
            }
        }
        self.buttons = buttons;
        out.sync();
        out
    }
}

#[cfg(feature = "selftest")]
mod tests {
    use super::*;
    use alloc::vec::Vec;

    const SYN: (u16, u16, i32) = (ev::EV_SYN, ev::SYN_REPORT, 0);

    fn down(code: u16) -> (u16, u16, i32) {
        (ev::EV_KEY, code, 1)
    }

    fn up(code: u16) -> (u16, u16, i32) {
        (ev::EV_KEY, code, 0)
    }

    crate::ktest!(
        fn usb_keyboard_reports() {
            let mut k = Keyboard::default();
            // Shift, then A with it, then B while A stays.
            assert_eq!(
                k.report(&[2, 0, 0, 0, 0, 0, 0, 0]).as_slice(),
                [down(42), SYN]
            );
            assert_eq!(k.repeating(), None);
            assert_eq!(
                k.report(&[2, 0, 4, 0, 0, 0, 0, 0]).as_slice(),
                [down(30), SYN]
            );
            assert_eq!(
                k.report(&[2, 0, 4, 5, 0, 0, 0, 0]).as_slice(),
                [down(48), SYN]
            );
            assert_eq!(k.repeating(), Some(48));
            assert_eq!(k.repetition().as_slice(), [(ev::EV_KEY, 48, 2), SYN]);
            // Nothing new; then a rollover report, which changes no key.
            assert_eq!(k.report(&[2, 0, 4, 5, 0, 0, 0, 0]).as_slice(), []);
            assert_eq!(k.report(&[2, 0, 1, 1, 1, 1, 1, 1]).as_slice(), []);
            // B released: it stops repeating, A does not start again.
            assert_eq!(
                k.report(&[2, 0, 4, 0, 0, 0, 0, 0]).as_slice(),
                [up(48), SYN]
            );
            assert_eq!(k.repeating(), None);
            assert_eq!(k.report(&[0; 8]).as_slice(), [up(42), up(30), SYN]);
            // Caps Lock does not repeat; the ABNT2 keys and the last of the table.
            assert_eq!(
                k.report(&[0, 0, 0x39, 0, 0, 0, 0, 0]).as_slice(),
                [down(58), SYN]
            );
            assert_eq!(k.repeating(), None);
            assert_eq!(
                k.report(&[0, 0, 0x87, 0x85, 0x64, 0x67, 0, 0]).as_slice(),
                [up(58), down(89), down(121), down(86), down(117), SYN]
            );
            assert_eq!(
                (key(0x1d), key(0x52), key(0x63), key(3)),
                (Some(44), Some(103), Some(83), None)
            );
            let mut codes: Vec<u16> = (0..=255).filter_map(key).chain(MODIFIERS).collect();
            codes.sort_unstable();
            codes.dedup();
            assert_eq!(codes.len(), KEY_COUNT as usize);
            // Every key at once: all fit.
            let mut k = Keyboard::default();
            k.report(&[0, 0, 4, 5, 6, 7, 8, 9]);
            assert_eq!(
                k.report(&[0xff, 0, 10, 11, 12, 13, 14, 15])
                    .as_slice()
                    .len(),
                MAX_EVENTS
            );
            assert_eq!(k.report(&[]).as_slice(), []);
        }
    );

    crate::ktest!(
        fn usb_mouse_reports() {
            let mut m = Mouse::default();
            assert_eq!(
                m.report(&[1, 5, 0xfd]).as_slice(),
                [
                    (ev::EV_REL, ev::REL_X, 5),
                    (ev::EV_REL, ev::REL_Y, -3),
                    down(ev::BTN_LEFT),
                    SYN
                ]
            );
            assert_eq!(
                m.report(&[0, 0, 0, 0xff]).as_slice(),
                [(ev::EV_REL, ev::REL_WHEEL, -1), up(ev::BTN_LEFT), SYN]
            );
            assert_eq!(m.report(&[0, 0, 0, 0]).as_slice(), []);
            assert_eq!(m.report(&[1, 2]).as_slice(), []);
        }
    );
}
