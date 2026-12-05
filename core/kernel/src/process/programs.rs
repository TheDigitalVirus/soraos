//! Programas de teste de ring 3, em código de máquina x86-64 escrito à mão.
//!
//! Servem para os gates da C5d-1, antes de existir carregador ELF (C5d-2).
//! Todos são carregados em `USER_CODE`.

use alloc::vec::Vec;

/// `log("Olá do Ring 3!")` e `exit(42)`.
pub fn hello() -> Vec<u8> {
    const MSG: &[u8] = "Olá do Ring 3!".as_bytes();
    let mut code = Vec::new();
    code.extend_from_slice(&[0x48, 0x8D, 0x3D, 0x17, 0x00, 0x00, 0x00]); // lea rdi, [rip+0x17] → MSG
    code.push(0xBE); // mov esi, len
    code.extend_from_slice(&(MSG.len() as u32).to_le_bytes());
    code.extend_from_slice(&[0xB8, 0x01, 0x00, 0x00, 0x00]); // mov eax, SYS_LOG
    code.extend_from_slice(&[0xCD, 0x80]); // int 0x80
    code.extend_from_slice(&[0xBF, 0x2A, 0x00, 0x00, 0x00]); // mov edi, 42
    code.extend_from_slice(&[0x31, 0xC0]); // xor eax, eax  (SYS_EXIT)
    code.extend_from_slice(&[0xCD, 0x80]); // int 0x80
    code.extend_from_slice(&[0x0F, 0x0B]); // ud2 (não deve chegar aqui)
    debug_assert_eq!(code.len(), 30, "o deslocamento do lea assume MSG em 30");
    code.extend_from_slice(MSG);
    code
}

/// Lê um endereço do kernel → #PF em ring 3.
pub fn fault_memory() -> Vec<u8> {
    let mut code = vec![0x48, 0xA1]; // movabs rax, [imm64]
    code.extend_from_slice(&0xFFFF_8000_0000_0000u64.to_le_bytes());
    code.extend_from_slice(&[0x0F, 0x0B]); // ud2
    code
}

/// Instrução privilegiada (`cli`) → #GP em ring 3.
pub fn fault_privileged() -> Vec<u8> {
    vec![0xFA, 0x0F, 0x0B] // cli; ud2
}

/// Chama `input_poll` (sem a capability `input`) e sai com o retorno: o
/// kernel deve recusar (código -1) mesmo sem runtime no meio.
pub fn input_poll_denied() -> Vec<u8> {
    vec![
        0xB8, 0x0C, 0x00, 0x00, 0x00, // mov eax, 12 (input_poll)
        0x31, 0xFF, //                   xor edi, edi
        0xCD, 0x80, //                   int 0x80
        0x48, 0x89, 0xC7, //             mov rdi, rax
        0x31, 0xC0, //                   xor eax, eax (exit)
        0xCD, 0x80, //                   int 0x80
        0xEB, 0xFE, //                   jmp $
    ]
}

/// Põe um `ret` na pilha e chama a pilha (W^X, C10d): com NX na pilha, #PF
/// na busca da instrução; sem NX, voltaria e sairia com código 0.
pub fn exec_stack() -> Vec<u8> {
    vec![
        0x6A, 0xC3, //       push -61 (o byte em [rsp] é 0xC3 = ret)
        0xFF, 0xD4, //       call rsp
        0x31, 0xFF, //       xor edi, edi
        0x31, 0xC0, //       xor eax, eax (exit 0)
        0xCD, 0x80, //       int 0x80
        0x0F, 0x0B, //       ud2
    ]
}

/// Laço infinito sem syscalls: só sai por preempção.
pub fn spin() -> Vec<u8> {
    vec![0xEB, 0xFE] // jmp $
}

use alloc::vec;
