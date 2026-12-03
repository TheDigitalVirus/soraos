//! O que o runtime precisa do host para `sora:app/surface` e `sora:app/input`.
//!
//! - [`Headless`]: superfícies em memória (regras de `host_common::gfx`) e fila
//!   de eventos — usado nos testes do host.
//! - [`NoPlatform`]: sem gráficos (ex.: conformance A0 em ring 0 no kernel).
//! - No processo de ring 3, `core/appvm-user` implementa via syscalls.

use alloc::collections::VecDeque;
use alloc::string::String;
use alloc::vec::Vec;

use sora_host_common::gfx::{Frame, InputEvent, Surfaces};

pub trait Platform {
    fn create(&mut self, title: &str, width: u32, height: u32) -> Result<u32, String>;
    /// `damage`: (x, y, largura, altura).
    fn present(
        &mut self,
        id: u32,
        pixels: Vec<u8>,
        damage: &[(u32, u32, u32, u32)],
    ) -> Result<(), String>;
    fn destroy(&mut self, id: u32);
    fn poll(&mut self) -> Option<InputEvent>;
}

/// Host sem gráficos nem entrada.
pub struct NoPlatform;

impl Platform for NoPlatform {
    fn create(&mut self, _: &str, _: u32, _: u32) -> Result<u32, String> {
        Err("este host não tem gráficos".into())
    }
    fn present(&mut self, _: u32, _: Vec<u8>, _: &[(u32, u32, u32, u32)]) -> Result<(), String> {
        Err("este host não tem gráficos".into())
    }
    fn destroy(&mut self, _: u32) {}
    fn poll(&mut self) -> Option<InputEvent> {
        None
    }
}

/// Superfícies em memória e eventos pré-carregados.
#[derive(Default)]
pub struct Headless {
    pub surfaces: Surfaces,
    pub events: VecDeque<InputEvent>,
}

impl Headless {
    pub fn with_events(events: impl IntoIterator<Item = InputEvent>) -> Self {
        Self {
            surfaces: Surfaces::default(),
            events: events.into_iter().collect(),
        }
    }

    pub fn into_frames(self) -> Vec<Frame> {
        self.surfaces.into_frames()
    }
}

impl Platform for Headless {
    fn create(&mut self, title: &str, width: u32, height: u32) -> Result<u32, String> {
        self.surfaces.create(title.into(), width, height)
    }
    fn present(
        &mut self,
        id: u32,
        pixels: Vec<u8>,
        damage: &[(u32, u32, u32, u32)],
    ) -> Result<(), String> {
        self.surfaces.present(id, pixels, damage)
    }
    fn destroy(&mut self, id: u32) {
        self.surfaces.destroy(id);
    }
    fn poll(&mut self) -> Option<InputEvent> {
        self.events.pop_front()
    }
}
