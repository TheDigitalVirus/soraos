//! Troca de contexto entre tarefas de kernel.
//!
//! O kernel é compilado para `x86_64-unknown-none` (soft-float, sem SSE), então
//! basta salvar os registradores callee-saved da System V ABI. Os demais já
//! foram salvos pelo chamador (ou pela entrada de interrupção).

use core::arch::naked_asm;

/// Salva o contexto atual em `*old_rsp` e retoma o contexto em `new_rsp`.
///
/// # Safety
/// `new_rsp` deve apontar para uma pilha preparada por [`init_stack`] ou salva
/// por uma chamada anterior a esta função. Chamar com interrupções desligadas.
#[unsafe(naked)]
pub unsafe extern "sysv64" fn switch_context(old_rsp: *mut u64, new_rsp: u64) {
    naked_asm!(
        "push rbx",
        "push rbp",
        "push r12",
        "push r13",
        "push r14",
        "push r15",
        "mov [rdi], rsp",
        "mov rsp, rsi",
        "pop r15",
        "pop r14",
        "pop r13",
        "pop r12",
        "pop rbp",
        "pop rbx",
        "ret",
    )
}

/// Primeira instrução de uma tarefa nova: `r12` = função de entrada,
/// `r13` = argumento.
#[unsafe(naked)]
unsafe extern "sysv64" fn trampoline() -> ! {
    naked_asm!(
        "mov rdi, r12",
        "mov rsi, r13",
        "call {entry}",
        "ud2",
        entry = sym super::task_entry,
    )
}

/// Prepara a pilha de uma tarefa nova para que o primeiro `switch_context`
/// "retorne" para o trampolim. Retorna o `rsp` inicial.
///
/// Layout (endereços crescentes a partir do rsp retornado):
/// `r15 r14 r13=arg r12=entry rbp rbx | ret=trampolim | 0 (retorno falso)`
///
/// # Safety
/// `top` deve ser o topo (exclusivo) de uma pilha mapeada e alinhada a 16.
pub unsafe fn init_stack(top: u64, entry: fn(u64), arg: u64) -> u64 {
    let frame: [u64; 8] = [
        0,                         // r15
        0,                         // r14
        arg,                       // r13
        entry as *const () as u64, // r12
        0,                         // rbp
        0,                         // rbx
        trampoline as *const () as u64,
        0, // endereço de retorno falso do trampolim (alinhamento ABI)
    ];
    let rsp = top - (frame.len() as u64) * 8;
    // SAFETY: [rsp, top) pertence à pilha mapeada, garantido pelo chamador.
    unsafe { core::ptr::copy_nonoverlapping(frame.as_ptr(), rsp as *mut u64, frame.len()) };
    rsp
}
