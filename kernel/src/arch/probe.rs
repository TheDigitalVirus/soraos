//! Sondas de memória com recuperação de falha (para autotestes de proteção).
//!
//! `probe_read`/`probe_exec` tentam ler/executar um endereço. Se a CPU gerar
//! #PF, o handler (`fixup`) desvia para um ponto de recuperação e a sonda
//! retorna "bloqueado" em vez de o kernel entrar em pânico. Só funciona
//! enquanto `ACTIVE` estiver ligado, para não mascarar falhas reais.

use core::arch::naked_asm;
use core::sync::atomic::{AtomicBool, Ordering};

use x86_64::VirtAddr;
use x86_64::structures::idt::InterruptStackFrame;

static ACTIVE: AtomicBool = AtomicBool::new(false);

unsafe extern "C" {
    static soraos_probe_read_insn: u8;
    static soraos_probe_read_fixup: u8;
    static soraos_probe_exec_fixup: u8;
}

/// Lê 8 bytes de `addr` em `*out`. Retorna 0 se leu, 1 se falhou.
#[unsafe(naked)]
unsafe extern "sysv64" fn probe_read_raw(addr: u64, out: *mut u64) -> u64 {
    naked_asm!(
        "xor eax, eax",
        ".globl soraos_probe_read_insn",
        "soraos_probe_read_insn:",
        "mov rcx, [rdi]",
        "mov [rsi], rcx",
        "ret",
        ".globl soraos_probe_read_fixup",
        "soraos_probe_read_fixup:",
        "mov eax, 1",
        "ret",
    )
}

/// Chama `addr` (que deve conter `ret`). Retorna 0 se executou, 1 se falhou.
#[unsafe(naked)]
unsafe extern "sysv64" fn probe_exec_raw(addr: u64) -> u64 {
    naked_asm!(
        "xor eax, eax",
        "call rdi",
        "ret",
        // Recuperação: a falha aconteceu na busca da instrução em `addr`; o
        // endereço de retorno do `call` está no topo da pilha.
        ".globl soraos_probe_exec_fixup",
        "soraos_probe_exec_fixup:",
        "mov eax, 1",
        "ret",
    )
}

fn sym(s: &u8) -> u64 {
    s as *const u8 as u64
}

/// `true` se a leitura foi **bloqueada**.
pub fn read_blocked(addr: u64) -> bool {
    let mut out = 0u64;
    ACTIVE.store(true, Ordering::SeqCst);
    // SAFETY: uma falha é recuperada por `fixup`; sem falha, lê 8 bytes.
    let r = unsafe { probe_read_raw(addr, &mut out) };
    ACTIVE.store(false, Ordering::SeqCst);
    r != 0
}

/// `true` se a execução foi **bloqueada**. A página deve conter `ret` (0xC3).
pub fn exec_blocked(addr: u64) -> bool {
    ACTIVE.store(true, Ordering::SeqCst);
    // SAFETY: uma falha é recuperada por `fixup`; sem falha, executa `ret`.
    let r = unsafe { probe_exec_raw(addr) };
    ACTIVE.store(false, Ordering::SeqCst);
    r != 0
}

/// Chamado pelo handler de #PF (falha em ring 0). Se a falha veio de uma
/// sonda ativa, ajusta o RIP para a recuperação e retorna `true`.
pub fn fixup(frame: &mut InterruptStackFrame) -> bool {
    if !ACTIVE.load(Ordering::SeqCst) {
        return false;
    }
    let rip = frame.instruction_pointer.as_u64();
    // SAFETY: símbolos definidos nos `naked_asm!` acima.
    let (read_insn, read_fix, exec_fix) = unsafe {
        (
            sym(&soraos_probe_read_insn),
            sym(&soraos_probe_read_fixup),
            sym(&soraos_probe_exec_fixup),
        )
    };
    let target = if rip == read_insn {
        read_fix
    } else if rip < 0x0000_8000_0000_0000 {
        // Busca de instrução numa página de usuário (sonda de execução).
        exec_fix
    } else {
        return false;
    };
    // SAFETY: redireciona para código de recuperação nesta mesma pilha.
    unsafe {
        frame
            .as_mut()
            .update(|f| f.instruction_pointer = VirtAddr::new(target));
    }
    true
}
