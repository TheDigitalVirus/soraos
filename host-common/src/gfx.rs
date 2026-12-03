//! Regras de `sora:app/surface` compartilhadas pelas duas edições (A1).
//!
//! `Surfaces` valida e guarda o último quadro de cada superfície: até
//! `MAX_SURFACES` vivas, dimensões 1..=8192, `present` exige exatamente
//! `width * height * 4` bytes e regiões de dano dentro da superfície. As
//! mensagens de erro são as mesmas nas duas edições (a conformance compara).
//!
//! Também define [`InputEvent`], a forma neutra dos eventos de `sora:app/input`.

use alloc::format;
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;

/// Limites da ABI (iguais nas duas edições; ver `docs/gui.md`).
pub const MAX_SURFACES: usize = 16;
pub const MAX_DIM: u32 = 8192;

/// Último quadro apresentado de uma superfície.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Frame {
    pub surface: u32,
    pub title: String,
    pub width: u32,
    pub height: u32,
    /// BGRA8, `width * height * 4` bytes (zeros se nunca apresentou).
    pub pixels: Vec<u8>,
    /// Quantas vezes `present` foi chamado com sucesso.
    pub presents: u32,
    pub destroyed: bool,
}

#[derive(Default)]
pub struct Surfaces {
    /// Índice = identificador − 1.
    all: Vec<Frame>,
}

impl Surfaces {
    fn live(&mut self, id: u32) -> Option<&mut Frame> {
        let f = self.all.get_mut((id as usize).checked_sub(1)?)?;
        (!f.destroyed).then_some(f)
    }

    pub fn create(&mut self, title: String, width: u32, height: u32) -> Result<u32, String> {
        if !(1..=MAX_DIM).contains(&width) || !(1..=MAX_DIM).contains(&height) {
            return Err(format!("dimensões inválidas: {width}x{height}"));
        }
        if self.all.iter().filter(|f| !f.destroyed).count() >= MAX_SURFACES {
            return Err(format!("limite de {MAX_SURFACES} superfícies"));
        }
        let id = self.all.len() as u32 + 1;
        self.all.push(Frame {
            surface: id,
            title,
            width,
            height,
            pixels: vec![0; (width * height * 4) as usize],
            presents: 0,
            destroyed: false,
        });
        Ok(id)
    }

    pub fn present(
        &mut self,
        id: u32,
        pixels: Vec<u8>,
        damage: &[(u32, u32, u32, u32)],
    ) -> Result<(), String> {
        let f = self
            .live(id)
            .ok_or_else(|| format!("superfície inválida: {id}"))?;
        let expected = (f.width as usize) * (f.height as usize) * 4;
        if pixels.len() != expected {
            return Err(format!(
                "present com {} bytes; esperado {expected} ({}x{} BGRA8)",
                pixels.len(),
                f.width,
                f.height
            ));
        }
        for &(x, y, w, h) in damage {
            let inside = x.checked_add(w).is_some_and(|r| r <= f.width)
                && y.checked_add(h).is_some_and(|b| b <= f.height);
            if !inside {
                return Err(format!(
                    "região de dano fora da superfície: {x},{y} {w}x{h}"
                ));
            }
        }
        f.pixels = pixels;
        f.presents += 1;
        Ok(())
    }

    /// Quadro atual de uma superfície viva.
    pub fn frame(&self, id: u32) -> Option<&Frame> {
        let f = self.all.get((id as usize).checked_sub(1)?)?;
        (!f.destroyed).then_some(f)
    }

    pub fn destroy(&mut self, id: u32) {
        if let Some(f) = self.live(id) {
            f.destroyed = true;
        }
    }

    pub fn into_frames(self) -> Vec<Frame> {
        self.all
    }
}

impl Frame {
    /// Imagem PPM (P6, RGB) do quadro.
    pub fn to_ppm(&self) -> Vec<u8> {
        let mut out = format!("P6\n{} {}\n255\n", self.width, self.height).into_bytes();
        for px in self.pixels.chunks_exact(4) {
            out.extend_from_slice(&[px[2], px[1], px[0]]); // BGRA → RGB
        }
        out
    }
}

/// Tipo de evento (mesma ordem do enum `event-kind` do WIT).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum EventKind {
    KeyDown = 0,
    KeyUp = 1,
    PointerMove = 2,
    PointerDown = 3,
    PointerUp = 4,
    Close = 5,
}

impl EventKind {
    pub fn from_u8(v: u8) -> Option<Self> {
        Some(match v {
            0 => Self::KeyDown,
            1 => Self::KeyUp,
            2 => Self::PointerMove,
            3 => Self::PointerDown,
            4 => Self::PointerUp,
            5 => Self::Close,
            _ => return None,
        })
    }
}

/// Evento de entrada, independente de edição.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct InputEvent {
    pub kind: EventKind,
    pub surface: u32,
    /// Tecla (uso HID) ou botão.
    pub code: u32,
    pub x: i32,
    pub y: i32,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_dimensions_and_limits() {
        let mut s = Surfaces::default();
        assert!(s.create("x".into(), 0, 10).is_err());
        assert!(s.create("x".into(), 10, MAX_DIM + 1).is_err());
        for _ in 0..MAX_SURFACES {
            s.create("x".into(), 1, 1).unwrap();
        }
        assert!(s.create("x".into(), 1, 1).is_err());
        s.destroy(1);
        assert!(s.create("x".into(), 1, 1).is_ok(), "destruir libera vaga");
    }

    #[test]
    fn present_rules() {
        let mut s = Surfaces::default();
        let id = s.create("t".into(), 2, 1).unwrap();
        assert!(s.present(id, vec![0; 7], &[]).is_err(), "tamanho errado");
        assert!(
            s.present(id, vec![0; 7], &[])
                .unwrap_err()
                .contains("present com 7 bytes")
        );
        assert!(
            s.present(id, vec![0; 8], &[(1, 0, 2, 1)]).is_err(),
            "dano fora"
        );
        assert!(s.present(99, vec![0; 8], &[]).is_err(), "id inválido");
        s.present(id, vec![1, 2, 3, 255, 4, 5, 6, 255], &[(0, 0, 2, 1)])
            .unwrap();
        let f = &s.into_frames()[0];
        assert_eq!(f.presents, 1);
        assert_eq!(
            f.to_ppm(),
            b"P6\n2 1\n255\n\x03\x02\x01\x06\x05\x04".to_vec()
        );
    }
}
