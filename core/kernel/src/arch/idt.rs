//! IDT: exceções da CPU e vetores de IRQ.
//!
//! Vetores:
//!   0–31   exceções
//!   32     timer do LAPIC
//!   33     teclado PS/2 (IRQ 1 via IOAPIC)
//!   0xFF   interrupção espúria do LAPIC

use core::sync::atomic::{AtomicU64, Ordering};

use spin::Lazy;
use x86_64::registers::control::Cr2;
use x86_64::structures::idt::{InterruptDescriptorTable, InterruptStackFrame, PageFaultErrorCode};

use super::gdt::DOUBLE_FAULT_IST_INDEX;
use crate::kprintln;

pub const TIMER_VECTOR: u8 = 32;
pub const KEYBOARD_VECTOR: u8 = 33;
pub const SPURIOUS_VECTOR: u8 = 0xFF;

static BREAKPOINTS: AtomicU64 = AtomicU64::new(0);

static IDT: Lazy<InterruptDescriptorTable> = Lazy::new(|| {
    let mut idt = InterruptDescriptorTable::new();
    idt.breakpoint.set_handler_fn(breakpoint);
    idt.invalid_opcode.set_handler_fn(invalid_opcode);
    idt.general_protection_fault
        .set_handler_fn(general_protection);
    idt.page_fault.set_handler_fn(page_fault);
    // SAFETY: o índice IST foi configurado na TSS em `gdt::init`, que roda antes.
    unsafe {
        idt.double_fault
            .set_handler_fn(double_fault)
            .set_stack_index(DOUBLE_FAULT_IST_INDEX);
    }
    idt[TIMER_VECTOR].set_handler_fn(timer);
    idt[KEYBOARD_VECTOR].set_handler_fn(keyboard);
    idt[SPURIOUS_VECTOR].set_handler_fn(spurious);
    idt
});

pub fn init() {
    IDT.load();
}

/// Quantas vezes o handler de #BP rodou (usado pelo gate `INT breakpoint`).
pub fn breakpoints() -> u64 {
    BREAKPOINTS.load(Ordering::SeqCst)
}

// --- Exceções ---------------------------------------------------------------

extern "x86-interrupt" fn breakpoint(_frame: InterruptStackFrame) {
    BREAKPOINTS.fetch_add(1, Ordering::SeqCst);
}

extern "x86-interrupt" fn invalid_opcode(frame: InterruptStackFrame) {
    panic!("#UD instrução inválida\n{frame:#?}");
}

extern "x86-interrupt" fn general_protection(frame: InterruptStackFrame, code: u64) {
    panic!("#GP proteção geral (código {code:#x})\n{frame:#?}");
}

extern "x86-interrupt" fn page_fault(frame: InterruptStackFrame, code: PageFaultErrorCode) {
    let addr = Cr2::read_raw();
    if let Some(slot) = crate::sched::stack::guard_slot(addr) {
        panic!(
            "#PF estouro de pilha da tarefa {slot} ({}) em {addr:#x}\n{frame:#?}",
            crate::sched::task_name(slot)
        );
    }
    panic!("#PF falha de página em {addr:#x} ({code:?})\n{frame:#?}");
}

extern "x86-interrupt" fn double_fault(frame: InterruptStackFrame, _code: u64) -> ! {
    // Um estouro de pilha vira #DF (a CPU não consegue empilhar o #PF);
    // CR2 ainda guarda o endereço da falha original.
    let addr = Cr2::read_raw();
    if let Some(slot) = crate::sched::stack::guard_slot(addr) {
        panic!(
            "#DF estouro de pilha da tarefa {slot} ({}) em {addr:#x}\n{frame:#?}",
            crate::sched::task_name(slot)
        );
    }
    panic!("#DF double fault (CR2={addr:#x})\n{frame:#?}");
}

// --- IRQs -------------------------------------------------------------------

extern "x86-interrupt" fn timer(_frame: InterruptStackFrame) {
    let now = super::apic::on_timer_tick();
    // EOI antes de trocar de tarefa: senão o LAPIC segura novos ticks até a
    // tarefa interrompida voltar a rodar.
    super::apic::eoi();
    crate::sched::on_tick(now);
}

extern "x86-interrupt" fn keyboard(_frame: InterruptStackFrame) {
    crate::drivers::ps2::on_irq();
    super::apic::eoi();
}

extern "x86-interrupt" fn spurious(_frame: InterruptStackFrame) {
    // Interrupção espúria: o LAPIC não espera EOI.
    kprintln!("[apic] interrupção espúria");
}
