//! Recursos de proteção da CPU (C5e): SMEP e SMAP.
//!
//! - **SMEP**: o kernel não pode *executar* páginas de usuário.
//! - **SMAP**: o kernel não pode *ler/escrever* páginas de usuário, exceto
//!   dentro de [`user_access`] (que liga `EFLAGS.AC` com `stac` e desliga com `clac`).
//!
//! No QEMU, os recursos precisam ser expostos: `-cpu qemu64,+smep,+smap`.

use core::arch::x86_64::__cpuid_count;
use core::sync::atomic::{AtomicBool, Ordering};

use x86_64::registers::control::{Cr4, Cr4Flags};

static SMAP: AtomicBool = AtomicBool::new(false);

#[derive(Debug, Clone, Copy)]
pub struct Protections {
    pub smep: bool,
    pub smap: bool,
}

/// Liga SMEP e SMAP se a CPU suportar. Retorna o que ficou ligado.
pub fn enable_protections() -> Protections {
    // CPUID folha 7: em CPUs sem ela, devolve zeros (sem recursos).
    // `__cpuid_count` virou segura em versões recentes do Rust; o bloco fica
    // para compilar também nas antigas.
    #[allow(unused_unsafe)]
    // SAFETY: CPUID não tem efeitos colaterais.
    let leaf7 = unsafe { __cpuid_count(7, 0) };
    let smep = leaf7.ebx & (1 << 7) != 0;
    let smap = leaf7.ebx & (1 << 20) != 0;

    let mut flags = Cr4::read();
    if smep {
        flags |= Cr4Flags::SUPERVISOR_MODE_EXECUTION_PROTECTION;
    }
    if smap {
        flags |= Cr4Flags::SUPERVISOR_MODE_ACCESS_PREVENTION;
    }
    // SAFETY: só liga proteções suportadas; nenhuma página do kernel tem o bit
    // de usuário, e todo acesso a memória de usuário passa por `user_access`.
    unsafe { Cr4::write(flags) };
    SMAP.store(smap, Ordering::SeqCst);
    Protections { smep, smap }
}

/// Executa `f` com acesso permitido a páginas de usuário (SMAP aberto).
/// Use só em cópias validadas (`copy_from_user`/`copy_to_user`).
pub fn user_access<T>(f: impl FnOnce() -> T) -> T {
    let smap = SMAP.load(Ordering::Relaxed);
    if smap {
        // SAFETY: `stac` só é executado com SMAP suportado (senão seria #UD).
        unsafe { core::arch::asm!("stac", options(nomem, nostack)) };
    }
    let r = f();
    if smap {
        // SAFETY: idem.
        unsafe { core::arch::asm!("clac", options(nomem, nostack)) };
    }
    r
}
