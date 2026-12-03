//! Gerenciamento de memória.
//!
//! Layout virtual (metade baixa reservada ao kernel; o bootloader foi
//! configurado para usar só a metade alta nos mapeamentos dinâmicos):
//!
//! | Região | Início | Tamanho |
//! |---|---|---|
//! | Heap do kernel | `0x0000_4444_0000_0000` | `HEAP_SIZE` |
//! | MMIO (LAPIC, IOAPIC, …) | `0x0000_5555_0000_0000` | cresce sob demanda |
//! | Memória física (bootloader) | dinâmico, metade alta | toda a RAM |

pub mod frame;
pub mod heap;
pub mod paging;

use bootloader_api::info::MemoryRegions;
use spin::Once;
use x86_64::VirtAddr;

static PHYS_OFFSET: Once<VirtAddr> = Once::new();

/// Endereço virtual de um endereço físico de RAM (pelo mapeamento do bootloader).
pub fn phys_to_virt(phys: u64) -> VirtAddr {
    *PHYS_OFFSET.get().expect("mm não inicializado") + phys
}

pub struct Stats {
    pub free_frames: usize,
    pub bitmap_bytes: usize,
}

/// Inicializa frames, paginação e heap. Pânico se a memória for insuficiente.
pub fn init(phys_offset: VirtAddr, regions: &'static MemoryRegions) -> Stats {
    PHYS_OFFSET.call_once(|| phys_offset);
    let stats = frame::init(phys_offset, regions);
    paging::init(phys_offset);
    heap::init().expect("falha ao mapear o heap do kernel");
    stats
}
