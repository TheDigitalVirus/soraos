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

// --- Superfícies emprestadas (H1, passo 4) -----------------------------------------------------

/// Pode apresentar pixels na superfície.
pub const PRESENT: u32 = 1;
/// Pode destruir a superfície (a janela do dono).
pub const DESTROY: u32 = 2;
/// Pode passar a superfície adiante pelo IPC.
pub const TRANSFER: u32 = 4;
/// Todos os direitos de superfície (o dono tem todos).
pub const SURFACE_ALL: u32 = PRESENT | DESTROY | TRANSFER;
/// Ids de superfícies emprestadas têm este bit ligado (os próprios ficam abaixo de `MAX_SURFACES`).
pub const BORROWED_BIT: u32 = 0x8000_0000;
/// Quantas superfícies emprestadas um processo pode ter.
pub const MAX_BORROWED: usize = 16;

/// Uma superfície de outro processo, com o que este pode fazer com ela.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Borrowed {
    /// Processo dono (identificador de quem implementa a edição).
    pub owner: u64,
    /// Id da superfície no dono.
    pub id: u32,
    pub width: u32,
    pub height: u32,
    pub rights: u32,
}

/// Superfícies emprestadas de um processo. `insert` devolve o id local (com [`BORROWED_BIT`]).
#[derive(Debug, Default)]
pub struct BorrowedTable {
    slots: Vec<Option<Borrowed>>,
}

fn bad_surface(id: u32) -> String {
    format!("superfície inválida: {id}")
}

impl BorrowedTable {
    pub fn insert(&mut self, b: Borrowed) -> Result<u32, String> {
        let i = match self.slots.iter().position(Option::is_none) {
            Some(i) => i,
            None if self.slots.len() < MAX_BORROWED => {
                self.slots.push(None);
                self.slots.len() - 1
            }
            None => return Err(format!("limite de {MAX_BORROWED} superfícies emprestadas")),
        };
        self.slots[i] = Some(b);
        Ok(BORROWED_BIT | (i as u32 + 1))
    }

    pub fn get(&self, id: u32) -> Option<&Borrowed> {
        if id & BORROWED_BIT == 0 {
            return None;
        }
        self.slots.get(((id & !BORROWED_BIT) as usize).checked_sub(1)?)?.as_ref()
    }

    /// Para `present`: o dono e a superfície dele, se `id` vale e tem [`PRESENT`].
    pub fn for_present(&self, id: u32) -> Result<&Borrowed, String> {
        let b = self.get(id).ok_or_else(|| bad_surface(id))?;
        if b.rights & PRESENT == 0 {
            return Err(String::from("sem o direito de apresentar"));
        }
        Ok(b)
    }

    /// Para `send-surface`: exige [`TRANSFER`]; devolve a superfície com `b.rights & mask`.
    pub fn export(&self, id: u32, mask: u32) -> Result<Borrowed, String> {
        let b = *self.get(id).ok_or_else(|| bad_surface(id))?;
        narrow(b, mask, true)
    }

    /// O dono `owner` acabou: nenhum id emprestado dele vale mais (o identificador do processo
    /// pode ser reaproveitado por outro).
    pub fn revoke_owner(&mut self, owner: u64) {
        for s in &mut self.slots {
            if s.is_some_and(|b| b.owner == owner) {
                *s = None;
            }
        }
    }

    /// `destroy`: com [`DESTROY`] devolve a superfície do dono para ser destruída; sem o direito
    /// ela só é solta daqui (`Ok(None)`). Em ambos os casos o id local deixa de valer.
    pub fn release(&mut self, id: u32) -> Option<Option<Borrowed>> {
        let i = ((id & !BORROWED_BIT) as usize).checked_sub(1)?;
        if id & BORROWED_BIT == 0 {
            return None;
        }
        let b = self.slots.get_mut(i)?.take()?;
        Some((b.rights & DESTROY != 0).then_some(b))
    }
}

/// Reduz os direitos de `b` a `b.rights & mask`; com `need_transfer`, exige [`TRANSFER`] antes.
pub fn narrow(b: Borrowed, mask: u32, need_transfer: bool) -> Result<Borrowed, String> {
    if need_transfer && b.rights & TRANSFER == 0 {
        return Err(String::from("sem o direito de transferir"));
    }
    let rights = b.rights & mask & SURFACE_ALL;
    if rights == 0 {
        return Err(String::from("direitos inválidos"));
    }
    Ok(Borrowed { rights, ..b })
}

/// Confere o tamanho de um quadro para uma superfície emprestada (mesma mensagem de `present`).
pub fn check_frame(b: &Borrowed, len: usize) -> Result<(), String> {
    let expected = (b.width as usize) * (b.height as usize) * 4;
    if len != expected {
        return Err(format!(
            "present com {len} bytes; esperado {expected} ({}x{} BGRA8)",
            b.width, b.height
        ));
    }
    Ok(())
}

#[cfg(test)]
mod borrowed_tests {
    use super::*;

    fn b(rights: u32) -> Borrowed {
        Borrowed {
            owner: 7,
            id: 1,
            width: 2,
            height: 2,
            rights,
        }
    }

    #[test]
    fn rights_only_narrow_and_release_follows_destroy() {
        let mut t = BorrowedTable::default();
        let id = t.insert(b(PRESENT | TRANSFER)).unwrap();
        assert!(id & BORROWED_BIT != 0);
        assert!(t.for_present(id).is_ok());
        assert_eq!(t.for_present(5), Err("superfície inválida: 5".into()));
        // Transfer só diminui.
        assert_eq!(t.export(id, SURFACE_ALL).unwrap().rights, PRESENT | TRANSFER);
        assert_eq!(t.export(id, PRESENT).unwrap().rights, PRESENT);
        assert_eq!(t.export(id, DESTROY), Err("direitos inválidos".into()));
        let no_tr = t.insert(b(PRESENT)).unwrap();
        assert_eq!(t.export(no_tr, PRESENT), Err("sem o direito de transferir".into()));
        let no_pr = t.insert(b(DESTROY)).unwrap();
        assert_eq!(t.for_present(no_pr), Err("sem o direito de apresentar".into()));
        // Sem `destroy`, soltar não destrói a do dono; com, devolve para destruir.
        assert_eq!(t.release(no_tr), Some(None));
        assert_eq!(t.release(no_tr), None, "id morto");
        assert_eq!(t.release(no_pr).unwrap().map(|b| b.id), Some(1));
        t.revoke_owner(7);
        assert!(t.get(id).is_none(), "dono acabou: o id não vale");
        assert!(check_frame(&b(1), 16).is_ok());
        assert!(check_frame(&b(1), 15).is_err());
    }
}
