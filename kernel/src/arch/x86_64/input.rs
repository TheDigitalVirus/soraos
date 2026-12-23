//! The i8042 controller and the PS/2 keyboard and mouse behind it: a PC's built-in devices, and
//! what firmware emulates for USB ones until an OS takes USB over. ISA lines 1 (keyboard) and 12
//! (mouse). The devices publish evdev events, as virtio-input does.
//!
//! The controller translates the keyboard's scancodes into set 1, whose codes are the evdev ones
//! for the main block. A held key repeats by itself (the keyboard's typematic repeat) and is
//! reported with value 2, as evdev does.

use core::time::Duration;

use super::irqchip;
use super::port::{inb, outb};
use crate::drivers::input::{self, DeviceKind, InputDeviceInfo, InputEvent, ev};
use crate::sync::{Once, SpinLock};
use crate::time::{self, Instant};
use crate::{info, irq, warn};

/// The data port.
const DATA: u16 = 0x60;
/// Status when read, commands when written.
const STATUS: u16 = 0x64;

// Status bits.
/// A byte waits in the output buffer.
const OUT_FULL: u8 = 1 << 0;
/// The input buffer has not been consumed yet.
const IN_FULL: u8 = 1 << 1;
/// The waiting byte is the mouse's.
const AUX_DATA: u8 = 1 << 5;

// Configuration byte.
const CFG_IRQ_KBD: u8 = 1 << 0;
const CFG_IRQ_AUX: u8 = 1 << 1;
const CFG_TRANSLATE: u8 = 1 << 6;

// Controller commands.
const READ_CONFIG: u8 = 0x20;
const WRITE_CONFIG: u8 = 0x60;
const DISABLE_AUX: u8 = 0xa7;
const ENABLE_AUX: u8 = 0xa8;
const TEST_AUX: u8 = 0xa9;
const SELF_TEST: u8 = 0xaa;
const DISABLE_KBD: u8 = 0xad;
const ENABLE_KBD: u8 = 0xae;
const TO_AUX: u8 = 0xd4;

// Device commands and answers.
const GET_ID: u8 = 0xf2;
const SET_RATE: u8 = 0xf3;
const ENABLE_REPORTING: u8 = 0xf4;
const SET_DEFAULTS: u8 = 0xf6;
const ACK: u8 = 0xfa;
const RESEND: u8 = 0xfe;

/// How long one byte may take, at boot.
const TIMEOUT: Duration = Duration::from_millis(100);
/// Most bytes one interrupt takes: a controller stuck "full" must not hold the CPU.
const MAX_PER_IRQ: usize = 64;
/// A mouse packet with a longer gap inside is a broken one.
const PACKET_GAP_NS: u64 = 500_000_000;

const KBD_ISA_LINE: usize = 1;
const AUX_ISA_LINE: usize = 12;

/// `BUS_I8042` in evdev device ids.
const BUS_I8042: u16 = 0x11;

const BTN_CODES: [u16; 3] = [ev::BTN_LEFT, ev::BTN_RIGHT, ev::BTN_MIDDLE];
const KEY_SYSRQ: u16 = 99;
const KEY_PAUSE: u16 = 119;

/// The evdev code of a set 1 make code without prefix.
fn plain_key(make: u8) -> Option<u16> {
    Some(match make {
        0x01..=0x53 | 0x56..=0x58 => u16::from(make),
        0x54 => KEY_SYSRQ,
        // Japanese and Brazilian (ABNT2) keys.
        0x70 => 93,
        0x73 => 89,
        0x79 => 92,
        0x7b => 94,
        0x7d => 124,
        0x7e => 121,
        _ => return None,
    })
}

