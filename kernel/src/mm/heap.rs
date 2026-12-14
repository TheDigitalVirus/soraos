//! Heap do kernel (`alloc`), com `linked_list_allocator`, **crescente** (C5e).
//!
//! Começa com `HEAP_INITIAL` mapeados em `HEAP_START`. Quando uma alocação
//! falha, mapeia mais páginas no fim (pelo menos `GROW_MIN`) e tenta de novo,
//! até `HEAP_MAX`. A região inteira fica numa única entrada P4 do kernel,
//! então os processos (que copiam as entradas P4 do kernel) enxergam o
//! crescimento sem nenhuma ação extra.
//!
//! **Regra de locks:** quem segura `MAPPER` ou `FRAMES` não pode alocar no
//! heap (o crescimento precisa desses locks). Ver `docs/kernel.md`.

use crate::sync::IrqMutex;
use core::alloc::{GlobalAlloc, Layout};
use core::ptr::{NonNull, null_mut};
use core::sync::atomic::{AtomicU64, Ordering};

use linked_list_allocator::Heap;
use x86_64::VirtAddr;
use x86_64::structures::paging::PageTableFlags;
use x86_64::structures::paging::Size4KiB;
use x86_64::structures::paging::mapper::MapToError;

pub const HEAP_START: u64 = 0x0000_4444_0000_0000;
pub const HEAP_INITIAL: u64 = 16 * 1024 * 1024;
pub const HEAP_MAX: u64 = 1024 * 1024 * 1024;
const GROW_MIN: u64 = 4 * 1024 * 1024;

/// Lock que desliga as interrupções: alocar acontece em tarefas (interrupções
/// ligadas) e em syscalls (desligadas) — ver `crate::sync`.
struct GrowingHeap(IrqMutex<Heap>);

#[global_allocator]
static ALLOCATOR: GrowingHeap = GrowingHeap(IrqMutex::new(Heap::empty()));

/// Bytes mapeados para o heap (inicial + crescimentos).
static MAPPED: AtomicU64 = AtomicU64::new(0);
static GROWTHS: AtomicU64 = AtomicU64::new(0);

fn map(start: u64, bytes: u64) -> Result<(), MapToError<Size4KiB>> {
    super::paging::map_new(
        VirtAddr::new(start),
        bytes / 4096,
        PageTableFlags::PRESENT | PageTableFlags::WRITABLE | PageTableFlags::NO_EXECUTE,
    )
}

pub fn init() -> Result<(), MapToError<Size4KiB>> {
    map(HEAP_START, HEAP_INITIAL)?;
    // SAFETY: a região acabou de ser mapeada e não é usada por mais ninguém.
    unsafe {
        ALLOCATOR
            .0
            .lock()
            .init(HEAP_START as *mut u8, HEAP_INITIAL as usize);
    }
    MAPPED.store(HEAP_INITIAL, Ordering::SeqCst);
    Ok(())
}

/// Tenta crescer o heap para caber `layout`. Chamado com o lock do heap.
fn grow(heap: &mut Heap, layout: Layout) -> bool {
    let need = (layout.size() + layout.align() + 64) as u64;
    let by = need.max(GROW_MIN).next_multiple_of(4096);
    let mapped = MAPPED.load(Ordering::SeqCst);
    if mapped + by > HEAP_MAX {
        return false;
    }
    if map(HEAP_START + mapped, by).is_err() {
        return false;
    }
    // SAFETY: as páginas novas são contíguas ao fim atual do heap e exclusivas.
    unsafe { heap.extend(by as usize) };
    MAPPED.fetch_add(by, Ordering::SeqCst);
    GROWTHS.fetch_add(1, Ordering::Relaxed);
    true
}

// SAFETY: delega ao `linked_list_allocator`; as regiões novas são mapeadas
// antes de entrar no heap.
unsafe impl GlobalAlloc for GrowingHeap {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        let mut heap = self.0.lock();
        loop {
            if let Ok(p) = heap.allocate_first_fit(layout) {
                return p.as_ptr();
            }
            if !grow(&mut heap, layout) {
                return null_mut();
            }
        }
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        if let Some(p) = NonNull::new(ptr) {
            // SAFETY: `ptr` veio de `alloc` com o mesmo `layout`.
            unsafe { self.0.lock().deallocate(p, layout) };
        }
    }
}

/// (bytes mapeados, número de crescimentos)
pub fn stats() -> (u64, u64) {
    (
        MAPPED.load(Ordering::SeqCst),
        GROWTHS.load(Ordering::Relaxed),
    )
}
