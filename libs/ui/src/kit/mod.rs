//! `sora-ui` — toolkit de interface do SORAOS.
//!
//! Tudo é desenho por software num buffer BGRA8 (o formato de `sora:app/surface`):
//! - [`Canvas`]: retângulos, cantos arredondados com serrilhado suave, círculos, bordas, sombras,
//!   degradês e mistura com transparência (recorte por retângulo);
//! - [`Fonts`]: texto suave (Inter, embutida, subconjunto Latin) com cache de glifos;
//! - [`Icon`]: ícones vetoriais de traço (grade 24x24), rasterizados no tamanho pedido;
//! - [`Theme`]: identidade visual (paletas "azul-noite" e "alvorada", raios, espaçamentos e escala de texto).
//!
//! Não depende do SDK nem do host: roda nos apps WASM e nos testes nativos (`cargo run --example
//! preview` gera PNGs para conferir o visual).

#![allow(missing_docs)]

mod canvas;
mod icons;
pub mod shell;
mod text;
mod theme;

pub use canvas::{Canvas, Color, Rect};
pub use icons::Icon;
pub use text::{Align, Fonts, Weight};
pub use theme::{Theme, radius, space, type_scale};
