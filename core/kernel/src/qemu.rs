//! Saída do QEMU via dispositivo `isa-debug-exit` (iobase 0xf4).

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u32)]
pub enum ExitCode {
    /// O QEMU termina com status (0x10 << 1) | 1 = 33.
    Success = 0x10,
    /// O QEMU termina com status (0x11 << 1) | 1 = 35.
    Failed = 0x11,
}

pub fn exit(code: ExitCode) -> ! {
    use x86_64::instructions::port::Port;
    // SAFETY: a porta 0xf4 só tem efeito com `-device isa-debug-exit` no QEMU;
    // em hardware real a escrita é ignorada e caímos no laço de `hlt`.
    unsafe { Port::new(0xf4).write(code as u32) };
    loop {
        x86_64::instructions::hlt();
    }
}
