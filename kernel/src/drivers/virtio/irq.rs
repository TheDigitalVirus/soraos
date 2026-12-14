//! Interrupções dos dispositivos virtio (INTx legado via IOAPIC).
//!
//! - O `virtio-drivers` não programa MSI-X, então os dispositivos usam a linha
//!   INTx que o firmware gravou no registrador 0x3C do PCI.
//! - O handler **não toca nos drivers** (que estão atrás de locks): ele lê
//!   diretamente o registrador ISR de cada dispositivo da linha. Ler o ISR
//!   desarma a interrupção (disparada por nível) e informa o motivo.
//! - Tarefas esperam com [`wait`], que dorme até a IRQ ou até um prazo curto:
//!   se o roteamento falhar, o sistema continua funcionando por polling.
//!
//! Tudo aqui é lock-free (atômicos em tabela fixa) para ser seguro no handler.

use core::sync::atomic::{AtomicBool, AtomicU8, AtomicU64, AtomicUsize, Ordering};

use virtio_drivers::transport::pci::bus::{ConfigurationAccess, DeviceFunction, PciRoot};

use crate::arch::idt::PCI_LINE_VECTORS;
use crate::drivers::pci::PortCam;
use crate::{kprintln, mm, sched};

pub const MAX_DEVICES: usize = 8;
const NO_TASK: usize = usize::MAX;
const NO_LINE: u8 = 0xFF;
/// Tipo de capability virtio para o registrador ISR.
const VIRTIO_PCI_CAP_ISR_CFG: u8 = 3;
const PCI_CAP_ID_VNDR: u8 = 0x09;

struct Slot {
    used: AtomicBool,
    line: AtomicU8,
    isr: AtomicU64,
    pending: AtomicU8,
    waiter: AtomicUsize,
    count: AtomicU64,
}

#[allow(clippy::declare_interior_mutable_const)]
const EMPTY: Slot = Slot {
    used: AtomicBool::new(false),
    line: AtomicU8::new(NO_LINE),
    isr: AtomicU64::new(0),
    pending: AtomicU8::new(0),
    waiter: AtomicUsize::new(NO_TASK),
    count: AtomicU64::new(0),
};

static SLOTS: [Slot; MAX_DEVICES] = [EMPTY; MAX_DEVICES];
/// Linha ISA associada a cada vetor de `PCI_LINE_VECTORS`.
static LINES: [AtomicU8; 4] = [const { AtomicU8::new(NO_LINE) }; 4];

/// Endereço físico do registrador ISR (capability virtio `ISR_CFG`).
fn isr_phys(root: &PciRoot<PortCam>, df: DeviceFunction) -> Option<u64> {
    let cam = PortCam;
    for cap in root.capabilities(df) {
        if cap.id != PCI_CAP_ID_VNDR || (cap.private_header >> 8) as u8 != VIRTIO_PCI_CAP_ISR_CFG {
            continue;
        }
        let bar = (cam.read_word(df, cap.offset + 4) & 0xFF) as u8;
        let offset = cam.read_word(df, cap.offset + 8) as u64;
        if bar > 5 {
            return None;
        }
        // Lê a BAR direto do espaço de configuração (sem dimensionar: o
        // dispositivo já está em uso).
        let low = cam.read_word(df, 0x10 + bar * 4);
        if low & 1 != 0 {
            return None; // BAR de I/O: não suportada aqui
        }
        let mut base = (low & !0xF) as u64;
        if (low >> 1) & 0b11 == 0b10 {
            base |= (cam.read_word(df, 0x10 + bar * 4 + 4) as u64) << 32;
        }
        return Some(base + offset);
    }
    None
}

