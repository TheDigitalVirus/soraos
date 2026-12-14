//! Entrada de syscalls por `int 0x80` (C5d-1).
//!
//! Escolhido em vez de `syscall`/`sysret` por simplicidade: a CPU troca para a
//! pilha RSP0 da TSS e empilha o contexto completo, sem `swapgs` nem MSRs.
//!
//! ABI: `rax` = número, `rdi`, `rsi`, `rdx` = argumentos, retorno em `rax`.
//! Números em `crate::process::syscall`.

use core::arch::naked_asm;

/// Registradores salvos na entrada (ordem inversa dos `push`), seguidos do
/// quadro que a CPU empilha.
#[repr(C)]
#[derive(Debug)]
pub struct Regs {
    pub r15: u64,
    pub r14: u64,
    pub r13: u64,
    pub r12: u64,
    pub r11: u64,
    pub r10: u64,
    pub r9: u64,
    pub r8: u64,
    pub rbp: u64,
    pub rdi: u64,
    pub rsi: u64,
    pub rdx: u64,
    pub rcx: u64,
    pub rbx: u64,
    pub rax: u64,
    // empilhado pela CPU
    pub rip: u64,
    pub cs: u64,
    pub rflags: u64,
    pub rsp: u64,
    pub ss: u64,
}

/// Handler do vetor 0x80 (DPL 3). Salva todos os registradores de uso geral,
/// chama `dispatch(&mut Regs)` e volta com `iretq`.
#[unsafe(naked)]
pub unsafe extern "sysv64" fn int80_entry() {
    naked_asm!(
        "push rax",
        "push rbx",
        "push rcx",
        "push rdx",
        "push rsi",
        "push rdi",
        "push rbp",
        "push r8",
        "push r9",
        "push r10",
        "push r11",
        "push r12",
        "push r13",
        "push r14",
        "push r15",
        // 5 palavras da CPU + 15 nossas = 160 bytes: rsp fica alinhado a 16.
        "mov rdi, rsp",
        "call {dispatch}",
        "pop r15",
        "pop r14",
        "pop r13",
        "pop r12",
        "pop r11",
        "pop r10",
        "pop r9",
        "pop r8",
        "pop rbp",
        "pop rdi",
        "pop rsi",
        "pop rdx",
        "pop rcx",
        "pop rbx",
        "pop rax",
        "iretq",
        dispatch = sym dispatch,
    )
}

extern "sysv64" fn dispatch(regs: &mut Regs) {
    regs.rax = crate::process::syscall::handle(regs) as u64;
}

/// Primeira entrada em ring 3: monta o quadro de `iretq` e salta.
///
/// # Safety
/// `rip`/`rsp` precisam estar mapeados com permissão de usuário no espaço de
/// endereçamento ativo; `cs`/`ss` devem ser seletores de ring 3 válidos.
#[unsafe(naked)]
pub unsafe extern "sysv64" fn enter_user(rip: u64, rsp: u64, cs: u64, ss: u64) -> ! {
    naked_asm!(
        "push rcx",   // ss
        "push rsi",   // rsp
        "push 0x202", // rflags: IF ligado
        "push rdx",   // cs
        "push rdi",   // rip
        // não vaza valores do kernel para o processo
        "xor eax, eax",
        "xor ebx, ebx",
        "xor ecx, ecx",
        "xor edx, edx",
        "xor esi, esi",
        "xor edi, edi",
        "xor ebp, ebp",
        "xor r8d, r8d",
        "xor r9d, r9d",
        "xor r10d, r10d",
        "xor r11d, r11d",
        "xor r12d, r12d",
        "xor r13d, r13d",
        "xor r14d, r14d",
        "xor r15d, r15d",
        "iretq",
    )
}
