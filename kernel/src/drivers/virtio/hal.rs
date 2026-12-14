//! HAL do `virtio-drivers`: DMA, MMIO e compartilhamento de buffers.
//!
//! - DMA: frames fisicamente contíguos do alocador de bitmap, acessados pelo
//!   mapeamento de memória física.
//! - `share`/`unshare`: **bounce buffers**. Buffers do heap não são contíguos
//!   na memória física, então o dispositivo sempre enxerga uma cópia contígua.
//!   Custa uma cópia, mas é simples e correto. Otimizar só com medição.

use core::ptr::NonNull;

use virtio_drivers::{BufferDirection, Hal, PhysAddr};

use crate::mm::{self, frame::FRAMES};

pub struct KernelHal;

fn pages_for(len: usize) -> usize {
    len.max(1).div_ceil(4096)
}

fn alloc_dma(pages: usize) -> (PhysAddr, NonNull<u8>) {
    let phys = FRAMES
        .lock()
        .as_mut()
        .and_then(|f| f.alloc_contiguous(pages))
        .expect("sem memória contígua para DMA");
    let virt = mm::phys_to_virt(phys.as_u64()).as_mut_ptr::<u8>();
    // SAFETY: `pages` frames recém-alocados, mapeados em `virt`.
    unsafe { core::ptr::write_bytes(virt, 0, pages * 4096) };
    (
        phys.as_u64(),
        NonNull::new(virt).expect("endereço não nulo"),
    )
}

fn free_dma(phys: PhysAddr, pages: usize) {
    if let Some(f) = FRAMES.lock().as_mut() {
        f.dealloc_contiguous(x86_64::PhysAddr::new(phys), pages);
    }
}

// SAFETY: a memória de DMA é contígua, zerada e fica válida até `dma_dealloc`;
// `mmio_phys_to_virt` mapeia sem cache; bounce buffers não se sobrepõem.
unsafe impl Hal for KernelHal {
    fn dma_alloc(pages: usize, _direction: BufferDirection) -> (PhysAddr, NonNull<u8>) {
        alloc_dma(pages)
    }

    unsafe fn dma_dealloc(paddr: PhysAddr, _vaddr: NonNull<u8>, pages: usize) -> i32 {
        free_dma(paddr, pages);
        0
    }

    unsafe fn mmio_phys_to_virt(paddr: PhysAddr, size: usize) -> NonNull<u8> {
        let virt = mm::paging::map_mmio(paddr, size as u64).expect("falha ao mapear MMIO virtio");
        NonNull::new(virt.as_mut_ptr()).expect("endereço não nulo")
    }

    unsafe fn share(buffer: NonNull<[u8]>, direction: BufferDirection) -> PhysAddr {
        let len = buffer.len();
        let (phys, bounce) = alloc_dma(pages_for(len));
        if direction != BufferDirection::DeviceToDriver {
            // SAFETY: `buffer` é válido para leitura (contrato do Hal) e o
            // bounce tem pelo menos `len` bytes.
            unsafe {
                core::ptr::copy_nonoverlapping(buffer.as_ptr() as *const u8, bounce.as_ptr(), len)
            };
        }
        phys
    }

    unsafe fn unshare(paddr: PhysAddr, buffer: NonNull<[u8]>, direction: BufferDirection) {
        let len = buffer.len();
        if direction != BufferDirection::DriverToDevice {
            let bounce = mm::phys_to_virt(paddr).as_ptr::<u8>();
            // SAFETY: o bounce foi criado por `share` com `len` bytes; `buffer`
            // é válido para escrita nesta direção.
            unsafe { core::ptr::copy_nonoverlapping(bounce, buffer.as_ptr() as *mut u8, len) };
        }
        free_dma(paddr, pages_for(len));
    }
}
