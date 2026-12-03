//! LAPIC (timer, EOI) e IOAPIC (roteamento de IRQs), com o 8259 desligado.
//!
//! O timer do LAPIC ainda não é calibrado (a frequência real depende da CPU).
//! A calibração com PIT/HPET entra na fase C2, junto com o escalonador.

use core::sync::atomic::{AtomicU64, Ordering};

use spin::Once;
use x86_64::VirtAddr;

use super::acpi::Madt;
use super::idt::{SPURIOUS_VECTOR, TIMER_VECTOR};
use super::port::{io_wait, outb};
use crate::mm;

// Registradores do LAPIC (offsets em bytes).
const LAPIC_ID: usize = 0x20;
const LAPIC_EOI: usize = 0xB0;
const LAPIC_SVR: usize = 0xF0;
const LAPIC_LVT_TIMER: usize = 0x320;
const LAPIC_TIMER_INITIAL: usize = 0x380;
const LAPIC_TIMER_DIVIDE: usize = 0x3E0;

const TIMER_PERIODIC: u32 = 1 << 17;
const TIMER_INITIAL_COUNT: u32 = 0x0010_0000;

static LAPIC: Once<VirtAddr> = Once::new();
static TICKS: AtomicU64 = AtomicU64::new(0);

fn lapic_read(reg: usize) -> u32 {
    let base = *LAPIC.get().expect("LAPIC não inicializado");
    // SAFETY: `base` é o MMIO do LAPIC mapeado sem cache por `apic::init`.
    unsafe { core::ptr::read_volatile((base + reg as u64).as_ptr::<u32>()) }
}

fn lapic_write(reg: usize, value: u32) {
    let base = *LAPIC.get().expect("LAPIC não inicializado");
    // SAFETY: idem.
    unsafe { core::ptr::write_volatile((base + reg as u64).as_mut_ptr::<u32>(), value) }
}

/// Remapeia o 8259 para 0x20–0x2F (fora das exceções) e mascara todas as IRQs.
fn disable_legacy_pic() {
    // SAFETY: sequência de inicialização padrão do 8259 (ICW1–ICW4) + máscara total.
    unsafe {
        outb(0x20, 0x11);
        io_wait();
        outb(0xA0, 0x11);
        io_wait();
        outb(0x21, 0x20);
        io_wait();
        outb(0xA1, 0x28);
        io_wait();
        outb(0x21, 4);
        io_wait();
        outb(0xA1, 2);
        io_wait();
        outb(0x21, 1);
        io_wait();
        outb(0xA1, 1);
        io_wait();
        outb(0x21, 0xFF);
        outb(0xA1, 0xFF);
    }
}

pub fn init(madt: &Madt) -> Result<(), &'static str> {
    disable_legacy_pic();

    let base = mm::paging::map_mmio(madt.local_apic_addr, 4096)
        .map_err(|_| "não foi possível mapear o LAPIC")?;
    LAPIC.call_once(|| base);

    // Habilita o LAPIC com o vetor espúrio.
    lapic_write(LAPIC_SVR, 0x100 | SPURIOUS_VECTOR as u32);

    // Timer periódico, divisor 16.
    lapic_write(LAPIC_TIMER_DIVIDE, 0x3);
    lapic_write(LAPIC_LVT_TIMER, TIMER_VECTOR as u32 | TIMER_PERIODIC);
    lapic_write(LAPIC_TIMER_INITIAL, TIMER_INITIAL_COUNT);
    Ok(())
}

pub fn local_apic_id() -> u8 {
    (lapic_read(LAPIC_ID) >> 24) as u8
}

pub fn eoi() {
    lapic_write(LAPIC_EOI, 0);
}

pub fn on_timer_tick() {
    TICKS.fetch_add(1, Ordering::Relaxed);
}

pub fn ticks() -> u64 {
    TICKS.load(Ordering::Relaxed)
}

/// Espera até `n` ticks com um limite de iterações (sem `hlt`, para não
/// travar se o timer não funcionar). Retorna se os ticks chegaram.
pub fn wait_ticks(n: u64, max_spins: u64) -> bool {
    let start = ticks();
    for _ in 0..max_spins {
        if ticks() - start >= n {
            return true;
        }
        core::hint::spin_loop();
    }
    false
}

// --- IOAPIC -----------------------------------------------------------------

const IOREGSEL: u64 = 0x00;
const IOWIN: u64 = 0x10;

fn ioapic_write(base: VirtAddr, reg: u32, value: u32) {
    // SAFETY: `base` é o MMIO de um IOAPIC mapeado sem cache.
    unsafe {
        core::ptr::write_volatile((base + IOREGSEL).as_mut_ptr::<u32>(), reg);
        core::ptr::write_volatile((base + IOWIN).as_mut_ptr::<u32>(), value);
    }
}

/// Roteia uma IRQ ISA (0–15) para `vector` no LAPIC deste processador.
pub fn route_isa_irq(madt: &Madt, irq: u8, vector: u8) {
    let (gsi, flags) = madt.isa_irq(irq);
    let Some(ioapic) = madt
        .io_apics
        .iter()
        .filter(|a| a.gsi_base <= gsi)
        .max_by_key(|a| a.gsi_base)
    else {
        crate::kprintln!("[ioapic] nenhum IOAPIC atende o GSI {gsi}");
        return;
    };
    let Ok(base) = mm::paging::map_mmio(ioapic.addr, 4096) else {
        crate::kprintln!("[ioapic] falha ao mapear {:#x}", ioapic.addr);
        return;
    };

    // Polaridade/disparo vindos do override (padrão ISA: ativo alto, borda).
    let mut low = vector as u32;
    if flags & 0b11 == 0b11 {
        low |= 1 << 13; // ativo baixo
    }
    if (flags >> 2) & 0b11 == 0b11 {
        low |= 1 << 15; // nível
    }
    let high = (local_apic_id() as u32) << 24;

    let index = gsi - ioapic.gsi_base;
    ioapic_write(base, 0x10 + index * 2 + 1, high);
    ioapic_write(base, 0x10 + index * 2, low);
}
