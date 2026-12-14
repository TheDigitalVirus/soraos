//! Tabelas de página (via `OffsetPageTable`) e mapeamento de MMIO.

use crate::sync::IrqMutex;
use alloc::vec::Vec;
use core::sync::atomic::{AtomicU64, Ordering};

use x86_64::registers::control::Cr3;
use x86_64::structures::paging::mapper::MapToError;
use x86_64::structures::paging::{
    FrameDeallocator, Mapper, OffsetPageTable, Page, PageTable, PageTableFlags, PhysFrame,
    Size4KiB, Translate,
};
use x86_64::{PhysAddr, VirtAddr};

use super::frame::GlobalFrames;

pub const MMIO_START: u64 = 0x0000_5555_0000_0000;

static MAPPER: IrqMutex<Option<OffsetPageTable<'static>>> = IrqMutex::new(None);

/// Geração do TLB (C10e-2): cada desmapeamento de memória do kernel a
/// incrementa. O `invlpg` só vale para a CPU que desmapeou; as outras
/// recarregam o CR3 no próximo escalonamento quando veem uma geração nova
/// (antes de rodar qualquer tarefa que possa usar o endereço reaproveitado).
static TLB_GEN: AtomicU64 = AtomicU64::new(0);

/// Geração atual do TLB (ver [`TLB_GEN`]).
pub fn tlb_gen() -> u64 {
    TLB_GEN.load(Ordering::SeqCst)
}

/// Invalida a TLB das outras CPUs no próximo escalonamento (ver [`TLB_GEN`]); usado também ao mudar
/// permissões de páginas de usuário.
pub fn bump_tlb_gen() {
    TLB_GEN.fetch_add(1, Ordering::SeqCst);
}

struct MmioRange {
    phys: u64,
    pages: u64,
    virt: u64,
}

struct MmioState {
    next: u64,
    /// Faixas físicas já mapeadas — reaproveitadas quando cobrem o pedido.
    ranges: Vec<MmioRange>,
}

static MMIO: IrqMutex<MmioState> = IrqMutex::new(MmioState {
    next: MMIO_START,
    ranges: Vec::new(),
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

/// Mapeia `page` → `frame` (ex.: o trampolim das APs em identidade, C10e).
/// O frame continua de quem chamou.
pub fn map_identity(
    page: Page<Size4KiB>,
    frame: PhysFrame<Size4KiB>,
    flags: PageTableFlags,
) -> Result<(), MapToError<Size4KiB>> {
    let mut guard = MAPPER.lock();
    let mapper = guard.as_mut().expect("paginação não inicializada");
    // SAFETY: página da metade baixa fora das regiões do kernel e dos
    // processos; o frame é de quem chamou e continua alocado.
    unsafe {
        mapper
            .map_to(page, frame, flags, &mut GlobalFrames)?
            .flush()
    };
    Ok(())
}

/// Desfaz `map_identity` (o frame não é liberado).
pub fn unmap_identity(page: Page<Size4KiB>) {
    let mut guard = MAPPER.lock();
    let mapper = guard.as_mut().expect("paginação não inicializada");
    if let Ok((_, flush)) = mapper.unmap(page) {
        flush.flush();
    }
    TLB_GEN.fetch_add(1, Ordering::SeqCst);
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
    TLB_GEN.fetch_add(1, Ordering::SeqCst);
}

/// Como [`is_mapped`], mas sem travar (`None` se o `MAPPER` estiver ocupado).
/// Para handlers de falha.
pub fn try_is_mapped(addr: VirtAddr) -> Option<bool> {
    let guard = MAPPER.try_lock()?;
    Some(guard.as_ref()?.translate_addr(addr).is_some())
}

/// O endereço virtual está mapeado?
/// Endereço físico de um endereço virtual do kernel (se mapeado).
pub fn translate(addr: VirtAddr) -> Option<u64> {
    let guard = MAPPER.try_lock()?;
    guard.as_ref()?.translate_addr(addr).map(|p| p.as_u64())
}

pub fn is_mapped(addr: VirtAddr) -> bool {
    let guard = MAPPER.lock();
    let mapper = guard.as_ref().expect("paginação não inicializada");
    mapper.translate_addr(addr).is_some()
}

/// Mapeia uma região de MMIO física, sem cache. Retorna o endereço virtual
/// correspondente a `phys` (preserva o deslocamento dentro da página).
/// Reaproveita um mapeamento anterior que já cubra toda a faixa.
pub fn map_mmio(phys: u64, size: u64) -> Result<VirtAddr, MapToError<Size4KiB>> {
    let first = phys & !0xFFF;
    let last = (phys + size.max(1) - 1) & !0xFFF;
    let pages = (last - first) / 4096 + 1;

    let mut mmio = MMIO.lock();
    if let Some(r) = mmio
        .ranges
        .iter()
        .find(|r| r.phys <= first && last < r.phys + r.pages * 4096)
    {
        return Ok(VirtAddr::new(r.virt + (phys - r.phys)));
    }

    let mut guard = MAPPER.lock();
    let mapper = guard.as_mut().expect("paginação não inicializada");
    let base = mmio.next;
    let flags = PageTableFlags::PRESENT
        | PageTableFlags::WRITABLE
        | PageTableFlags::NO_EXECUTE
        | PageTableFlags::NO_CACHE
        | PageTableFlags::WRITE_THROUGH;

    for k in 0..pages {
        let page = Page::<Size4KiB>::containing_address(VirtAddr::new(base + k * 4096));
        let frame = PhysFrame::<Size4KiB>::containing_address(PhysAddr::new(first + k * 4096));
        // SAFETY: frame de MMIO (não gerenciado pelo alocador de RAM) mapeado
        // numa região virtual exclusiva do kernel.
        unsafe {
            mapper
                .map_to(page, frame, flags, &mut GlobalFrames)?
                .flush()
        };
    }
    // O `push` pode alocar e fazer o heap crescer, o que precisa do `MAPPER`:
    // solta o lock antes.
    drop(guard);
    mmio.ranges.push(MmioRange {
        phys: first,
        pages,
        virt: base,
    });
    mmio.next = base + pages * 4096;
    Ok(VirtAddr::new(base + (phys - first)))
}
