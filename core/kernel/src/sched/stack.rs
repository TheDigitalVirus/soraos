//! Pilhas de tarefas com guard page.
//!
//! Cada tarefa `i` tem um slot fixo de `SLOT_SIZE` (512 KiB de espaço virtual)
//! em `STACKS_START + i * SLOT_SIZE`. A pilha (tamanho variável) fica no topo
//! do slot; tudo abaixo dela fica sem mapeamento e funciona como guard:
//!
//! ```text
//! base                                              base + SLOT_SIZE
//! [ não mapeado (guard, ≥ 4 KiB) ........ | pilha (size, mapeada) ]
//! ```
//! Um estouro escreve abaixo da pilha → #PF → como a pilha está inválida, a
//! CPU gera #DF (que roda na pilha IST) e o handler aponta a tarefa culpada.

use x86_64::VirtAddr;
use x86_64::structures::paging::PageTableFlags;

use crate::mm::paging;

pub const STACKS_START: u64 = 0x0000_6666_0000_0000;
pub const SLOT_SIZE: u64 = 512 * 1024;
const MIN_GUARD: u64 = 4096;
/// Pilha padrão de tarefas do kernel.
pub const KERNEL_STACK: u64 = 64 * 1024;
/// Pilha de tarefas de app (o wasmi precisa de ~32–64 KiB; folga de 4×).
pub const APP_STACK: u64 = 256 * 1024;
/// Maior pilha possível num slot.
pub const MAX_STACK: u64 = SLOT_SIZE - MIN_GUARD;

fn base(slot: usize) -> u64 {
    STACKS_START + slot as u64 * SLOT_SIZE
}

/// Topo (exclusivo) da pilha do slot — igual para qualquer tamanho.
pub fn top(slot: usize) -> u64 {
    base(slot) + SLOT_SIZE
}

fn bottom(slot: usize, size: u64) -> u64 {
    top(slot) - size
}

/// Endereço logo abaixo da pilha (a página de guard mais próxima).
pub fn guard_addr(slot: usize, size: u64) -> u64 {
    bottom(slot, size) - MIN_GUARD
}

pub fn map(slot: usize, size: u64) -> Result<(), &'static str> {
    if size == 0 || size > MAX_STACK || !size.is_multiple_of(4096) {
        return Err("tamanho de pilha inválido");
    }
    paging::map_new(
        VirtAddr::new(bottom(slot, size)),
        size / 4096,
        PageTableFlags::PRESENT | PageTableFlags::WRITABLE,
    )
    .map_err(|_| "sem memória para a pilha da tarefa")
}

pub fn unmap(slot: usize, size: u64) {
    paging::unmap_and_free(VirtAddr::new(bottom(slot, size)), size / 4096);
}

/// Se `addr` cai na região de pilhas abaixo da pilha mapeada de um slot
/// (ou seja, num guard), retorna o slot. Usado pelos handlers de #PF/#DF.
pub fn guard_slot(addr: u64) -> Option<usize> {
    let off = addr.checked_sub(STACKS_START)?;
    let slot = (off / SLOT_SIZE) as usize;
    (slot < super::MAX_TASKS && !paging_is_mapped(addr)).then_some(slot)
}

/// Versão que não trava: no handler de falha o `MAPPER` pode estar ocupado.
fn paging_is_mapped(addr: u64) -> bool {
    paging::try_is_mapped(VirtAddr::new(addr)).unwrap_or(false)
}
