//! Alocador de frames físicos (4 KiB) por bitmap.
//!
//! Um bit por frame até o maior endereço utilizável (1 = ocupado). O próprio
//! bitmap mora na primeira região utilizável grande o bastante e é acessado
//! pelo mapeamento de memória física. Inspirado no alocador do MOROS.

use crate::sync::IrqMutex;
use bootloader_api::info::{MemoryRegionKind, MemoryRegions};
use x86_64::structures::paging::{FrameAllocator, FrameDeallocator, PhysFrame, Size4KiB};
use x86_64::{PhysAddr, VirtAddr};

use super::Stats;

const FRAME: u64 = 4096;

pub struct BitmapFrameAllocator {
    bitmap: &'static mut [u64],
    frames: usize,
    free: usize,
    /// Onde começar a próxima busca (evita varrer do zero a cada alocação).
    hint: usize,
}

impl BitmapFrameAllocator {
    fn is_used(&self, i: usize) -> bool {
        self.bitmap[i / 64] & (1 << (i % 64)) != 0
    }

    fn set_used(&mut self, i: usize) {
        if !self.is_used(i) {
            self.bitmap[i / 64] |= 1 << (i % 64);
            self.free -= 1;
        }
    }

    fn set_free(&mut self, i: usize) {
        if self.is_used(i) {
            self.bitmap[i / 64] &= !(1 << (i % 64));
            self.free += 1;
        }
    }

    pub fn total_frames(&self) -> usize {
        self.frames
    }

    pub fn free_frames(&self) -> usize {
        self.free
    }

    pub fn alloc(&mut self) -> Option<PhysFrame> {
        let words = self.bitmap.len();
        for step in 0..words {
            let w = (self.hint / 64 + step) % words;
            let word = self.bitmap[w];
            if word != u64::MAX {
                let bit = (!word).trailing_zeros() as usize;
                let i = w * 64 + bit;
                if i >= self.frames {
                    continue;
                }
                self.set_used(i);
                self.hint = i + 1;
                return Some(PhysFrame::containing_address(PhysAddr::new(
                    i as u64 * FRAME,
                )));
            }
        }
        None
    }

    /// Aloca `n` frames fisicamente contíguos (para DMA). Retorna o primeiro.
    pub fn alloc_contiguous(&mut self, n: usize) -> Option<PhysAddr> {
        if n == 0 {
            return None;
        }
        let mut run = 0;
        for i in 1..self.frames {
            if self.is_used(i) {
                run = 0;
                continue;
            }
            run += 1;
            if run == n {
                let first = i + 1 - n;
                for j in first..=i {
                    self.set_used(j);
                }
                return Some(PhysAddr::new(first as u64 * FRAME));
            }
        }
        None
    }

    /// Libera `n` frames contíguos a partir de `start`.
    pub fn dealloc_contiguous(&mut self, start: PhysAddr, n: usize) {
        let first = (start.as_u64() / FRAME) as usize;
        for i in first..(first + n).min(self.frames) {
            self.set_free(i);
        }
        self.hint = self.hint.min(first);
    }

    pub fn dealloc(&mut self, frame: PhysFrame) {
        let i = (frame.start_address().as_u64() / FRAME) as usize;
        if i < self.frames {
            self.set_free(i);
            self.hint = self.hint.min(i);
        }
    }
}

/// Página abaixo de 1 MiB separada no boot para o trampolim das APs (0 = não
/// havia nenhuma livre).
static LOW_FRAME: core::sync::atomic::AtomicU64 = core::sync::atomic::AtomicU64::new(0);

/// Entrega (uma vez) a página baixa separada no boot.
pub fn take_low_frame() -> Option<PhysFrame> {
    match LOW_FRAME.swap(0, core::sync::atomic::Ordering::SeqCst) {
        0 => None,
        a => Some(PhysFrame::containing_address(PhysAddr::new(a))),
    }
}

