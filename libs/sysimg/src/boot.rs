//! Controle de boot A/B (C9), como o do Android, em escala de brinquedo.
//!
//! O disco do sistema tem o **bloco de controle** no setor 0 e dois slots,
//! cada um com uma sysimg v2 inteira:
//!
//! ```text
//! setor 0: bloco de controle (512 B)
//!   0   magic     "SORABOOT"
//!   8   version   u32 = 1
//!   12  boots     u32           tentativas de boot (diagnóstico)
//!   16  slot A    32 B
//!   48  slot B    32 B
//!   80  (zeros até 96)
//!   96  checksum  [u8; 32]      SHA-256 dos bytes 0..96
//! slot (32 B): offset u64 (setores), size u64 (setores), generation u64,
//!              priority u8, tries u8, successful u8, unbootable u8, 4 zeros
//! ```
//!
//! Regras:
//! - Um slot pode dar boot se não está marcado `unbootable` e já deu um boot
//!   completo (`successful`) ou ainda tem tentativas (`tries`). Entre os que
//!   podem, vence a maior prioridade (empate: A).
//! - Cada boot num slot ainda não confirmado gasta uma tentativa **antes** de
//!   montar a imagem; o sistema marca `successful` quando termina de subir.
//!   Três boots sem confirmação e o slot sai da escolha: volta-se ao outro
//!   (rollback automático).
//! - Imagem que não verifica (assinatura, hashes) marca o slot `unbootable`.
//! - Instalar uma atualização: grava no slot que **não** está em uso e o
//!   marca com prioridade maior, `tries = 3`, `successful = false`.

use sha2::{Digest, Sha256};

pub const MAGIC: &[u8; 8] = b"SORABOOT";
pub const VERSION: u32 = 1;
/// Tentativas de um slot recém-instalado.
pub const MAX_TRIES: u8 = 3;
/// Início do slot A (1 MiB, alinhado).
pub const FIRST_SLOT: u64 = 2048;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Slot {
    /// Início (setores).
    pub offset: u64,
    /// Tamanho (setores).
    pub size: u64,
    /// `generation` da imagem gravada (0 = vazio).
    pub generation: u64,
    pub priority: u8,
    pub tries: u8,
    pub successful: bool,
    pub unbootable: bool,
}

