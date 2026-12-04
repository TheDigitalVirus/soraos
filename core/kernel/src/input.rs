//! Entrada do Core (C6): teclado PS/2 e virtio-input → eventos `sora:app/input`.
//!
//! - Códigos de tecla são **usos HID** (página de teclado), iguais nas duas
//!   edições. PS/2 vem em scancode set 1; virtio-input em códigos evdev (que,
//!   para as teclas comuns, coincidem com o set 1).
//! - A tarefa `inputd` drena as duas fontes a cada tick e entrega o evento ao
//!   processo dono da janela em foco (`gui::focused`).
//! - Se a janela em foco é um **terminal** (A2a), as teclas viram caracteres
//!   (layout US, com shift) e vão para a linha em edição do processo.

use core::sync::atomic::{AtomicBool, Ordering};

use sora_host_common::gfx::{EventKind, InputEvent};
use sora_host_common::keys;

use sora_host_common::keys::Key;

use crate::drivers::{ps2, virtio};
use crate::{gui, process, sched};

const EV_KEY: u16 = 1;

/// Scancode set 1 / evdev (teclas sem prefixo) → uso HID.
fn hid_from_set1(code: u8) -> Option<u32> {
    const LETTERS: [(u8, u32); 26] = [
        (0x1E, 0x04),
        (0x30, 0x05),
        (0x2E, 0x06),
        (0x20, 0x07),
        (0x12, 0x08),
        (0x21, 0x09),
        (0x22, 0x0A),
        (0x23, 0x0B),
        (0x17, 0x0C),
        (0x24, 0x0D),
        (0x25, 0x0E),
        (0x26, 0x0F),
        (0x32, 0x10),
        (0x31, 0x11),
        (0x18, 0x12),
        (0x19, 0x13),
        (0x10, 0x14),
        (0x13, 0x15),
        (0x1F, 0x16),
        (0x14, 0x17),
        (0x16, 0x18),
        (0x2F, 0x19),
        (0x11, 0x1A),
        (0x2D, 0x1B),
        (0x15, 0x1C),
        (0x2C, 0x1D),
    ];
    Some(match code {
        0x02..=0x0A => 0x1E + (code - 0x02) as u32, // 1..9
        0x0B => 0x27,                               // 0
        0x1C => 0x28,                               // Enter
        0x01 => 0x29,                               // Esc
        0x0E => 0x2A,                               // Backspace
        0x0F => 0x2B,                               // Tab
        0x39 => 0x2C,                               // Espaço
        0x2A => keys::LEFT_SHIFT,
        0x1D => keys::LEFT_CTRL,
        0x36 => keys::RIGHT_SHIFT,
        0x0C => 0x2D, // - _
        0x0D => 0x2E, // = +
        0x1A => 0x2F, // [ {
        0x1B => 0x30, // ] }
        0x2B => 0x31, // \ |
        0x27 => 0x33, // ; :
        0x28 => 0x34, // ' "
        0x29 => 0x35, // ` ~
        0x33 => 0x36, // , <
        0x34 => 0x37, // . >
        0x35 => 0x38, // / ?
        _ => return LETTERS.iter().find(|(s, _)| *s == code).map(|(_, h)| *h),
    })
}

/// Teclas com prefixo 0xE0 no set 1.
fn hid_from_set1_extended(code: u8) -> Option<u32> {
    Some(match code {
        0x48 => keys::UP,
        0x50 => keys::DOWN,
        0x4B => keys::LEFT,
        0x4D => keys::RIGHT,
        0x47 => keys::HOME,
        0x4F => keys::END,
        0x49 => keys::PAGE_UP,
        0x51 => keys::PAGE_DOWN,
        0x53 => keys::DELETE,
        0x1D => keys::RIGHT_CTRL,
        0x1C => keys::ENTER, // Enter do teclado numérico
        _ => return None,
    })
}

