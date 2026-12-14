//! LAPIC (timer, EOI) e IOAPIC (roteamento de IRQs), com o 8259 desligado.
//!
//! O timer do LAPIC é calibrado contra o canal 2 do PIT (8254) e programado
//! em modo periódico a `HZ` interrupções por segundo.

use core::sync::atomic::{AtomicU8, AtomicU64, Ordering};

use spin::Once;
use x86_64::VirtAddr;

use super::acpi::Madt;
use super::idt::{SPURIOUS_VECTOR, TIMER_VECTOR};
use super::port::{inb, io_wait, outb};
use crate::mm;

// Registradores do LAPIC (offsets em bytes).
const LAPIC_ID: usize = 0x20;
const LAPIC_EOI: usize = 0xB0;
const LAPIC_SVR: usize = 0xF0;
const LAPIC_LVT_TIMER: usize = 0x320;
const LAPIC_TIMER_INITIAL: usize = 0x380;
const LAPIC_TIMER_CURRENT: usize = 0x390;
const LAPIC_TIMER_DIVIDE: usize = 0x3E0;

const TIMER_PERIODIC: u32 = 1 << 17;
const LVT_MASKED: u32 = 1 << 16;

/// Frequência do tick do sistema (interrupções do timer por segundo).
pub const HZ: u64 = 100;
/// Duração de um tick em milissegundos.
pub const TICK_MS: u64 = 1000 / HZ;

static LAPIC: Once<VirtAddr> = Once::new();
static TICKS: AtomicU64 = AtomicU64::new(0);
/// APIC id do BSP: só ele conta os ticks do sistema e recebe as IRQs.
static BSP_ID: AtomicU8 = AtomicU8::new(0);
/// Contagens do timer do LAPIC (divisor 16) por tick, medidas na calibração.
static COUNTS_PER_TICK: Once<u32> = Once::new();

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
    BSP_ID.store(local_apic_id(), Ordering::SeqCst);

    // Habilita o LAPIC com o vetor espúrio.
    lapic_write(LAPIC_SVR, 0x100 | SPURIOUS_VECTOR as u32);

    // Timer: calibra contra o PIT e programa periódico a HZ.
    let per_10ms = calibrate_with_pit()?;
    let per_tick = (per_10ms as u64 * TICK_MS / 10) as u32;
    if per_tick == 0 {
        return Err("calibração do timer resultou em zero");
    }
    COUNTS_PER_TICK.call_once(|| per_tick);
    lapic_write(LAPIC_TIMER_DIVIDE, 0x3);
    lapic_write(LAPIC_LVT_TIMER, TIMER_VECTOR as u32 | TIMER_PERIODIC);
    lapic_write(LAPIC_TIMER_INITIAL, per_tick);
    Ok(())
}

/// Contagens do LAPIC por tick (para o gate `APIC calibrated` e diagnóstico).
pub fn counts_per_tick() -> u32 {
    COUNTS_PER_TICK.get().copied().unwrap_or(0)
}

/// Mede quantas contagens o timer do LAPIC (divisor 16) avança em 10 ms,
/// usando o canal 2 do PIT em modo 0 como referência.
fn calibrate_with_pit() -> Result<u32, &'static str> {
    const PIT_HZ: u32 = 1_193_182;
    const COUNT_10MS: u16 = (PIT_HZ / 100) as u16;
    const SPINS: u64 = 500_000_000;

    lapic_write(LAPIC_TIMER_DIVIDE, 0x3);
    lapic_write(LAPIC_LVT_TIMER, LVT_MASKED | TIMER_VECTOR as u32);

    // SAFETY: programação padrão do canal 2 do 8254 via porta 0x61 (gate) e
    // 0x42/0x43; o alto-falante fica desligado (bit 1 = 0).
    unsafe {
        let ctrl = inb(0x61) & !0b11;
        outb(0x61, ctrl); // gate baixo
        outb(0x43, 0b1011_0000); // canal 2, lo/hi, modo 0, binário
        outb(0x42, (COUNT_10MS & 0xFF) as u8);
        outb(0x42, (COUNT_10MS >> 8) as u8);

        lapic_write(LAPIC_TIMER_INITIAL, u32::MAX);
        outb(0x61, ctrl | 1); // gate alto: começa a contar

        let mut done = false;
        for _ in 0..SPINS {
            if inb(0x61) & 0x20 != 0 {
                done = true;
                break;
            }
            core::hint::spin_loop();
        }
        let elapsed = u32::MAX - lapic_read(LAPIC_TIMER_CURRENT);
        lapic_write(LAPIC_TIMER_INITIAL, 0);
        outb(0x61, ctrl);
        if !done {
            return Err("PIT não sinalizou o fim da contagem");
        }
        Ok(elapsed)
    }
}

