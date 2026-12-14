//! Memória de DMA para drivers sem bounce buffers (AHCI, NVMe): frames
//! fisicamente contíguos, zerados, acessados pelo mapeamento da memória física.
//! Fica alocada enquanto o dispositivo existir (nunca é liberada).

use crate::arch::apic;
use crate::mm::{self, frame::FRAMES};
use crate::sched;

pub struct Dma {
    pub phys: u64,
    virt: *mut u8,
    pages: usize,
}

// SAFETY: memória do kernel; cada driver a acessa só com o próprio lock.
unsafe impl Send for Dma {}

impl Dma {
    pub fn new(pages: usize) -> Option<Dma> {
        let phys = FRAMES.lock().as_mut()?.alloc_contiguous(pages)?.as_u64();
        let virt = mm::phys_to_virt(phys).as_mut_ptr::<u8>();
        // SAFETY: `pages` frames recém-alocados, mapeados em `virt`.
        unsafe { core::ptr::write_bytes(virt, 0, pages * 4096) };
        Some(Dma { phys, virt, pages })
    }

    pub fn bytes(&mut self) -> &mut [u8] {
        // SAFETY: `pages` páginas válidas e exclusivas deste `Dma`.
        unsafe { core::slice::from_raw_parts_mut(self.virt, self.pages * 4096) }
    }

    /// Lê um u32 que o dispositivo pode estar escrevendo (volátil).
    pub fn read_u32(&self, off: usize) -> u32 {
        assert!(off + 4 <= self.pages * 4096);
        // SAFETY: dentro da região e alinhado pelo chamador (múltiplo de 4).
        unsafe { core::ptr::read_volatile(self.virt.add(off) as *const u32) }
    }
}

/// Espera `cond` por até `ticks` tiques (cedendo a CPU).
///
/// Dentro de uma syscall as interrupções estão desligadas e, se nenhuma outra
/// tarefa estiver pronta, os tiques não andam: por isso também há um limite
/// de voltas (~ 100 mil por tique), para um dispositivo que não responde virar
/// erro em vez de travar o kernel.
pub fn wait_for(ticks: u64, mut cond: impl FnMut() -> bool) -> bool {
    let deadline = apic::ticks() + ticks;
    let max_spins = ticks.max(1).saturating_mul(100_000);
    let mut spins = 0u64;
    loop {
        if cond() {
            return true;
        }
        spins += 1;
        if apic::ticks() >= deadline || spins >= max_spins {
            return false;
        }
        sched::yield_now();
    }
}