impl Slot {
    /// Pode ser escolhido para o boot?
    pub fn usable(&self) -> bool {
        !self.unbootable && (self.successful || self.tries > 0)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Control {
    pub boots: u32,
    pub slots: [Slot; 2],
}

/// Nome do slot (`A`/`B`).
pub fn name(i: usize) -> char {
    if i == 0 { 'A' } else { 'B' }
}

impl Control {
    /// Disco novo: slot A com a imagem `generation` já confirmada, slot B
    /// vazio. `slot_size` em setores.
    pub fn new(slot_size: u64, generation: u64) -> Self {
        Self::with_slots((FIRST_SLOT, slot_size), (FIRST_SLOT + slot_size, slot_size), generation)
    }

    /// Como [`Control::new`], com os slots em outro lugar: `(início, tamanho)` em setores
    /// **absolutos do disco** (o layout GPT do instalador, I5).
    pub fn with_slots(a: (u64, u64), b: (u64, u64), generation: u64) -> Self {
        Control {
            boots: 0,
            slots: [
                Slot {
                    offset: a.0,
                    size: a.1,
                    generation,
                    priority: 1,
                    tries: 0,
                    successful: true,
                    unbootable: false,
                },
                Slot {
                    offset: b.0,
                    size: b.1,
                    generation: 0,
                    priority: 0,
                    tries: 0,
                    successful: false,
                    unbootable: true,
                },
            ],
        }
    }

    pub fn encode(&self) -> [u8; 512] {
        let mut b = [0u8; 512];
        b[..8].copy_from_slice(MAGIC);
        b[8..12].copy_from_slice(&VERSION.to_le_bytes());
        b[12..16].copy_from_slice(&self.boots.to_le_bytes());
        for (i, s) in self.slots.iter().enumerate() {
            let o = 16 + 32 * i;
            b[o..o + 8].copy_from_slice(&s.offset.to_le_bytes());
            b[o + 8..o + 16].copy_from_slice(&s.size.to_le_bytes());
            b[o + 16..o + 24].copy_from_slice(&s.generation.to_le_bytes());
            b[o + 24] = s.priority;
            b[o + 25] = s.tries;
            b[o + 26] = s.successful as u8;
            b[o + 27] = s.unbootable as u8;
        }
        let sum = Sha256::digest(&b[..96]);
        b[96..128].copy_from_slice(&sum);
        b
    }

    /// `Ok(None)` se o setor não é um bloco de controle.
    pub fn parse(b: &[u8]) -> Result<Option<Control>, &'static str> {
        if b.len() < 512 || &b[..8] != MAGIC {
            return Ok(None);
        }
        if Sha256::digest(&b[..96]).as_slice() != &b[96..128] {
            return Err("bloco de controle de boot corrompido");
        }
        if u32::from_le_bytes([b[8], b[9], b[10], b[11]]) != VERSION {
            return Err("versão do bloco de controle não suportada");
        }
        let u64_at = |o: usize| {
            let mut x = [0u8; 8];
            x.copy_from_slice(&b[o..o + 8]);
            u64::from_le_bytes(x)
        };
        let mut slots = [Slot::default(); 2];
        for (i, s) in slots.iter_mut().enumerate() {
            let o = 16 + 32 * i;
            *s = Slot {
                offset: u64_at(o),
                size: u64_at(o + 8),
                generation: u64_at(o + 16),
                priority: b[o + 24],
                tries: b[o + 25].min(MAX_TRIES),
                successful: b[o + 26] != 0,
                unbootable: b[o + 27] != 0,
            };
            if s.offset < 1 || s.size == 0 || s.offset.checked_add(s.size).is_none() {
                return Err("slot com posição inválida");
            }
        }
        let [a, b2] = slots;
        if a.offset < b2.offset + b2.size && b2.offset < a.offset + a.size {
            return Err("slots sobrepostos");
        }
        Ok(Some(Control {
            boots: u32::from_le_bytes([b[12], b[13], b[14], b[15]]),
            slots,
        }))
    }

    /// Slots que podem dar boot, na ordem em que serão tentados.
    pub fn candidates(&self) -> impl Iterator<Item = usize> + '_ {
        let [a, b] = self.slots;
        let order = if b.priority > a.priority {
            [1, 0]
        } else {
            [0, 1]
        };
        order.into_iter().filter(move |&i| self.slots[i].usable())
    }

    /// A geração mais nova entre os slots que ainda podem dar boot (inclui uma
    /// atualização já gravada e pendente). Uma atualização precisa ser maior
    /// que isso: reinstalar a geração pendente não faz sentido e reabriria a
    /// janela de tentativas dela.
    pub fn newest_usable(&self) -> u64 {
        self.slots
            .iter()
            .filter(|s| s.usable())
            .map(|s| s.generation)
            .max()
            .unwrap_or(0)
    }

    /// O slot do próximo boot.
    pub fn choose(&self) -> Option<usize> {
        self.candidates().next()
    }

    /// Começa um boot no slot `i`: gasta uma tentativa se ele ainda não foi
    /// confirmado.
    pub fn begin_attempt(&mut self, i: usize) {
        self.boots = self.boots.wrapping_add(1);
        let s = &mut self.slots[i];
        if !s.successful {
            s.tries = s.tries.saturating_sub(1);
        }
    }

    /// O sistema subiu inteiro a partir do slot `i`.
    pub fn mark_successful(&mut self, i: usize) {
        let s = &mut self.slots[i];
        s.successful = true;
        s.tries = 0;
    }

    /// A imagem do slot `i` não verifica.
    pub fn mark_unbootable(&mut self, i: usize) {
        let s = &mut self.slots[i];
        s.unbootable = true;
        s.successful = false;
        s.tries = 0;
    }

    /// Uma imagem nova (`generation`) foi gravada no slot `i`: ele vira o
    /// próximo boot, ainda a confirmar.
    pub fn stage(&mut self, i: usize, generation: u64) {
        // Prioridades sempre "a outra + 1"; perto do teto, renormaliza.
        if self.slots[1 - i].priority >= u8::MAX - 1 {
            self.slots[1 - i].priority = 1;
        }
        let priority = self.slots[1 - i].priority + 1;
        let s = &mut self.slots[i];
        s.priority = priority;
        s.tries = MAX_TRIES;
        s.successful = false;
        s.unbootable = false;
        s.generation = generation;
    }
}