const LAPIC_TPR: usize = 0x80;
const LAPIC_ICR_LOW: usize = 0x300;
const LAPIC_ICR_HIGH: usize = 0x310;
const ICR_PENDING: u32 = 1 << 12;

/// Liga o LAPIC de uma CPU de aplicação (C10e): vetor espúrio, prioridade 0,
/// timer mascarado até o escalonador da CPU começar ([`start_timer`]).
pub fn init_ap() {
    lapic_write(LAPIC_TPR, 0);
    lapic_write(LAPIC_SVR, 0x100 | SPURIOUS_VECTOR as u32);
    lapic_write(LAPIC_LVT_TIMER, LVT_MASKED | TIMER_VECTOR as u32);
}

/// Timer periódico desta CPU a `HZ`, com a calibração do BSP (C10e-2: o
/// barramento do LAPIC é o mesmo em todas as CPUs).
pub fn start_timer() {
    let per_tick = counts_per_tick();
    if per_tick == 0 {
        return;
    }
    lapic_write(LAPIC_TIMER_DIVIDE, 0x3);
    lapic_write(LAPIC_LVT_TIMER, TIMER_VECTOR as u32 | TIMER_PERIODIC);
    lapic_write(LAPIC_TIMER_INITIAL, per_tick);
}

/// O LAPIC já foi mapeado (`init`)?
pub fn ready() -> bool {
    LAPIC.get().is_some()
}

/// Esta CPU é o BSP?
pub fn is_bsp() -> bool {
    !ready() || local_apic_id() == BSP_ID.load(Ordering::Relaxed)
}

/// Envia um IPI pelo ICR e espera a entrega. `false` se não saiu a tempo.
fn send_ipi(apic_id: u8, low: u32) -> bool {
    lapic_write(LAPIC_ICR_HIGH, (apic_id as u32) << 24);
    lapic_write(LAPIC_ICR_LOW, low);
    for _ in 0..1_000_000 {
        if lapic_read(LAPIC_ICR_LOW) & ICR_PENDING == 0 {
            return true;
        }
        core::hint::spin_loop();
    }
    false
}

/// INIT (nível assert) para a CPU `apic_id`.
pub fn send_init(apic_id: u8) -> bool {
    send_ipi(apic_id, 0x0000_4500)
}

/// STARTUP: a CPU começa em modo real em `vector * 4096`.
pub fn send_sipi(apic_id: u8, vector: u8) -> bool {
    send_ipi(apic_id, 0x0000_4600 | vector as u32)
}

pub fn local_apic_id() -> u8 {
    (lapic_read(LAPIC_ID) >> 24) as u8
}

pub fn eoi() {
    lapic_write(LAPIC_EOI, 0);
}

/// Chamado pelo handler do timer (com interrupções desligadas). Só o tick do
/// BSP avança o relógio do sistema; retorna `(ticks, é o BSP)`.
pub fn on_timer_tick() -> (u64, bool) {
    if is_bsp() {
        (TICKS.fetch_add(1, Ordering::Relaxed) + 1, true)
    } else {
        (TICKS.load(Ordering::Relaxed), false)
    }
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

/// Roteia uma IRQ ISA (0–15) para `vector` no LAPIC do BSP,
/// com polaridade/disparo do override da MADT (padrão ISA: borda, ativo alto).
pub fn route_isa_irq(madt: &Madt, irq: u8, vector: u8) {
    let (gsi, flags) = madt.isa_irq(irq);
    route_gsi(madt, gsi, flags, vector);
}

/// Roteia um GSI para `vector`. `flags` no formato MPS INTI da MADT.
pub fn route_gsi(madt: &Madt, gsi: u32, flags: u16, vector: u8) {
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
    // Sempre para o BSP (o código que roteia pode estar em qualquer CPU).
    let high = (BSP_ID.load(Ordering::Relaxed) as u32) << 24;

    let index = gsi - ioapic.gsi_base;
    ioapic_write(base, 0x10 + index * 2 + 1, high);
    ioapic_write(base, 0x10 + index * 2, low);
}