/// The evdev code of a set 1 make code after `0xE0`. The fake shifts (`2A`, `36`) the keyboard
/// wraps around some keys have none.
fn extended_key(make: u8) -> Option<u16> {
    Some(match make {
        0x1c => 96,  // keypad Enter
        0x1d => 97,  // right Ctrl
        0x20 => 113, // mute
        0x2e => 114, // volume down
        0x30 => 115, // volume up
        0x35 => 98,  // keypad /
        0x37 => KEY_SYSRQ,
        0x38 => 100, // right Alt
        0x46 => KEY_PAUSE,
        0x47 => 102, // Home
        0x48 => 103, // Up
        0x49 => 104, // Page Up
        0x4b => 105, // Left
        0x4d => 106, // Right
        0x4f => 107, // End
        0x50 => 108, // Down
        0x51 => 109, // Page Down
        0x52 => 110, // Insert
        0x53 => 111, // Delete
        0x5b => 125, // left Meta
        0x5c => 126, // right Meta
        0x5d => 127, // Menu
        _ => return None,
    })
}

/// Keyboard decoder state.
#[derive(Default)]
struct Keys {
    extended: bool,
    /// Bytes of a Pause sequence (`E1 1D 45`, `E1 9D C5`) still to come.
    pause: u8,
    /// Keys held, by evdev code.
    down: [u64; 4],
}

impl Keys {
    /// Takes one scancode byte; returns the key and its evdev value once complete.
    fn feed(&mut self, byte: u8) -> Option<(u16, i32)> {
        if self.pause > 0 {
            self.pause -= 1;
            return (self.pause == 0).then(|| (KEY_PAUSE, i32::from(byte & 0x80 == 0)));
        }
        match byte {
            0xe0 => {
                self.extended = true;
                return None;
            }
            0xe1 => {
                self.pause = 2;
                self.extended = false;
                return None;
            }
            // The keyboard lost bytes.
            0x00 | 0xff => {
                self.extended = false;
                return None;
            }
            _ => {}
        }
        let (make, released) = (byte & 0x7f, byte & 0x80 != 0);
        let code = if core::mem::take(&mut self.extended) {
            extended_key(make)?
        } else {
            plain_key(make)?
        };
        let (word, bit) = (usize::from(code / 64), 1u64 << (code % 64));
        let value = if released {
            self.down[word] &= !bit;
            0
        } else if self.down[word] & bit != 0 {
            2
        } else {
            self.down[word] |= bit;
            1
        };
        Some((code, value))
    }
}

/// One decoded mouse packet.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Motion {
    /// Held buttons: left, right, middle.
    buttons: u8,
    dx: i32,
    /// Positive down, as evdev (PS/2 counts up).
    dy: i32,
    /// Positive up, as evdev.
    wheel: i32,
}

/// Mouse decoder state: packets of 3 bytes, 4 with a wheel.
struct Packets {
    len: usize,
    bytes: [u8; 4],
    at: usize,
    last_ns: u64,
}

impl Packets {
    fn new(wheel: bool) -> Self {
        Packets {
            len: if wheel { 4 } else { 3 },
            bytes: [0; 4],
            at: 0,
            last_ns: 0,
        }
    }

    fn feed(&mut self, byte: u8, now: u64) -> Option<Motion> {
        if now.saturating_sub(self.last_ns) > PACKET_GAP_NS {
            self.at = 0;
        }
        self.last_ns = now;
        // The first byte of a packet has bit 3 set: skip until one does.
        if self.at == 0 && byte & 0x08 == 0 {
            return None;
        }
        self.bytes[self.at] = byte;
        self.at += 1;
        if self.at < self.len {
            return None;
        }
        self.at = 0;
        let [flags, x, y, z] = self.bytes;
        // Nine-bit two's complement, the sign in the first byte; useless after an overflow.
        let (dx, dy) = if flags & 0xc0 != 0 {
            (0, 0)
        } else {
            (
                i32::from(x) - (i32::from(flags & 0x10) << 4),
                i32::from(y) - (i32::from(flags & 0x20) << 3),
            )
        };
        let wheel = if self.len == 4 {
            -i32::from(z as i8)
        } else {
            0
        };
        Some(Motion {
            buttons: flags & 7,
            dx,
            dy: -dy,
            wheel,
        })
    }
}