/// Código evdev (virtio-input) → uso HID.
pub fn hid_from_evdev(code: u16) -> Option<u32> {
    match code {
        103 => Some(keys::UP),
        108 => Some(keys::DOWN),
        105 => Some(keys::LEFT),
        106 => Some(keys::RIGHT),
        102 => Some(keys::HOME),
        107 => Some(keys::END),
        104 => Some(keys::PAGE_UP),
        109 => Some(keys::PAGE_DOWN),
        111 => Some(keys::DELETE),
        97 => Some(keys::RIGHT_CTRL),
        96 => Some(keys::ENTER),
        c if c < 0x80 => hid_from_set1(c as u8),
        _ => None,
    }
}

/// Decodificador do scancode set 1 (guarda o prefixo 0xE0 entre bytes).
#[derive(Default)]
pub struct Set1 {
    extended: bool,
}

impl Set1 {
    pub fn feed(&mut self, byte: u8) -> Option<(EventKind, u32)> {
        if byte == 0xE0 {
            self.extended = true;
            return None;
        }
        let extended = core::mem::take(&mut self.extended);
        let kind = if byte & 0x80 != 0 {
            EventKind::KeyUp
        } else {
            EventKind::KeyDown
        };
        let code = byte & 0x7F;
        let hid = if extended {
            hid_from_set1_extended(code)
        } else {
            hid_from_set1(code)
        }?;
        Some((kind, hid))
    }
}

/// Shift / Ctrl pressionados (qualquer lado).
static SHIFT: AtomicBool = AtomicBool::new(false);
static CTRL: AtomicBool = AtomicBool::new(false);

/// Tecla de terminal correspondente (só em `key-down`).
pub fn term_key(hid: u32, shift: bool, ctrl: bool) -> Option<Key> {
    keys::from_hid(hid, shift, ctrl)
}

/// Entrega um evento de tecla ao processo em foco. Retorna se havia foco.
pub fn route_key(kind: EventKind, hid: u32) -> bool {
    if hid == keys::LEFT_SHIFT || hid == keys::RIGHT_SHIFT {
        SHIFT.store(kind == EventKind::KeyDown, Ordering::Relaxed);
    }
    if hid == keys::LEFT_CTRL || hid == keys::RIGHT_CTRL {
        CTRL.store(kind == EventKind::KeyDown, Ordering::Relaxed);
    }
    let Some((owner, surface)) = gui::focused() else {
        return false;
    };
    if surface == gui::TERM_ID {
        if kind == EventKind::KeyDown
            && let Some(k) = term_key(
                hid,
                SHIFT.load(Ordering::Relaxed),
                CTRL.load(Ordering::Relaxed),
            )
        {
            process::term_key(owner, k);
        }
        return true;
    }
    process::push_event(
        owner,
        InputEvent {
            kind,
            surface,
            code: hid,
            x: 0,
            y: 0,
        },
    )
}

fn inputd() {
    let mut set1 = Set1::default();
    loop {
        while let Some(byte) = ps2::read_scancode() {
            if let Some((kind, hid)) = set1.feed(byte) {
                route_key(kind, hid);
            }
        }
        // virtio-input em polling (a IRQ só desarma a linha compartilhada).
        let mut pending = alloc::vec::Vec::new();
        for dev in virtio::INPUT.lock().iter_mut() {
            while let Some(ev) = dev.pop_pending_event() {
                pending.push(ev);
            }
        }
        for ev in pending {
            if ev.event_type == EV_KEY
                && let Some(hid) = hid_from_evdev(ev.code)
            {
                let kind = if ev.value == 0 {
                    EventKind::KeyUp
                } else {
                    EventKind::KeyDown
                };
                route_key(kind, hid);
            }
        }
        sched::sleep_ticks(1);
    }
}

pub fn init() -> Result<(), &'static str> {
    sched::spawn("inputd", inputd).map(|_| ())
}
