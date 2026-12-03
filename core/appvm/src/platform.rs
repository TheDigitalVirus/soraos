//! O que o runtime precisa do host: `sora:app/surface`, `sora:app/input` e o
//! subconjunto WASI (A1c: argumentos/ambiente, relógios, aleatório).
//!
//! - [`Headless`]: superfícies em memória (regras de `host_common::gfx`) e fila
//!   de eventos — usado nos testes do host.
//! - [`NoPlatform`]: sem gráficos (ex.: conformance A0 em ring 0 no kernel).
//! - No processo de ring 3, `core/appvm-user` implementa via syscalls.

use alloc::collections::VecDeque;
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;

use sora_host_common::gfx::{Frame, InputEvent, Surfaces};
use sora_host_common::wasi::EDITION_VAR;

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

    /// Argumentos do app **depois** do nome (o runtime põe o nome na frente).
    fn args(&mut self) -> Vec<String>;
    /// Ambiente (`wasi:cli/environment.get-environment`). Deve conter
    /// `SORA_EDITION`.
    fn env(&mut self) -> Vec<(String, String)>;
    /// Relógio monotônico em nanossegundos (origem arbitrária).
    fn monotonic_ns(&mut self) -> u64;
    /// Resolução do relógio monotônico, em nanossegundos.
    fn monotonic_resolution_ns(&mut self) -> u64;
    /// Relógio de parede: (segundos, nanossegundos) desde 1970-01-01 UTC.
    fn wall_clock(&mut self) -> (u64, u32);
    /// Preenche `buf` com bytes aleatórios criptograficamente seguros.
    fn random(&mut self, buf: &mut [u8]) -> Result<(), String>;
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
    fn args(&mut self) -> Vec<String> {
        Vec::new()
    }
    fn env(&mut self) -> Vec<(String, String)> {
        vec![(EDITION_VAR.into(), "core".into())]
    }
    fn monotonic_ns(&mut self) -> u64 {
        0
    }
    fn monotonic_resolution_ns(&mut self) -> u64 {
        1
    }
    fn wall_clock(&mut self) -> (u64, u32) {
        (0, 0)
    }
    fn random(&mut self, _: &mut [u8]) -> Result<(), String> {
        Err("este host não tem fonte de aleatoriedade".into())
    }
}

/// Superfícies em memória, eventos pré-carregados e relógios/aleatório
/// determinísticos (testes do host).
pub struct Headless {
    pub surfaces: Surfaces,
    pub events: VecDeque<InputEvent>,
    pub args: Vec<String>,
    pub env: Vec<(String, String)>,
    /// Relógio monotônico simulado: avança 1 ms a cada leitura.
    pub clock_ns: u64,
    /// Relógio de parede fixo (padrão: 2026-01-01 00:00:00 UTC).
    pub wall: (u64, u32),
    rng: u64,
}

impl Default for Headless {
    fn default() -> Self {
        Self {
            surfaces: Surfaces::default(),
            events: VecDeque::new(),
            args: Vec::new(),
            env: vec![(EDITION_VAR.into(), "core".into())],
            clock_ns: 0,
            wall: (1_767_225_600, 0),
            rng: 0x5EED_5014_0505,
        }
    }
}

impl Headless {
    pub fn with_events(events: impl IntoIterator<Item = InputEvent>) -> Self {
        Self {
            events: events.into_iter().collect(),
            ..Self::default()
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
    fn args(&mut self) -> Vec<String> {
        self.args.clone()
    }
    fn env(&mut self) -> Vec<(String, String)> {
        self.env.clone()
    }
    fn monotonic_ns(&mut self) -> u64 {
        self.clock_ns += 1_000_000;
        self.clock_ns
    }
    fn monotonic_resolution_ns(&mut self) -> u64 {
        1_000_000
    }
    fn wall_clock(&mut self) -> (u64, u32) {
        self.wall
    }
    /// splitmix64 — determinístico, **não** seguro (só para testes).
    fn random(&mut self, buf: &mut [u8]) -> Result<(), String> {
        for chunk in buf.chunks_mut(8) {
            self.rng = self.rng.wrapping_add(0x9E37_79B9_7F4A_7C15);
            let mut z = self.rng;
            z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
            z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
            z ^= z >> 31;
            chunk.copy_from_slice(&z.to_le_bytes()[..chunk.len()]);
        }
        Ok(())
    }
}