/// Events of one interrupt, per device.
struct Batch {
    events: [InputEvent; 32],
    len: usize,
}

impl Batch {
    fn new() -> Self {
        Batch {
            events: [InputEvent::default(); 32],
            len: 0,
        }
    }

    fn push(&mut self, now: u64, device: u8, kind: DeviceKind, ev_type: u16, code: u16, v: i32) {
        if self.len == self.events.len() {
            input::publish(&self.events);
            self.len = 0;
        }
        self.events[self.len] = InputEvent {
            time_ns: now,
            device,
            kind: kind as u8,
            ev_type,
            code,
            _reserved: 0,
            value: v,
            raw: v,
        };
        self.len += 1;
    }
}

struct State {
    /// The input device id, and the decoder.
    keyboard: Option<(u8, Keys)>,
    mouse: Option<(u8, Packets)>,
    /// Buttons the last mouse packet held.
    buttons: u8,
}

static STATE: Once<SpinLock<State>> = Once::new();

impl State {
    fn byte(&mut self, aux: bool, byte: u8, now: u64, out: &mut Batch) {
        if !aux {
            let Some((id, keys)) = &mut self.keyboard else {
                return;
            };
            if let Some((code, value)) = keys.feed(byte) {
                let id = *id;
                out.push(now, id, DeviceKind::Keyboard, ev::EV_KEY, code, value);
                out.push(now, id, DeviceKind::Keyboard, ev::EV_SYN, ev::SYN_REPORT, 0);
            }
            return;
        }
        let Some((id, packets)) = &mut self.mouse else {
            return;
        };
        let Some(m) = packets.feed(byte, now) else {
            return;
        };
        let id = *id;
        let changed = m.buttons ^ self.buttons;
        self.buttons = m.buttons;
        if changed == 0 && m.dx == 0 && m.dy == 0 && m.wheel == 0 {
            return;
        }
        let mut push = |ty, code, v| out.push(now, id, DeviceKind::Mouse, ty, code, v);
        // Motion first: a click lands where the pointer is now.
        for (code, v) in [
            (ev::REL_X, m.dx),
            (ev::REL_Y, m.dy),
            (ev::REL_WHEEL, m.wheel),
        ] {
            if v != 0 {
                push(ev::EV_REL, code, v);
            }
        }
        for (i, code) in BTN_CODES.into_iter().enumerate() {
            if changed & (1 << i) != 0 {
                push(ev::EV_KEY, code, i32::from(m.buttons & (1 << i) != 0));
            }
        }
        push(ev::EV_SYN, ev::SYN_REPORT, 0);
    }
}

fn status() -> u8 {
    // SAFETY: reading the controller's status has no side effect.
    unsafe { inb(STATUS) }
}

fn data() -> u8 {
    // SAFETY: taking a byte from the controller's output buffer.
    unsafe { inb(DATA) }
}

/// Spins until `ready(status)`, for at most [`TIMEOUT`]. Boot (and the self-tests) only.
fn wait(ready: impl Fn(u8) -> bool) -> Option<()> {
    let deadline = Instant::now() + TIMEOUT;
    while !ready(status()) {
        if Instant::now() >= deadline {
            return None;
        }
        core::hint::spin_loop();
    }
    Some(())
}

fn command(cmd: u8) -> Option<()> {
    wait(|s| s & IN_FULL == 0)?;
    // SAFETY: a documented controller command.
    unsafe { outb(STATUS, cmd) };
    Some(())
}

fn write(byte: u8) -> Option<()> {
    wait(|s| s & IN_FULL == 0)?;
    // SAFETY: the controller takes data now.
    unsafe { outb(DATA, byte) };
    Some(())
}

fn read() -> Option<u8> {
    wait(|s| s & OUT_FULL != 0)?;
    Some(data())
}