/// Usado por tarefas e por syscalls: lock que desliga as interrupções.
pub static FRAMES: IrqMutex<Option<BitmapFrameAllocator>> = IrqMutex::new(None);

pub fn init(phys_offset: VirtAddr, regions: &'static MemoryRegions) -> Stats {
    let usable = || {
        regions
            .iter()
            .filter(|r| r.kind == MemoryRegionKind::Usable)
    };

    let max_addr = usable().map(|r| r.end).max().unwrap_or(0);
    let frames = (max_addr / FRAME) as usize;
    let words = frames.div_ceil(64);
    let bytes = (words * 8) as u64;

    // Primeira região utilizável (fora do frame 0) que comporte o bitmap.
    let home = usable()
        .map(|r| (r.start.max(FRAME).next_multiple_of(FRAME), r.end))
        .find(|&(s, e)| e > s && e - s >= bytes)
        .expect("nenhuma região comporta o bitmap de frames")
        .0;

    // SAFETY: [home, home + bytes) é RAM utilizável, ainda não usada por
    // ninguém, acessível pelo mapeamento de memória física.
    let bitmap =
        unsafe { core::slice::from_raw_parts_mut((phys_offset + home).as_mut_ptr::<u64>(), words) };
    bitmap.fill(u64::MAX);

    let mut fa = BitmapFrameAllocator {
        bitmap,
        frames,
        free: 0,
        hint: 0,
    };

    for r in usable() {
        let start = r.start.div_ceil(FRAME);
        let end = r.end / FRAME; // arredonda para baixo
        for i in start..end {
            fa.set_free(i as usize);
        }
    }
    // Frame 0 e os frames do próprio bitmap ficam ocupados.
    fa.set_used(0);
    for i in (home / FRAME)..(home + bytes).div_ceil(FRAME) {
        fa.set_used(i as usize);
    }
    // Uma página abaixo de 1 MiB guardada para o trampolim das CPUs de
    // aplicação (C10e): o alocador entrega os endereços mais baixos primeiro,
    // então depois do boot não sobraria nenhuma. A mais alta livre.
    if let Some(i) = (1..(0x10_0000 / FRAME) as usize)
        .rev()
        .find(|&i| i < fa.frames && !fa.is_used(i))
    {
        fa.set_used(i);
        LOW_FRAME.store(i as u64 * FRAME, core::sync::atomic::Ordering::SeqCst);
    }

    let stats = Stats {
        free_frames: fa.free,
        bitmap_bytes: bytes as usize,
    };
    *FRAMES.lock() = Some(fa);
    stats
}

/// Adaptador para as APIs de paginação do crate `x86_64`.
pub struct GlobalFrames;

// SAFETY: só devolve frames marcados como livres no bitmap, cada um uma vez.
unsafe impl FrameAllocator<Size4KiB> for GlobalFrames {
    fn allocate_frame(&mut self) -> Option<PhysFrame<Size4KiB>> {
        FRAMES.lock().as_mut()?.alloc()
    }
}

impl FrameDeallocator<Size4KiB> for GlobalFrames {
    unsafe fn deallocate_frame(&mut self, frame: PhysFrame<Size4KiB>) {
        if let Some(fa) = FRAMES.lock().as_mut() {
            fa.dealloc(frame);
        }
    }
}

/// Teste usado pelo gate `MM frames`.
pub fn self_test() -> Result<(), &'static str> {
    let mut guard = FRAMES.lock();
    let fa = guard.as_mut().ok_or("alocador não inicializado")?;
    let before = fa.free_frames();
    let a = fa.alloc().ok_or("sem frames livres")?;
    let b = fa.alloc().ok_or("sem frames livres")?;
    if a == b || a.start_address().as_u64() == 0 {
        return Err("frames duplicados ou frame 0 alocado");
    }
    fa.dealloc(a);
    fa.dealloc(b);
    if fa.free_frames() != before {
        return Err("contagem de frames livres inconsistente");
    }
    let c = fa.alloc().ok_or("sem frames após liberar")?;
    fa.dealloc(c);
    Ok(())
}
