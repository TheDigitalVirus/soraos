//! Syscalls cruas. Entrada por `int 0x80`: número em `rax`, argumentos em `rdi`, `rsi`, `rdx`,
//! `r10`, `r8`; resultado em `rax` (negativo = erro). Números em [`sora_abi::syscall`].
//! Prefira os módulos tipados.

/// Chama o kernel. Argumentos não usados vão zerados.
///
/// # Safety
/// Várias syscalls leem ou escrevem na memória apontada pelos argumentos, ou desfazem
/// mapeamentos: quem chama garante que ponteiros e tamanhos valem para aquela chamada.
#[cfg(all(target_arch = "x86_64", target_os = "none"))]
#[inline]
pub unsafe fn syscall(n: u64, a: [u64; 5]) -> i64 {
    let ret: i64;
    // SAFETY: `int 0x80` entra no kernel, que valida os argumentos e preserva todos os
    // registradores exceto `rax`; os ponteiros são garantidos por quem chama.
    unsafe {
        core::arch::asm!(
            "int 0x80",
            inlateout("rax") n as i64 => ret,
            in("rdi") a[0], in("rsi") a[1], in("rdx") a[2], in("r10") a[3], in("r8") a[4],
            options(nostack)
        );
    }
    ret
}

/// No host não há kernel do SORAOS: nunca executa `int 0x80` (seria uma syscall do Linux).
///
/// # Safety
/// Sempre seguro aqui; `unsafe` só para ter a mesma assinatura do alvo.
#[cfg(all(not(all(target_arch = "x86_64", target_os = "none")), not(test)))]
pub unsafe fn syscall(_n: u64, _a: [u64; 5]) -> i64 {
    sora_abi::err::ENOSYS
}

/// Nos testes, o kernel simulado.
///
/// # Safety
/// Os ponteiros precisam valer, porque o kernel simulado escreve neles.
#[cfg(all(not(all(target_arch = "x86_64", target_os = "none")), test))]
pub unsafe fn syscall(n: u64, a: [u64; 5]) -> i64 {
    crate::tests::mock::call(n, a)
}