fn flush() {
    for _ in 0..MAX_PER_IRQ {
        if status() & OUT_FULL == 0 {
            break;
        }
        data();
    }
}

/// Sends `byte` to the keyboard, or to the mouse, and waits for its acknowledgement.
fn send(aux: bool, byte: u8) -> Option<()> {
    for _ in 0..3 {
        if aux {
            command(TO_AUX)?;
        }
        write(byte)?;
        // Skips bytes already on their way (a key held at boot).
        for _ in 0..8 {
            match read()? {
                ACK => return Some(()),
                RESEND => break,
                _ => {}
            }
        }
    }
    None
}

/// Starts the keyboard, its port alone enabled.
fn start_keyboard() -> Option<()> {
    command(ENABLE_KBD)?;
    let r = send(false, ENABLE_REPORTING);
    command(DISABLE_KBD)?;
    r
}

/// Starts the mouse, its port alone enabled; `true` when it has a wheel.
fn start_mouse() -> Option<bool> {
    command(TEST_AUX)?;
    if read()? != 0 {
        return None;
    }
    command(ENABLE_AUX)?;
    let r = (|| {
        send(true, SET_DEFAULTS)?;
        // The IntelliMouse knock: these three rates, and a wheel mouse changes its id to 3.
        for rate in [200, 100, 80] {
            send(true, SET_RATE)?;
            send(true, rate)?;
        }
        send(true, GET_ID)?;
        let wheel = read()? == 3;
        send(true, SET_RATE)?;
        send(true, 100)?;
        send(true, ENABLE_REPORTING)?;
        Some(wheel)
    })();
    command(DISABLE_AUX)?;
    r
}

fn interrupt(_intid: u32, _ctx: usize) {
    drain();
}

/// Takes the waiting bytes, whichever port they are from, and publishes what they make.
fn drain() {
    let Some(state) = STATE.get() else { return };
    let now = time::now_ns();
    let mut batch = Batch::new();
    {
        let mut s = state.lock();
        for _ in 0..MAX_PER_IRQ {
            let st = status();
            if st & OUT_FULL == 0 {
                break;
            }
            let byte = data();
            s.byte(st & AUX_DATA != 0, byte, now, &mut batch);
        }
    }
    input::publish(&batch.events[..batch.len]);
}

/// Routes ISA line `line` to the calling CPU and enables it.
fn listen(line: usize) -> bool {
    let intid = irqchip::isa_intid(line);
    if let Err(e) = irq::register(intid, interrupt, 0) {
        warn!("ps2: cannot take interrupt {intid}: {e:?}");
        return false;
    }
    irq::set_trigger(intid, crate::dtb::Trigger::Edge);
    irq::enable(intid);
    true
}

/// Finds the controller and its devices and starts them. A machine without one is normal.
pub fn init() {
    // An empty I/O port reads all ones.
    if status() == 0xff {
        return;
    }
    if set_up().is_none() {
        warn!("ps2: the i8042 controller does not answer");
    }
}

