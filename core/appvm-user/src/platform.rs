//! `Platform` do runtime em ring 3: gráficos e entrada pelas syscalls do kernel.
//! O kernel aplica as mesmas regras (`host_common::gfx`) e as capabilities.

use alloc::string::String;
use alloc::vec::Vec;

use sora_appvm::Platform;
use sora_host_common::gfx::{EventKind, InputEvent};

use crate::sys;

pub struct Syscalls;

impl Platform for Syscalls {
    fn create(&mut self, title: &str, width: u32, height: u32) -> Result<u32, String> {
        sys::gfx_create(title, width, height)
    }

    fn present(
        &mut self,
        id: u32,
        pixels: Vec<u8>,
        damage: &[(u32, u32, u32, u32)],
    ) -> Result<(), String> {
        let mut raw = Vec::with_capacity(damage.len() * 16);
        for &(x, y, w, h) in damage {
            for v in [x, y, w, h] {
                raw.extend_from_slice(&v.to_le_bytes());
            }
        }
        sys::gfx_present(id, &pixels, &raw)
    }

    fn destroy(&mut self, id: u32) {
        sys::gfx_destroy(id);
    }

    fn poll(&mut self) -> Option<InputEvent> {
        let ev = sys::input_poll()?;
        let u = |i: usize| u32::from_le_bytes([ev[i], ev[i + 1], ev[i + 2], ev[i + 3]]);
        Some(InputEvent {
            kind: EventKind::from_u8(u(0) as u8)?,
            surface: u(4),
            code: u(8),
            x: u(12) as i32,
            y: u(16) as i32,
        })
    }
}
