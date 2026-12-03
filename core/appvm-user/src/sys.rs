//! Syscalls do SORAOS Core (`int 0x80`). Números em `kernel/src/process/syscall.rs`.

use core::arch::asm;

const SYS_EXIT: u64 = 0;
const SYS_LOG: u64 = 1;
const SYS_TICKS: u64 = 4;
const SYS_MEM_GROW: u64 = 5;
const SYS_INPUT_LEN: u64 = 6;
const SYS_INPUT_READ: u64 = 7;
const SYS_RESULT: u64 = 8;

fn syscall(n: u64, a: u64, b: u64) -> i64 {
    let ret: i64;
    // SAFETY: `int 0x80` entra no kernel, que valida os argumentos; o kernel
    // preserva todos os registradores exceto `rax` (retorno).
    unsafe {
        asm!("int 0x80", inlateout("rax") n as i64 => ret, in("rdi") a, in("rsi") b, options(nostack));
    }
    ret
}

pub fn exit(code: i64) -> ! {
    syscall(SYS_EXIT, code as u64, 0);
    loop {
        core::hint::spin_loop();
    }
}

pub fn log(msg: &[u8]) {
    syscall(SYS_LOG, msg.as_ptr() as u64, msg.len() as u64);
}

pub fn ticks() -> u64 {
    syscall(SYS_TICKS, 0, 0) as u64
}

/// Aumenta o heap em `bytes` (arredondado para páginas). Retorna o início da
/// região nova (contígua ao fim anterior) ou `None`.
pub fn mem_grow(bytes: usize) -> Option<usize> {
    let r = syscall(SYS_MEM_GROW, bytes as u64, 0);
    (r > 0).then_some(r as usize)
}

pub fn input_len() -> usize {
    syscall(SYS_INPUT_LEN, 0, 0).max(0) as usize
}

pub fn input_read(buf: &mut [u8]) -> usize {
    syscall(SYS_INPUT_READ, buf.as_mut_ptr() as u64, buf.len() as u64).max(0) as usize
}

pub fn result(data: &[u8]) {
    syscall(SYS_RESULT, data.as_ptr() as u64, data.len() as u64);
}

/// Anel de privilégio atual (RPL do seletor de código).
pub fn current_ring() -> u8 {
    let cs: u16;
    // SAFETY: ler CS não tem efeitos colaterais.
    unsafe { asm!("mov {0:x}, cs", out(reg) cs, options(nomem, nostack, preserves_flags)) };
    (cs & 3) as u8
}

/// Buffer fixo para formatar sem alocação (usado no pânico).
pub struct FixedBuf<const N: usize> {
    buf: [u8; N],
    len: usize,
}

impl<const N: usize> FixedBuf<N> {
    pub const fn new() -> Self {
        Self {
            buf: [0; N],
            len: 0,
        }
    }
    pub fn as_bytes(&self) -> &[u8] {
        &self.buf[..self.len]
    }
}

impl<const N: usize> core::fmt::Write for FixedBuf<N> {
    fn write_str(&mut self, s: &str) -> core::fmt::Result {
        // Trunca respeitando limites de caractere UTF-8.
        for c in s.chars() {
            let mut tmp = [0u8; 4];
            let enc = c.encode_utf8(&mut tmp).as_bytes();
            if self.len + enc.len() > N {
                return Err(core::fmt::Error);
            }
            self.buf[self.len..self.len + enc.len()].copy_from_slice(enc);
            self.len += enc.len();
        }
        Ok(())
    }
}