fn set_up() -> Option<()> {
    command(DISABLE_KBD)?;
    command(DISABLE_AUX)?;
    flush();
    command(READ_CONFIG)?;
    let config = (read()? & !(CFG_IRQ_KBD | CFG_IRQ_AUX)) | CFG_TRANSLATE;
    command(WRITE_CONFIG)?;
    write(config)?;
    command(SELF_TEST)?;
    if read()? != 0x55 {
        return None;
    }
    // Some controllers reset the configuration with the self-test.
    command(WRITE_CONFIG)?;
    write(config)?;

    let keyboard = start_keyboard().is_some();
    flush();
    let mouse = start_mouse();
    flush();
    if !keyboard && mouse.is_none() {
        info!("ps2: no keyboard or mouse");
        return Some(());
    }
    // From here each device that answered is registered, listened to and enabled.
    let keyboard = keyboard.then(|| {
        let keys = (0..0x80)
            .flat_map(|m| [plain_key(m), extended_key(m)])
            .flatten()
            .count();
        let id = register(DeviceKind::Keyboard, "PS/2 keyboard", keys as u32, 1);
        info!("ps2: input{id} keyboard");
        (id, Keys::default())
    });
    let mouse = mouse.map(|wheel| {
        let name = if wheel {
            "PS/2 wheel mouse"
        } else {
            "PS/2 mouse"
        };
        let id = register(DeviceKind::Mouse, name, BTN_CODES.len() as u32, 2);
        info!(
            "ps2: input{id} mouse{}",
            if wheel { " with a wheel" } else { "" }
        );
        (id, Packets::new(wheel))
    });
    let mut irqs = 0;
    let (kbd, aux) = (keyboard.is_some(), mouse.is_some());
    STATE.call_once(|| {
        SpinLock::new(State {
            keyboard,
            mouse,
            buttons: 0,
        })
    });
    if kbd && listen(KBD_ISA_LINE) {
        irqs |= CFG_IRQ_KBD;
    }
    if aux && listen(AUX_ISA_LINE) {
        irqs |= CFG_IRQ_AUX;
    }
    command(WRITE_CONFIG)?;
    // Both ports still disabled (bits 4 and 5): the enable commands below clear them.
    write(config | 0x30 | irqs)?;
    if kbd {
        command(ENABLE_KBD)?;
    }
    if aux {
        command(ENABLE_AUX)?;
    }
    // A byte that arrived meanwhile has had its edge already.
    drain();
    Some(())
}

fn register(kind: DeviceKind, name: &str, keys: u32, product: u16) -> u8 {
    input::register_device(InputDeviceInfo {
        id: 0,
        kind,
        name: name.into(),
        abs: [None, None],
        keys,
        ids: (BUS_I8042, 1, product, 0),
    })
}

#[cfg(feature = "selftest")]
mod tests {
    use alloc::vec::Vec;

    use super::*;

    fn keys(bytes: &[u8]) -> Vec<(u16, i32)> {
        let mut k = Keys::default();
        bytes.iter().filter_map(|&b| k.feed(b)).collect()
    }

    crate::ktest!(
        fn ps2_scancodes_decode_to_evdev() {
            // A, held until the keyboard repeats it, released.
            assert_eq!(keys(&[0x1e, 0x1e, 0x9e]), [(30, 1), (30, 2), (30, 0)]);
            // Left Shift's release is 0xAA, the byte a keyboard also sends after a reset.
            assert_eq!(keys(&[0x2a, 0xaa]), [(42, 1), (42, 0)]);
            // Up arrow, wrapped in the fake shifts some keyboards send.
            assert_eq!(
                keys(&[0xe0, 0x2a, 0xe0, 0x48, 0xe0, 0xc8, 0xe0, 0xaa]),
                [(103, 1), (103, 0)]
            );
            // The same codes without the prefix are the keypad's.
            assert_eq!(keys(&[0x48, 0xc8]), [(72, 1), (72, 0)]);
            assert_eq!(
                keys(&[0xe1, 0x1d, 0x45, 0xe1, 0x9d, 0xc5]),
                [(KEY_PAUSE, 1), (KEY_PAUSE, 0)]
            );
            // ABNT2: the `/?` key and the keypad's dot.
            assert_eq!(keys(&[0x73, 0x7e]), [(89, 1), (121, 1)]);
            // Unknown and error bytes make nothing, and do not stick the prefix.
            assert_eq!(keys(&[0x55, 0x00, 0xff, 0xe0, 0x00, 0x1c]), [(28, 1)]);
        }
    );

    fn motion(buttons: u8, dx: i32, dy: i32, wheel: i32) -> Motion {
        Motion {
            buttons,
            dx,
            dy,
            wheel,
        }
    }

