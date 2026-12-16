//! Regras de `sora:app/surface` compartilhadas pelas duas edições (A1).
//!
//! `Surfaces` valida e guarda o último quadro de cada superfície: até
//! `MAX_SURFACES` vivas, dimensões 1..=8192, `present` exige exatamente
//! `width * height * 4` bytes e regiões de dano dentro da superfície. As
//! mensagens de erro são as mesmas nas duas edições (a conformance compara).
//!
//! Também define [`InputEvent`], a forma neutra dos eventos de `sora:app/input`.

use alloc::boxed::Box;
use alloc::collections::{BTreeMap, VecDeque};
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

    /// Muda o tamanho de uma superfície viva (`MAX_DIM` no máximo). O conteúdo anterior é
    /// descartado: o app precisa apresentar um quadro novo do tamanho novo.
    pub fn resize(&mut self, id: u32, width: u32, height: u32) -> Result<(), String> {
        if !(1..=MAX_DIM).contains(&width) || !(1..=MAX_DIM).contains(&height) {
            return Err(format!("dimensões inválidas: {width}x{height}"));
        }
        let f = self.live(id).ok_or_else(|| format!("superfície inválida: {id}"))?;
        f.width = width;
        f.height = height;
        f.pixels = vec![0; (width * height * 4) as usize];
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

    /// Registra o último quadro de um swapchain mapeado (o app escreveu direto na memória
    /// compartilhada, então o runtime não tem a cópia): `presents` quadros apresentados.
    pub fn note_mapped(&mut self, id: u32, pixels: Vec<u8>, presents: u32) {
        if let Some(f) = (id as usize).checked_sub(1).and_then(|i| self.all.get_mut(i))
            && pixels.len() == f.pixels.len()
        {
            f.pixels = pixels;
            f.presents = presents;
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

/// Limites do swapchain (ADR-024).
pub const MIN_BUFFERS: u32 = 2;
pub const MAX_BUFFERS: u32 = 4;
/// Memória máxima de buffers de um app (todos os swapchains).
pub const MAX_SWAP_BYTES: usize = 96 * 1024 * 1024;
/// Fences vivos por app.
pub const MAX_FENCES: usize = 64;

/// Região de dano: (x, y, largura, altura).
pub type Damage = (u32, u32, u32, u32);

/// Quadro pronto para o compositor: (superfície, pixels, dano).
pub type Ready = (u32, Vec<u8>, Vec<Damage>);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum BufState {
    /// Livre para `acquire-next`.
    Free,
    /// Com o app, que escreve com `write-buffer`.
    Acquired,
    /// Entregue com `commit`, esperando o fence de acquire (ou a vez na fila).
    Queued,
    /// Último buffer apresentado ao compositor (ainda em exibição).
    Front,
}

struct Pending {
    buffer: u32,
    /// Fence de acquire (`None` = pronto na hora).
    fence: Option<u32>,
    damage: Vec<Damage>,
}

/// Memória de um buffer fornecida pela plataforma (Core: páginas compartilhadas com o
/// compositor, mapeadas no app). O app escreve direto nela; nada é copiado ao apresentar.
pub trait BufMem: Send {
    fn len(&self) -> usize;
    fn write(&mut self, offset: usize, data: &[u8]);
}

enum Store {
    Own(Vec<u8>),
    Ext(Box<dyn BufMem>),
}

impl Store {
    fn len(&self) -> usize {
        match self {
            Store::Own(v) => v.len(),
            Store::Ext(m) => m.len(),
        }
    }
}

struct Chain {
    width: u32,
    height: u32,
    bufs: Vec<(BufState, Store)>,
    /// Memória da plataforma: o `Ready` não carrega pixels (`Swapchains::pump_external`) e o
    /// release é explícito (`Swapchains::release`).
    external: bool,
    /// Buffer em exibição (o último apresentado) e se o compositor já terminou de ler cada um.
    front: Option<u32>,
    done: Vec<bool>,
    /// Commits em ordem de chegada; só o primeiro pode ser apresentado.
    queue: VecDeque<Pending>,
    /// Buffers liberados que o app ainda não leu com `poll-release`.
    released: VecDeque<u32>,
}

/// Swapchains por superfície (ADR-024): buffers múltiplos com `acquire-next` /
/// `write-buffer` / `commit`, mais **fences** de acquire e o **release**.
///
/// - `commit` coloca o buffer na fila. Ele só chega ao compositor quando o fence
///   de acquire (se houver) foi sinalizado — o app sinaliza ao terminar de
///   escrever (hoje fence de CPU; um dia, de GPU) — e depois dos commits
///   anteriores da mesma superfície.
/// - Ao apresentar um buffer, o que estava em exibição é liberado (release):
///   volta a ficar livre e entra na fila de `poll-release`.
/// - Fence destruído sem sinalizar = quadro perdido: é descartado e o buffer
///   volta a ficar livre, sem travar a fila.
///
/// O host chama [`Swapchains::pump`] depois de cada operação e repassa os
/// quadros prontos ao `present` da plataforma.
#[derive(Default)]
pub struct Swapchains {
    dims: BTreeMap<u32, (u32, u32)>,
    chains: BTreeMap<u32, Chain>,
    /// Fences vivos: `true` = sinalizado.
    fences: BTreeMap<u32, bool>,
    next_fence: u32,
}

impl Swapchains {
    /// Registra o tamanho de uma superfície recém-criada.
    pub fn note(&mut self, id: u32, width: u32, height: u32) {
        self.dims.insert(id, (width, height));
    }

    /// A superfície mudou de tamanho: o swapchain antigo (buffers do tamanho velho) deixa de valer
    /// e o app cria outro se quiser.
    pub fn resized(&mut self, id: u32, width: u32, height: u32) {
        self.dims.insert(id, (width, height));
        self.chains.remove(&id);
    }

    /// Esquece a superfície (e o swapchain) ao destruí-la.
    pub fn forget(&mut self, id: u32) {
        self.dims.remove(&id);
        self.chains.remove(&id);
    }

    fn chain(&mut self, id: u32) -> Result<&mut Chain, String> {
        self.chains
            .get_mut(&id)
            .ok_or_else(|| format!("superfície sem swapchain: {id}"))
    }

    pub fn create(&mut self, id: u32, count: u32) -> Result<(), String> {
        let &(width, height) = self
            .dims
            .get(&id)
            .ok_or_else(|| format!("superfície inválida: {id}"))?;
        if self.chains.contains_key(&id) {
            return Err(format!("a superfície {id} já tem swapchain"));
        }
        if !(MIN_BUFFERS..=MAX_BUFFERS).contains(&count) {
            return Err(format!(
                "swapchain com {count} buffers; use {MIN_BUFFERS}..={MAX_BUFFERS}"
            ));
        }
        let each = (width as usize) * (height as usize) * 4;
        let used: usize = self
            .chains
            .values()
            .map(|c| c.bufs.len() * c.bufs[0].1.len())
            .sum();
        if used + each * count as usize > MAX_SWAP_BYTES {
            return Err(format!("swapchains passam de {} MiB", MAX_SWAP_BYTES >> 20));
        }
        self.chains.insert(
            id,
            Chain {
                width,
                height,
                bufs: (0..count).map(|_| (BufState::Free, Store::Own(vec![0; each]))).collect(),
                external: false,
                front: None,
                done: vec![false; count as usize],
                queue: VecDeque::new(),
                released: VecDeque::new(),
            },
        );
        Ok(())
    }

    /// Bytes de um buffer da superfície (`largura * altura * 4`).
    pub fn buffer_bytes(&self, id: u32) -> Option<usize> {
        self.dims.get(&id).map(|&(w, h)| w as usize * h as usize * 4)
    }

    /// Como [`Self::create`], com a memória dos buffers fornecida pela plataforma.
    pub fn create_external(&mut self, id: u32, mems: Vec<Box<dyn BufMem>>) -> Result<(), String> {
        let count = mems.len() as u32;
        self.create(id, count)?;
        let c = self.chain(id)?;
        let each = c.width as usize * c.height as usize * 4;
        if mems.iter().any(|m| m.len() != each) {
            self.chains.remove(&id);
            return Err("memória de buffer com tamanho errado".into());
        }
        let c = self.chain(id)?;
        c.external = true;
        for (b, m) in c.bufs.iter_mut().zip(mems) {
            b.1 = Store::Ext(m);
        }
        Ok(())
    }

    /// A superfície já tem swapchain (de qualquer tipo)?
    pub fn has_chain(&self, id: u32) -> bool {
        self.chains.contains_key(&id)
    }

    /// A superfície tem swapchain com memória da plataforma?
    pub fn is_external(&self, id: u32) -> bool {
        self.chains.get(&id).is_some_and(|c| c.external)
    }

    /// A plataforma avisa que o compositor terminou de ler o buffer. Ele só volta a ficar livre
    /// quando também deixou de ser o quadro em exibição.
    pub fn release(&mut self, id: u32, buffer: u32) {
        let Some(c) = self.chains.get_mut(&id) else { return };
        let i = buffer as usize;
        if i >= c.bufs.len() || !c.external {
            return;
        }
        c.done[i] = true;
        if c.bufs[i].0 == BufState::Front && c.front != Some(buffer) {
            c.bufs[i].0 = BufState::Free;
            c.released.push_back(buffer);
        }
    }

    /// Primeiro buffer livre (passa a `Acquired`), ou `None` se todos estão em uso.
    pub fn acquire_next(&mut self, id: u32) -> Result<Option<u32>, String> {
        let c = self.chain(id)?;
        let Some(i) = c.bufs.iter().position(|b| b.0 == BufState::Free) else {
            return Ok(None);
        };
        c.bufs[i].0 = BufState::Acquired;
        c.released.retain(|&r| r != i as u32);
        Ok(Some(i as u32))
    }

    /// Próximo buffer liberado (release) que o app ainda não viu, se ainda livre.
    pub fn poll_release(&mut self, id: u32) -> Result<Option<u32>, String> {
        let c = self.chain(id)?;
        while let Some(b) = c.released.pop_front() {
            if c.bufs[b as usize].0 == BufState::Free {
                return Ok(Some(b));
            }
        }
        Ok(None)
    }

    /// Escreve `data` no buffer adquirido, a partir do byte `offset`.
    pub fn write(&mut self, id: u32, buffer: u32, offset: u32, data: &[u8]) -> Result<(), String> {
        let c = self.chain(id)?;
        let b = c
            .bufs
            .get_mut(buffer as usize)
            .ok_or_else(|| format!("buffer inválido: {buffer}"))?;
        if b.0 != BufState::Acquired {
            return Err(format!("buffer {buffer} não foi adquirido"));
        }
        let end = (offset as usize).checked_add(data.len());
        if end.is_none_or(|e| e > b.1.len()) {
            return Err(format!(
                "escrita fora do buffer: {offset}+{} > {}",
                data.len(),
                b.1.len()
            ));
        }
        match &mut b.1 {
            Store::Own(v) => v[offset as usize..offset as usize + data.len()].copy_from_slice(data),
            Store::Ext(m) => m.write(offset as usize, data),
        }
        Ok(())
    }

    /// Entrega o buffer à fila (valida o dano e o fence). Use [`Self::pump`] depois.
    pub fn commit(
        &mut self,
        id: u32,
        buffer: u32,
        damage: &[Damage],
        fence: Option<u32>,
    ) -> Result<(), String> {
        if let Some(f) = fence
            && !self.fences.contains_key(&f)
        {
            return Err(format!("fence inválido: {f}"));
        }
        let c = self.chain(id)?;
        match c.bufs.get(buffer as usize) {
            None => return Err(format!("buffer inválido: {buffer}")),
            Some(b) if b.0 != BufState::Acquired => {
                return Err(format!("buffer {buffer} não foi adquirido"));
            }
            Some(_) => {}
        }
        for &(x, y, w, h) in damage {
            let inside = x.checked_add(w).is_some_and(|r| r <= c.width)
                && y.checked_add(h).is_some_and(|b| b <= c.height);
            if !inside {
                return Err(format!(
                    "região de dano fora da superfície: {x},{y} {w}x{h}"
                ));
            }
        }
        c.bufs[buffer as usize].0 = BufState::Queued;
        c.queue.push_back(Pending {
            buffer,
            fence,
            damage: damage.to_vec(),
        });
        Ok(())
    }

    pub fn create_fence(&mut self) -> Result<u32, String> {
        if self.fences.len() >= MAX_FENCES {
            return Err(format!("limite de {MAX_FENCES} fences"));
        }
        self.next_fence += 1;
        self.fences.insert(self.next_fence, false);
        Ok(self.next_fence)
    }

    pub fn signal_fence(&mut self, fence: u32) -> Result<(), String> {
        *self
            .fences
            .get_mut(&fence)
            .ok_or_else(|| format!("fence inválido: {fence}"))? = true;
        Ok(())
    }

    pub fn fence_signaled(&self, fence: u32) -> Result<bool, String> {
        self.fences
            .get(&fence)
            .copied()
            .ok_or_else(|| format!("fence inválido: {fence}"))
    }

    /// Destrói o fence; commits que ainda o esperam viram quadros perdidos.
    pub fn destroy_fence(&mut self, fence: u32) {
        self.fences.remove(&fence);
    }

    /// Apresenta o que estiver pronto (em ordem, por superfície) e devolve os
    /// quadros para o `present` da plataforma.
    pub fn pump(&mut self) -> Vec<Ready> {
        let mut out = Vec::new();
        for (&sid, c) in self.chains.iter_mut().filter(|(_, c)| !c.external) {
            while let Some(p) = c.queue.front() {
                let lost = p.fence.is_some_and(|f| !self.fences.contains_key(&f));
                let ready = p.fence.is_none_or(|f| self.fences.get(&f) == Some(&true));
                if !lost && !ready {
                    break;
                }
                let p = c.queue.pop_front().expect("frente da fila");
                if lost {
                    c.bufs[p.buffer as usize].0 = BufState::Free;
                    c.released.push_back(p.buffer);
                    continue;
                }
                for (i, b) in c.bufs.iter_mut().enumerate() {
                    if b.0 == BufState::Front {
                        b.0 = BufState::Free;
                        c.released.push_back(i as u32);
                    }
                }
                c.bufs[p.buffer as usize].0 = BufState::Front;
                if let Store::Own(v) = &c.bufs[p.buffer as usize].1 {
                    out.push((sid, v.clone(), p.damage));
                }
            }
        }
        out
    }

    /// Como [`Self::pump`] para swapchains com memória da plataforma: devolve `(superfície,
    /// buffer, dano)` dos quadros prontos. O buffer apresentado fica com o compositor até
    /// [`Self::release`]; o que estava em exibição só é liberado quando também foi lido.
    pub fn pump_external(&mut self) -> Vec<(u32, u32, Vec<Damage>)> {
        let mut out = Vec::new();
        for (&sid, c) in self.chains.iter_mut().filter(|(_, c)| c.external) {
            while let Some(p) = c.queue.front() {
                let lost = p.fence.is_some_and(|f| !self.fences.contains_key(&f));
                let ready = p.fence.is_none_or(|f| self.fences.get(&f) == Some(&true));
                if !lost && !ready {
                    break;
                }
                let p = c.queue.pop_front().expect("frente da fila");
                if lost {
                    c.bufs[p.buffer as usize].0 = BufState::Free;
                    c.released.push_back(p.buffer);
                    continue;
                }
                let old = c.front.replace(p.buffer);
                c.bufs[p.buffer as usize].0 = BufState::Front;
                c.done[p.buffer as usize] = false;
                if let Some(o) = old
                    && c.done[o as usize]
                    && c.bufs[o as usize].0 == BufState::Front
                {
                    c.bufs[o as usize].0 = BufState::Free;
                    c.released.push_back(o);
                }
                out.push((sid, p.buffer, p.damage));
            }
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
    /// A janela mudou de tamanho: `x`×`y` é o tamanho novo do conteúdo. O app responde com
    /// `surface.resize` e apresenta um quadro desse tamanho.
    Resize = 6,
    /// Rolagem em pixels (positivo = para o fim do conteúdo): `x` horizontal, `y` vertical.
    Scroll = 7,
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
            6 => Self::Resize,
            7 => Self::Scroll,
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
    fn resize_changes_size_and_rejects_old_frames() {
        let mut s = Surfaces::default();
        let id = s.create("x".into(), 4, 4).unwrap();
        s.present(id, vec![1; 4 * 4 * 4], &[]).unwrap();
        assert!(s.resize(id, 0, 4).is_err());
        assert!(s.resize(id, 4, MAX_DIM + 1).is_err());
        assert!(s.resize(99, 4, 4).is_err());
        s.resize(id, 8, 3).unwrap();
        let f = s.frame(id).unwrap();
        assert_eq!((f.width, f.height, f.pixels.len()), (8, 3, 8 * 3 * 4));
        assert!(s.present(id, vec![0; 4 * 4 * 4], &[]).is_err(), "quadro do tamanho velho");
        s.present(id, vec![0; 8 * 3 * 4], &[]).unwrap();
        assert_eq!(EventKind::from_u8(6), Some(EventKind::Resize));
        assert_eq!(EventKind::from_u8(7), Some(EventKind::Scroll));
        assert_eq!(EventKind::from_u8(8), None);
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

    #[test]
    fn swapchain_double_buffering() {
        let mut sc = Swapchains::default();
        assert!(sc.create(1, 2).is_err()); // superfície desconhecida
        sc.note(1, 2, 2);
        assert!(sc.create(1, 1).is_err() && sc.create(1, 5).is_err());
        sc.create(1, 2).unwrap();
        assert!(sc.create(1, 2).is_err());
        let a = sc.acquire_next(1).unwrap().unwrap();
        let b = sc.acquire_next(1).unwrap().unwrap();
        assert_ne!(a, b);
        assert_eq!(sc.acquire_next(1).unwrap(), None); // sem buffer livre
        sc.write(1, a, 0, &[7; 16]).unwrap();
        assert!(sc.write(1, a, 1, &[0; 16]).is_err()); // fora do buffer
        sc.commit(1, a, &[], None).unwrap();
        let ready = sc.pump();
        assert_eq!(ready.len(), 1);
        assert_eq!(ready[0].1, vec![7; 16]);
        assert!(sc.commit(1, a, &[], None).is_err()); // já entregue
        assert_eq!(sc.acquire_next(1).unwrap(), None); // `b` com o app, `a` em exibição
        assert!(sc.commit(1, b, &[(1, 1, 2, 1)], None).is_err()); // dano fora
        sc.commit(1, b, &[(0, 0, 2, 2)], None).unwrap();
        assert_eq!(sc.pump().len(), 1); // `a` volta a ficar livre
        assert_eq!(sc.poll_release(1).unwrap(), Some(a));
        assert_eq!(sc.poll_release(1).unwrap(), None);
        assert_eq!(sc.acquire_next(1).unwrap(), Some(a));
        // o conteúdo do buffer persiste: escrita parcial só mexe no que mudou
        sc.write(1, a, 4, &[9; 4]).unwrap();
        sc.commit(1, a, &[], None).unwrap();
        let px = &sc.pump()[0].1;
        assert_eq!(&px[..4], &[7; 4]);
        assert_eq!(&px[4..8], &[9; 4]);
        sc.forget(1);
        assert!(sc.acquire_next(1).is_err());
    }

    #[test]
    fn fences_hold_frames_until_signaled() {
        let mut sc = Swapchains::default();
        sc.note(1, 1, 1);
        sc.create(1, 3).unwrap();
        let a = sc.acquire_next(1).unwrap().unwrap();
        sc.commit(1, a, &[], None).unwrap();
        assert_eq!(sc.pump().len(), 1); // `a` em exibição
        let f = sc.create_fence().unwrap();
        let b = sc.acquire_next(1).unwrap().unwrap();
        assert!(sc.commit(1, b, &[], Some(99)).is_err()); // fence inexistente
        sc.commit(1, b, &[], Some(f)).unwrap();
        assert!(sc.pump().is_empty()); // fence não sinalizado: `a` segue em exibição
        assert_eq!(sc.poll_release(1).unwrap(), None);
        assert!(!sc.fence_signaled(f).unwrap());
        // um commit sem fence atrás não passa na frente (ordem preservada)
        let c = sc.acquire_next(1).unwrap().unwrap();
        sc.commit(1, c, &[], None).unwrap();
        assert!(sc.pump().is_empty());
        sc.signal_fence(f).unwrap();
        sc.signal_fence(f).unwrap(); // idempotente
        assert_eq!(sc.pump().len(), 2);
        assert_eq!(sc.poll_release(1).unwrap(), Some(a));
        // fence destruído sem sinalizar = quadro perdido, buffer volta a ficar livre
        let g = sc.create_fence().unwrap();
        let d = sc.acquire_next(1).unwrap().unwrap();
        sc.commit(1, d, &[], Some(g)).unwrap();
        sc.destroy_fence(g);
        assert!(sc.pump().is_empty());
        assert_eq!(sc.poll_release(1).unwrap(), Some(b)); // liberado antes, com o `c`
        assert_eq!(sc.poll_release(1).unwrap(), Some(d));
        assert!(sc.acquire_next(1).unwrap().is_some());
    }

    struct Mem(Vec<u8>);
    impl BufMem for Mem {
        fn len(&self) -> usize {
            self.0.len()
        }
        fn write(&mut self, offset: usize, data: &[u8]) {
            self.0[offset..offset + data.len()].copy_from_slice(data);
        }
    }

    #[test]
    fn external_buffers_release_only_when_replaced_and_read() {
        let mut s = Swapchains::default();
        s.note(1, 2, 2);
        s.create_external(1, vec![Box::new(Mem(vec![0; 16])), Box::new(Mem(vec![0; 16]))]).unwrap();
        assert!(s.is_external(1));
        let a = s.acquire_next(1).unwrap().unwrap();
        s.write(1, a, 0, &[1; 16]).unwrap();
        s.commit(1, a, &[(0, 0, 2, 2)], None).unwrap();
        assert!(s.pump().is_empty()); // swapchain externo não gera `Ready` com pixels
        assert_eq!(s.pump_external().len(), 1);
        let b = s.acquire_next(1).unwrap().unwrap();
        assert_ne!(a, b);
        assert_eq!(s.acquire_next(1).unwrap(), None); // A em exibição, B com o app
        // O compositor lê A, mas A ainda é o quadro em exibição: não volta.
        s.release(1, a);
        assert_eq!(s.poll_release(1).unwrap(), None);
        s.write(1, b, 0, &[2; 16]).unwrap();
        s.commit(1, b, &[], None).unwrap();
        assert_eq!(s.pump_external().len(), 1);
        // B passou a ser o quadro; A já foi lido: libera na hora.
        assert_eq!(s.poll_release(1).unwrap(), Some(a));
        // Agora o contrário: troca de quadro antes de o compositor terminar de ler B.
        let a2 = s.acquire_next(1).unwrap().unwrap();
        s.write(1, a2, 0, &[3; 16]).unwrap();
        s.commit(1, a2, &[], None).unwrap();
        s.pump_external();
        assert_eq!(s.poll_release(1).unwrap(), None); // B superado mas não lido
        s.release(1, b);
        assert_eq!(s.poll_release(1).unwrap(), Some(b));
    }
}
