//! Alocador global: `linked_list_allocator` que cresce com `mem_grow` (regiões contíguas).

use core::alloc::{GlobalAlloc, Layout};
use core::ptr::{NonNull, null_mut};

use linked_list_allocator::Heap;
use sora_abi::syscall::SYS_MEM_GROW;
use spin::Mutex;

/// Crescimento mínimo por pedido ao kernel.
const GROW_MIN: usize = 1024 * 1024;

struct GrowingHeap(Mutex<Heap>);

#[global_allocator]
static HEAP: GrowingHeap = GrowingHeap(Mutex::new(Heap::empty()));

// SAFETY: delega ao `linked_list_allocator`; as regiões vêm do kernel já mapeadas, zeradas e
// exclusivas deste processo.
unsafe impl GlobalAlloc for GrowingHeap {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        let mut heap = self.0.lock();
        if let Ok(p) = heap.allocate_first_fit(layout) {
            return p.as_ptr();
        }
        let Some(want) = layout.size().checked_add(layout.align() + 64) else {
            return null_mut();
        };
        let want = want.max(GROW_MIN);
        // SAFETY: `mem_grow` só recebe um tamanho.
        let start = unsafe { crate::sys::syscall(SYS_MEM_GROW, [want as u64, 0, 0, 0, 0]) };
        if start <= 0 {
            return null_mut();
        }
        let grown = want.div_ceil(4096) * 4096;
        // SAFETY: `start..start+grown` acabou de ser mapeado e é contíguo ao fim do heap (ou é a
        // primeira região).
        unsafe {
            if heap.size() == 0 {
                heap.init(start as *mut u8, grown);
            } else {
                heap.extend(grown);
            }
        }
        heap.allocate_first_fit(layout).map_or(null_mut(), |p| p.as_ptr())
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        if let Some(p) = NonNull::new(ptr) {
            // SAFETY: `ptr` veio de `alloc` com o mesmo `layout`.
            unsafe { self.0.lock().deallocate(p, layout) };
        }
    }
}
