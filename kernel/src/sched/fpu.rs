//! Estado de ponto flutuante/SSE por tarefa (W1).
//!
//! O kernel é soft-float e nunca toca nos registradores XMM, mas o código AOT do wasmtime em
//! ring 3 (hard-float) usa SSE à vontade. Então cada tarefa ganha uma área `FXSAVE` (512 bytes):
//! salva antes de sair da CPU e restaurada ao entrar (`finish_switch`, que roda em toda entrada,
//! inclusive na primeira).

use core::arch::asm;
use core::cell::UnsafeCell;

use super::MAX_TASKS;

#[repr(C, align(16))]
struct Area(UnsafeCell<[u8; 512]>);

// SAFETY: cada área só é lida/escrita pela CPU que roda (ou está tirando/pondo) a tarefa dona;
// `ON_CPU` garante que uma tarefa não está em duas CPUs ao mesmo tempo.
unsafe impl Sync for Area {}

/// Estado inicial pós-`fninit`: FCW = 0x037F, MXCSR = 0x1F80 (tudo mascarado), resto zerado.
const fn initial() -> [u8; 512] {
    let mut a = [0u8; 512];
    a[0] = 0x7F;
    a[1] = 0x03;
    a[24] = 0x80;
    a[25] = 0x1F;
    a
}

static AREAS: [Area; MAX_TASKS] = [const { Area(UnsafeCell::new(initial())) }; MAX_TASKS];

/// Tarefa nova (ou slot reaproveitado): começa com o estado inicial.
pub fn reset(id: usize) {
    // SAFETY: a tarefa ainda não rodou; ninguém mais usa a área.
    unsafe { *AREAS[id].0.get() = initial() };
}

/// Salva o estado da CPU atual na área de `id` (tarefa que está saindo).
///
/// # Safety
/// `id` é a tarefa que roda nesta CPU; CR0.EM = 0 (ver `cpu::enable_fpu`).
pub unsafe fn save(id: usize) {
    // SAFETY: área alinhada a 16, 512 bytes, exclusiva desta tarefa.
    unsafe { asm!("fxsave64 [{}]", in(reg) AREAS[id].0.get(), options(nostack)) };
}

/// Restaura o estado de `id` na CPU atual (tarefa que está entrando).
///
/// # Safety
/// Como [`save`]; a área tem um estado válido (inicial ou salvo).
pub unsafe fn restore(id: usize) {
    // SAFETY: idem.
    unsafe { asm!("fxrstor64 [{}]", in(reg) AREAS[id].0.get(), options(nostack)) };
}
