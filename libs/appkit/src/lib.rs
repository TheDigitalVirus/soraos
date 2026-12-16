//! `sora-appkit` — apps de área de trabalho do SORAOS (lógica + desenho), sem depender da ABI.
//!
//! Cada app é um tipo que implementa [`Window`]; o app WASM (em `apps/<nome>`) só traduz os
//! eventos da ABI para [`Input`], entrega um [`Host`] feito sobre o SDK e apresenta o buffer. Por
//! isso tudo aqui roda e é testado no host (`cargo test`, e `cargo run --example preview` gera PNGs).

pub mod calc;
pub mod clock;
pub mod editor;
pub mod files;
pub mod gradient;
pub mod host;
pub mod image;
pub mod installer;
pub mod monitor;
pub mod notes;
pub mod photos;
pub mod settings;
pub mod terminal;
pub mod input;
pub mod widgets;

pub use host::Host;
pub use input::{Input, InputState};
pub use sora_ui::kit::{Canvas, Color, Fonts, Rect, Theme};

/// O que fazer depois de um evento.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Flow {
    /// Nada mudou na tela.
    Idle,
    /// Redesenhar.
    Redraw,
    /// Fechar o app.
    Quit,
}

/// Uma janela de app.
pub trait Window {
    /// Título da janela (nome do app).
    fn title(&self) -> String;
    /// Tamanho do conteúdo, em pixels.
    fn size(&self) -> (u32, u32);
    /// Se o app muda sozinho (relógio, gráficos), de quantos em quantos ms redesenhar.
    fn tick_ms(&self) -> Option<u32> {
        None
    }
    /// Chamado uma vez antes do primeiro quadro.
    fn start(&mut self, _host: &mut dyn Host) {}
    /// A janela passou a ter `width`×`height` de conteúdo: refaça o layout. Só é chamado em apps
    /// que o kernel lista como redimensionáveis (hoje o terminal); o redesenho vem em seguida.
    fn resize(&mut self, _width: u32, _height: u32) {}
    fn event(&mut self, ev: Input, host: &mut dyn Host) -> Flow;
    /// Passou o tempo de `tick_ms` sem eventos.
    fn tick(&mut self, _host: &mut dyn Host) -> Flow {
        Flow::Idle
    }
    fn draw(&mut self, cv: &mut Canvas, fonts: &mut Fonts, theme: &Theme, host: &dyn Host);
}
