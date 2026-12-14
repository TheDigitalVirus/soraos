//! Acesso a portas de E/S.

use x86_64::instructions::port::Port;

/// # Safety
/// Escrever numa porta de E/S pode ter efeitos arbitrários no hardware.
pub unsafe fn outb(port: u16, value: u8) {
    // SAFETY: repassada ao chamador.
    unsafe { Port::new(port).write(value) }
}

/// # Safety
/// Ler certas portas tem efeitos colaterais (ex.: consome dados do 8042).
pub unsafe fn inb(port: u16) -> u8 {
    // SAFETY: repassada ao chamador.
    unsafe { Port::new(port).read() }
}

/// Pequena espera (~1 µs) escrevendo na porta 0x80, usada entre comandos
/// a controladores antigos (PIC, 8042).
pub fn io_wait() {
    // SAFETY: a porta 0x80 (POST code) é segura para escrita.
    unsafe { outb(0x80, 0) }
}
