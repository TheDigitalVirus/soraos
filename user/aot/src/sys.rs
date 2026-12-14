//! Syscalls do SORAOS Core (`int 0x80`) que a sonda usa. Números em `kernel/src/process/syscall.rs`.

use core::arch::asm;

const SYS_EXIT: u64 = 0;
const SYS_LOG: u64 = 1;
const SYS_MEM_GROW: u64 = 5;
const SYS_INPUT_LEN: u64 = 6;
const SYS_INPUT_READ: u64 = 7;
const SYS_RESULT: u64 = 8;
const SYS_CLOCK_MONOTONIC: u64 = 14;
const SYS_MEM_MAP: u64 = 41;
const SYS_MEM_PROTECT: u64 = 42;
const SYS_MEM_UNMAP: u64 = 43;

pub const PROT_R: u64 = 1;
pub const PROT_W: u64 = 2;
#[allow(dead_code)]
pub const PROT_X: u64 = 4;

fn syscall(n: u64, a: u64, b: u64, c: u64) -> i64 {
    let ret: i64;
    // SAFETY: `int 0x80` entra no kernel, que valida os argumentos e preserva os registradores
    // exceto `rax` (retorno).
    unsafe {
        asm!(
            "int 0x80",
            inlateout("rax") n as i64 => ret,
            in("rdi") a, in("rsi") b, in("rdx") c,
            options(nostack)
        );
    }
    ret
}

pub fn exit(code: i64) -> ! {
    syscall(SYS_EXIT, code as u64, 0, 0);
    loop {
        core::hint::spin_loop();
    }
}

pub fn log(msg: &[u8]) {
    syscall(SYS_LOG, msg.as_ptr() as u64, msg.len() as u64, 0);
}

pub fn mem_grow(bytes: usize) -> Option<usize> {
    let r = syscall(SYS_MEM_GROW, bytes as u64, 0, 0);
    (r > 0).then_some(r as usize)
}

pub fn input_len() -> usize {
    syscall(SYS_INPUT_LEN, 0, 0, 0).max(0) as usize
}

pub fn input_read(buf: &mut [u8]) -> usize {
    syscall(SYS_INPUT_READ, buf.as_mut_ptr() as u64, buf.len() as u64, 0).max(0) as usize
}

pub fn result(data: &[u8]) {
    syscall(SYS_RESULT, data.as_ptr() as u64, data.len() as u64, 0);
}

/// Nanossegundos desde o boot.
pub fn clock_ns() -> u64 {
    let mut res = 0u64;
    syscall(SYS_CLOCK_MONOTONIC, &raw mut res as u64, 0, 0).max(0) as u64
}

/// Reserva `bytes` na região de `mem_map` com a proteção `prot` (0 = só reserva endereços; as páginas
/// ganham frames em `mem_protect`); `None` se o kernel recusar.
pub fn mem_map(bytes: usize, prot: u64) -> Option<*mut u8> {
    let r = syscall(SYS_MEM_MAP, bytes as u64, prot, 0);
    (r > 0).then_some(r as *mut u8)
}

pub fn mem_protect(addr: *mut u8, len: usize, prot: u64) -> bool {
    syscall(SYS_MEM_PROTECT, addr as u64, len as u64, prot) == 0
}

pub fn mem_unmap(addr: *mut u8, len: usize) -> bool {
    syscall(SYS_MEM_UNMAP, addr as u64, len as u64, 0) == 0
}

/// Anel de privilégio atual (RPL do seletor de código).
pub fn current_ring() -> u8 {
    let cs: u16;
    // SAFETY: ler CS não tem efeitos colaterais.
    unsafe { asm!("mov {0:x}, cs", out(reg) cs, options(nomem, nostack, preserves_flags)) };
    (cs & 3) as u8
}
