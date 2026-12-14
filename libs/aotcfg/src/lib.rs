//! Configuração do wasmtime compartilhada entre quem compila o `.cwasm` (xtask, no host) e quem
//! o carrega (runtime de ring 3). O wasmtime recusa um `.cwasm` cujas opções de memória/traps
//! diferem das do `Engine`, então as duas pontas **têm** que partir desta função.
#![no_std]

use wasmtime::Config;

/// Reserva de endereços de cada memória linear (= `MEMORY_LIMIT` do `sora-appvm`). Só reserva: os frames
/// vêm de `mem_protect` à medida que a memória cresce.
pub const MEMORY_RESERVATION: u64 = 64 * 1024 * 1024;

/// Triplo do alvo do runtime de ring 3.
pub const TARGET: &str = "x86_64-unknown-none";

/// CPU de base (x86-64 com SSE2): o wasmtime sem `std` só enxerga as `target_feature` do
/// binário, então um `.cwasm` com SSE4 exigiria compilar o runtime com elas e o QEMU/PC ter a CPU.
pub fn config() -> Config {
    let mut c = Config::new();
    // Sem tratador de sinais: bounds check explícito e traps por chamada (nada de página de guarda).
    // A memória linear é reservada inteira, sem guarda, e libera páginas ao crescer.
    c.signals_based_traps(false);
    c.memory_reservation(MEMORY_RESERVATION);
    c.memory_may_move(false);
    // Combustível: limita laços longos (época não serve: não há quem a incremente em ring 3 sem threads).
    c.consume_fuel(true);
    c.memory_guard_size(0);
    c.memory_reservation_for_growth(0);
    c.guard_before_linear_memory(false);
    // SAFETY: o runtime de ring 3 é compilado com ABI de ponto flutuante em hardware (alvo próprio com
    // SSE2, `user/aot/target-spec`) e o kernel salva o estado SSE por tarefa. O wasmtime não tem como
    // detectar isso sozinho.
    unsafe { c.x86_float_abi_ok(true) };
    c
}
