//! Heap do kernel (`alloc`), com `linked_list_allocator`.
//!
//! Tamanho fixo por enquanto; crescimento sob demanda e um alocador slab
//! entram quando houver necessidade medida.

use linked_list_allocator::LockedHeap;
use x86_64::VirtAddr;
use x86_64::structures::paging::PageTableFlags;
use x86_64::structures::paging::Size4KiB;
use x86_64::structures::paging::mapper::MapToError;

pub const HEAP_START: u64 = 0x0000_4444_0000_0000;
pub const HEAP_SIZE: u64 = 16 * 1024 * 1024;

#[global_allocator]
static ALLOCATOR: LockedHeap = LockedHeap::empty();

pub fn init() -> Result<(), MapToError<Size4KiB>> {
    super::paging::map_new(
        VirtAddr::new(HEAP_START),
        HEAP_SIZE / 4096,
        PageTableFlags::PRESENT | PageTableFlags::WRITABLE,
    )?;
    // SAFETY: a região acabou de ser mapeada e não é usada por mais ninguém.
    unsafe {
        ALLOCATOR
            .lock()
            .init(HEAP_START as *mut u8, HEAP_SIZE as usize);
    }
    Ok(())
}
