//! Tabelas de página (via `OffsetPageTable`) e mapeamento de MMIO.

use alloc::vec::Vec;

use spin::Mutex;
use x86_64::registers::control::Cr3;
use x86_64::structures::paging::mapper::MapToError;
use x86_64::structures::paging::{
    FrameDeallocator, Mapper, OffsetPageTable, Page, PageTable, PageTableFlags, PhysFrame,
    Size4KiB, Translate,
};
use x86_64::{PhysAddr, VirtAddr};

use super::frame::GlobalFrames;

pub const MMIO_START: u64 = 0x0000_5555_0000_0000;

static MAPPER: Mutex<Option<OffsetPageTable<'static>>> = Mutex::new(None);

struct MmioState {
    next: u64,
    /// (frame físico, página virtual) já mapeados — evita mapear duas vezes.
    mapped: Vec<(u64, u64)>,
}

static MMIO: Mutex<MmioState> = Mutex::new(MmioState {
    next: MMIO_START,
    mapped: Vec::new(),
});

pub fn init(phys_offset: VirtAddr) {
    let (l4_frame, _) = Cr3::read();
    let l4_virt = phys_offset + l4_frame.start_address().as_u64();
    // SAFETY: CR3 aponta para a P4 ativa, acessível pelo mapeamento de memória
    // física; esta é a única referência mutável criada para ela.
    let l4: &'static mut PageTable = unsafe { &mut *l4_virt.as_mut_ptr() };
    // SAFETY: toda a memória física está mapeada em `phys_offset`.
    let mapper = unsafe { OffsetPageTable::new(l4, phys_offset) };
    *MAPPER.lock() = Some(mapper);
}

/// Mapeia `pages` páginas novas (com frames novos) a partir de `start`.
pub fn map_new(
    start: VirtAddr,
    pages: u64,
    flags: PageTableFlags,
) -> Result<(), MapToError<Size4KiB>> {
    let mut guard = MAPPER.lock();
    let mapper = guard.as_mut().expect("paginação não inicializada");
    let first = Page::<Size4KiB>::containing_address(start);
    for page in Page::range(first, first + pages) {
        let frame = x86_64::structures::paging::FrameAllocator::allocate_frame(&mut GlobalFrames)
            .ok_or(MapToError::FrameAllocationFailed)?;
        // SAFETY: frame recém-alocado e página numa região reservada ao kernel.
        unsafe {
            mapper
                .map_to(page, frame, flags, &mut GlobalFrames)?
                .flush()
        };
    }
    Ok(())
}

/// Desmapeia `pages` páginas a partir de `start` e devolve os frames ao
/// alocador. Páginas já desmapeadas são ignoradas.
pub fn unmap_and_free(start: VirtAddr, pages: u64) {
    let mut guard = MAPPER.lock();
    let mapper = guard.as_mut().expect("paginação não inicializada");
    let first = Page::<Size4KiB>::containing_address(start);
    for page in Page::range(first, first + pages) {
        if let Ok((frame, flush)) = mapper.unmap(page) {
            flush.flush();
            // SAFETY: o frame foi alocado por `map_new` e não está mais mapeado.
            unsafe { GlobalFrames.deallocate_frame(frame) };
        }
    }
}

/// O endereço virtual está mapeado?
pub fn is_mapped(addr: VirtAddr) -> bool {
    let guard = MAPPER.lock();
    let mapper = guard.as_ref().expect("paginação não inicializada");
    mapper.translate_addr(addr).is_some()
}

/// Mapeia uma região de MMIO física, sem cache. Retorna o endereço virtual
/// correspondente a `phys` (preserva o deslocamento dentro da página).
pub fn map_mmio(phys: u64, size: u64) -> Result<VirtAddr, MapToError<Size4KiB>> {
    let first = phys & !0xFFF;
    let last = (phys + size.max(1) - 1) & !0xFFF;

    let mut mmio = MMIO.lock();
    if let Some(&(_, virt)) = mmio.mapped.iter().find(|&&(p, _)| p == first) {
        // Simplificação: assume que mapeamentos repetidos cobrem o mesmo tamanho.
        return Ok(VirtAddr::new(virt + (phys - first)));
    }

    let mut guard = MAPPER.lock();
    let mapper = guard.as_mut().expect("paginação não inicializada");
    let base = mmio.next;
    let flags = PageTableFlags::PRESENT
        | PageTableFlags::WRITABLE
        | PageTableFlags::NO_CACHE
        | PageTableFlags::WRITE_THROUGH;

    let mut virt = base;
    let mut p = first;
    while p <= last {
        let page = Page::<Size4KiB>::containing_address(VirtAddr::new(virt));
        let frame = PhysFrame::<Size4KiB>::containing_address(PhysAddr::new(p));
        // SAFETY: frame de MMIO (não gerenciado pelo alocador de RAM) mapeado
        // numa região virtual exclusiva do kernel.
        unsafe {
            mapper
                .map_to(page, frame, flags, &mut GlobalFrames)?
                .flush()
        };
        mmio.mapped.push((p, virt));
        virt += 4096;
        p += 4096;
    }
    mmio.next = virt;
    Ok(VirtAddr::new(base + (phys - first)))
}