/// Registra um dispositivo virtio. Retorna o slot, ou `None` se não houver
/// linha de IRQ (o dispositivo então funciona só por polling).
pub fn register(root: &PciRoot<PortCam>, df: DeviceFunction) -> Option<usize> {
    let line = (PortCam.read_word(df, 0x3C) & 0xFF) as u8;
    if line == 0 || line >= 16 {
        return None;
    }
    let isr = mm::paging::map_mmio(isr_phys(root, df)?, 1).ok()?;
    let slot = SLOTS.iter().position(|s| {
        s.used
            .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
            .is_ok()
    })?;
    let s = &SLOTS[slot];
    s.isr.store(isr.as_u64(), Ordering::SeqCst);
    s.line.store(line, Ordering::SeqCst);
    Some(slot)
}

/// Roteia no IOAPIC todas as linhas usadas pelos dispositivos registrados.
/// Retorna as linhas roteadas.
pub fn route_all() -> usize {
    let Some(madt) = crate::arch::acpi::madt() else {
        return 0;
    };
    let mut routed = 0;
    for s in SLOTS.iter().filter(|s| s.used.load(Ordering::SeqCst)) {
        let line = s.line.load(Ordering::SeqCst);
        if LINES.iter().any(|l| l.load(Ordering::SeqCst) == line) {
            continue;
        }
        let Some(k) = LINES
            .iter()
            .position(|l| l.load(Ordering::SeqCst) == NO_LINE)
        else {
            kprintln!("[virtio] linhas de IRQ demais; IRQ {line} fica em polling");
            continue;
        };
        LINES[k].store(line, Ordering::SeqCst);
        // Sem override na MADT, usa o padrão ISA (borda, ativo alto): na pior
        // hipótese perde IRQs (o polling cobre), mas nunca gera tempestade.
        let (gsi, flags) = madt.isa_irq(line);
        if !madt.has_override(line) {
            kprintln!("[virtio] IRQ {line} sem override na MADT; usando borda/ativo alto");
        }
        crate::arch::apic::route_gsi(madt, gsi, flags, PCI_LINE_VECTORS[k]);
        kprintln!(
            "[virtio] IRQ {line} → GSI {gsi} → vetor {}",
            PCI_LINE_VECTORS[k]
        );
        routed += 1;
    }
    routed
}

/// Handler da linha `k` (contexto de interrupção).
pub fn on_line(k: usize) {
    let line = LINES[k].load(Ordering::Relaxed);
    for s in SLOTS.iter() {
        if !s.used.load(Ordering::Relaxed) || s.line.load(Ordering::Relaxed) != line {
            continue;
        }
        let isr = s.isr.load(Ordering::Relaxed) as *const u8;
        // SAFETY: endereço do ISR mapeado sem cache em `register`; a leitura
        // limpa o ISR e desarma a interrupção do dispositivo.
        let status = unsafe { core::ptr::read_volatile(isr) };
        if status != 0 {
            s.pending.fetch_or(status, Ordering::SeqCst);
            s.count.fetch_add(1, Ordering::Relaxed);
            let w = s.waiter.load(Ordering::SeqCst);
            if w != NO_TASK {
                sched::wake(w);
            }
        }
    }
}

/// Espera uma interrupção do dispositivo `slot` por até `max_ticks`.
/// Retorna se houve interrupção. Sem slot, só dorme (polling).
pub fn wait(slot: Option<usize>, max_ticks: u64) -> bool {
    let Some(slot) = slot else {
        sched::sleep_ticks(max_ticks);
        return false;
    };
    let s = &SLOTS[slot];
    s.waiter.store(sched::current(), Ordering::SeqCst);
    sched::sleep_if(max_ticks, || s.pending.load(Ordering::SeqCst) == 0);
    s.waiter.store(NO_TASK, Ordering::SeqCst);
    s.pending.swap(0, Ordering::SeqCst) != 0
}

/// Interrupções recebidas pelo dispositivo `slot`.
pub fn count(slot: Option<usize>) -> u64 {
    slot.map_or(0, |s| SLOTS[s].count.load(Ordering::Relaxed))
}