    crate::ktest!(
        fn ps2_mouse_packets_decode() {
            let run = |wheel, bytes: &[u8]| -> Vec<Motion> {
                let mut p = Packets::new(wheel);
                bytes.iter().filter_map(|&b| p.feed(b, 1)).collect()
            };
            assert_eq!(run(false, &[0x09, 10, 3]), [motion(1, 10, -3, 0)]);
            // Signs from the first byte; -256..255.
            assert_eq!(run(false, &[0x38, 0xf6, 0x00]), [motion(0, -10, 256, 0)]);
            // An overflowed motion is dropped, the buttons are not.
            assert_eq!(run(false, &[0x4a, 200, 200]), [motion(2, 0, 0, 0)]);
            // A stray byte that cannot start a packet is skipped.
            assert_eq!(run(false, &[0x00, 0x08, 1, 0]), [motion(0, 1, 0, 0)]);
            assert_eq!(
                run(true, &[0x08, 0, 0, 0x01, 0x0c, 0, 0, 0xff]),
                [motion(0, 0, 0, -1), motion(4, 0, 0, 1)]
            );
            // A packet cut short is dropped after a pause.
            let mut p = Packets::new(false);
            assert_eq!((p.feed(0x08, 1), p.feed(5, 2)), (None, None));
            let later = 2 + PACKET_GAP_NS + 1;
            assert_eq!(p.feed(0x08, later), None);
            assert_eq!(p.feed(7, later), None);
            assert_eq!(p.feed(0, later), Some(motion(0, 7, 0, 0)));
        }
    );

    /// Has the controller present `bytes` as a device's (commands `D2`: the keyboard's, `D3`:
    /// the mouse's), one interrupt each.
    fn inject(cmd: u8, bytes: &[u8]) {
        for &b in bytes {
            command(cmd).expect("command");
            write(b).expect("data");
            wait(|s| s & OUT_FULL == 0).expect("byte taken by the interrupt");
        }
    }

    crate::ktest!(
        fn ps2_events_through_the_controller() {
            let Some(state) = STATE.get() else {
                crate::kprint!("  no PS/2 devices, skipped\n");
                return;
            };
            let (kbd, mouse) = {
                let s = state.lock();
                (
                    s.keyboard.as_ref().map(|(id, _)| *id),
                    s.mouse.as_ref().map(|(id, p)| (*id, p.len)),
                )
            };
            let q = input::subscribe();
            let take = |device: u8, n: usize| -> Vec<(u16, u16, i32)> {
                let mut got = Vec::new();
                let mut buf = [InputEvent::default(); 16];
                while got.len() < n {
                    let k = q.read_timeout(&mut buf, Duration::from_secs(2));
                    assert!(k > 0, "no event: got {:?}", got);
                    got.extend(
                        buf[..k]
                            .iter()
                            .filter(|e| e.device == device)
                            .map(|e| (e.ev_type, e.code, e.value)),
                    );
                }
                got
            };
            let syn = (ev::EV_SYN, ev::SYN_REPORT, 0);
            if let Some(id) = kbd {
                inject(0xd2, &[0x1e, 0x9e]);
                assert_eq!(
                    take(id, 4),
                    [
                        (ev::EV_KEY, ev::KEY_A, 1),
                        syn,
                        (ev::EV_KEY, ev::KEY_A, 0),
                        syn
                    ]
                );
            }
            if let Some((id, len)) = mouse {
                // Left button down, 5 right and 3 up, then up again.
                inject(0xd3, &[0x09, 5, 3, 0][..len]);
                inject(0xd3, &[0x08, 0, 0, 0][..len]);
                assert_eq!(
                    take(id, 6),
                    [
                        (ev::EV_REL, ev::REL_X, 5),
                        (ev::EV_REL, ev::REL_Y, -3),
                        (ev::EV_KEY, ev::BTN_LEFT, 1),
                        syn,
                        (ev::EV_KEY, ev::BTN_LEFT, 0),
                        syn,
                    ]
                );
            }
            input::unsubscribe(&q);
        }
    );
}
