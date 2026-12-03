//! Pilhas de tarefas com guard page.
//!
//! Cada tarefa `i` tem um slot fixo de `SLOT_SIZE` em `STACKS_START + i * SLOT_SIZE`:
//!
//! ```text
//! [ guard 4 KiB (não mapeada) | pilha STACK_SIZE (mapeada) | resto não mapeado ]
//! ```
//! Um estouro escreve na guard page → #PF → como a pilha está inválida, a CPU
//! gera #DF (que roda na pilha IST) e o handler aponta a tarefa culpada.

use x86_64::VirtAddr;
use x86_64::structures::paging::PageTableFlags;

use crate::mm::paging;

pub const STACKS_START: u64 = 0x0000_6666_0000_0000;
pub const SLOT_SIZE: u64 = 128 * 1024;
pub const GUARD_SIZE: u64 = 4096;
pub const STACK_SIZE: u64 = 64 * 1024;

pub fn guard_addr(slot: usize) -> u64 {
    STACKS_START + slot as u64 * SLOT_SIZE
}

fn bottom(slot: usize) -> u64 {
    guard_addr(slot) + GUARD_SIZE
}

pub fn top(slot: usize) -> u64 {
    bottom(slot) + STACK_SIZE
}

pub fn map(slot: usize) -> Result<(), &'static str> {
    paging::map_new(
        VirtAddr::new(bottom(slot)),
        STACK_SIZE / 4096,
        PageTableFlags::PRESENT | PageTableFlags::WRITABLE,
    )
    .map_err(|_| "sem memória para a pilha da tarefa")
}

pub fn unmap(slot: usize) {
    paging::unmap_and_free(VirtAddr::new(bottom(slot)), STACK_SIZE / 4096);
}

/// Se `addr` cai na guard page de algum slot, retorna o slot.
pub fn guard_slot(addr: u64) -> Option<usize> {
    let off = addr.checked_sub(STACKS_START)?;
    let slot = (off / SLOT_SIZE) as usize;
    (off % SLOT_SIZE < GUARD_SIZE && slot < super::MAX_TASKS).then_some(slot)
}
