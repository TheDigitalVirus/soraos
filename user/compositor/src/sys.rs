//! Syscalls do SORAOS Core (`int 0x80`) usadas pelo compositor. Números em
//! `kernel/src/process/syscall.rs`.

use alloc::string::String;
use alloc::vec::Vec;
use core::arch::asm;

const SYS_EXIT: u64 = 0;
const SYS_LOG: u64 = 1;
const SYS_TICKS: u64 = 4;
const SYS_MEM_GROW: u64 = 5;
const SYS_INPUT_POLL: u64 = 12;
const SYS_LAST_ERROR: u64 = 13;
const SYS_CLOCK_WALL: u64 = 15;
const SYS_FS_REPLY: u64 = 21;
const SYS_INPUT_WAIT: u64 = 27;
const SYS_IPC_SEND: u64 = 31;
const SYS_IPC_RECV: u64 = 32;
const SYS_IPC_INHERITED: u64 = 34;
const SYS_HANDLE_CLOSE: u64 = 46;
const SYS_HANDLE_MAP: u64 = 57;
const SYS_HANDLE_UNMAP: u64 = 58;
const SYS_IPC_RECV_OBJECT: u64 = 60;
const SYS_FB_MAP: u64 = 61;
const SYS_INPUT_GRAB: u64 = 62;

const IPC_NONE: i64 = -3;

fn syscall(n: u64, a: u64, b: u64) -> i64 {
    let ret: i64;
    // SAFETY: `int 0x80` entra no kernel, que valida os argumentos e preserva todos os
    // registradores exceto `rax`.
    unsafe {
        asm!(
            "int 0x80",
            inlateout("rax") n as i64 => ret,
            in("rdi") a, in("rsi") b, in("rdx") 0u64, in("r10") 0u64, in("r8") 0u64,
            options(nostack)
        );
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

pub fn mem_grow(bytes: usize) -> Option<usize> {
    let r = syscall(SYS_MEM_GROW, bytes as u64, 0);
    (r > 0).then_some(r as usize)
}

pub fn last_error() -> String {
    let mut buf = [0u8; 256];
    let n = syscall(SYS_LAST_ERROR, buf.as_mut_ptr() as u64, buf.len() as u64).max(0) as usize;
    String::from_utf8_lossy(&buf[..n.min(buf.len())]).into_owned()
}

fn take_reply(n: i64) -> Vec<u8> {
    let mut v = alloc::vec![0u8; n.max(0) as usize];
    let got = syscall(SYS_FS_REPLY, v.as_mut_ptr() as u64, v.len() as u64).max(0) as usize;
    v.truncate(got);
    v
}

/// Pontas de canal herdadas do criador.
pub fn ipc_inherited() -> Vec<u32> {
    let n = syscall(SYS_IPC_INHERITED, 0, 0);
    take_reply(n)
        .chunks_exact(4)
        .map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
        .collect()
}

pub fn ipc_send(end: u32, msg: &[u8]) -> bool {
    let ret: i64;
    // SAFETY: como em `syscall`; `rsi`/`rdx` = ponteiro e tamanho da mensagem.
    unsafe {
        asm!(
            "int 0x80",
            inlateout("rax") SYS_IPC_SEND as i64 => ret,
            in("rdi") end as u64, in("rsi") msg.as_ptr() as u64, in("rdx") msg.len() as u64,
            in("r10") 0u64, in("r8") 0u64,
            options(nostack)
        );
    }
    ret == 0
}

/// Resultado de `ipc_recv`.
pub enum Recv {
    Nothing,
    Data(Vec<u8>),
    /// A próxima mensagem é um objeto: use `ipc_recv_object`.
    ObjectNext,
    Closed,
}

pub fn ipc_recv(end: u32, timeout_ms: u32) -> Recv {
    match syscall(SYS_IPC_RECV, end as u64, timeout_ms as u64) {
        IPC_NONE => Recv::Nothing,
        n if n >= 0 => Recv::Data(take_reply(n)),
        _ => {
            let e = last_error();
            if e.contains("recv-object") { Recv::ObjectNext } else { Recv::Closed }
        }
    }
}

/// Handle novo do objeto recebido.
pub fn ipc_recv_object(end: u32, timeout_ms: u32) -> Option<u64> {
    let r = syscall(SYS_IPC_RECV_OBJECT, end as u64, timeout_ms as u64);
    (r > 0).then_some(r as u64)
}

/// Mapeia o objeto compartilhado de `handle` (somente leitura).
pub fn handle_map_ro(handle: u64) -> Option<u64> {
    let r = syscall(SYS_HANDLE_MAP, handle, 1);
    (r > 0).then_some(r as u64)
}

pub fn handle_unmap(addr: u64) {
    syscall(SYS_HANDLE_UNMAP, addr, 0);
}

pub fn handle_close(handle: u64) {
    syscall(SYS_HANDLE_CLOSE, handle, 0);
}

/// Framebuffer: endereço e `[largura, altura, bytes por linha, bytes por pixel, formato]`.
pub fn fb_map() -> Option<(u64, [u32; 5])> {
    let mut rec = [0u8; 20];
    let r = syscall(SYS_FB_MAP, rec.as_mut_ptr() as u64, 0);
    if r <= 0 {
        return None;
    }
    let mut info = [0u32; 5];
    for (i, v) in info.iter_mut().enumerate() {
        *v = u32::from_le_bytes([rec[i * 4], rec[i * 4 + 1], rec[i * 4 + 2], rec[i * 4 + 3]]);
    }
    Some((r as u64, info))
}

pub fn input_grab() -> bool {
    syscall(SYS_INPUT_GRAB, 0, 0) == 0
}

/// Evento de entrada: `(tipo, superfície, código, x, y)`.
pub type RawEvent = (u32, u32, u32, i32, i32);

fn decode(ev: [u8; 20]) -> RawEvent {
    let u = |i: usize| u32::from_le_bytes([ev[i], ev[i + 1], ev[i + 2], ev[i + 3]]);
    (u(0), u(4), u(8), u(12) as i32, u(16) as i32)
}

pub fn input_poll() -> Option<RawEvent> {
    let mut ev = [0u8; 20];
    (syscall(SYS_INPUT_POLL, ev.as_mut_ptr() as u64, 0) == 1).then(|| decode(ev))
}

/// Dorme até `timeout_ms` ou um evento.
pub fn input_wait(timeout_ms: u32) -> Option<RawEvent> {
    let mut ev = [0u8; 20];
    (syscall(SYS_INPUT_WAIT, ev.as_mut_ptr() as u64, timeout_ms as u64) == 1).then(|| decode(ev))
}

/// Segundos e nanossegundos do relógio de parede.
pub fn clock_wall() -> (u64, u32) {
    let mut buf = [0u8; 12];
    syscall(SYS_CLOCK_WALL, buf.as_mut_ptr() as u64, 0);
    let mut s = [0u8; 8];
    s.copy_from_slice(&buf[..8]);
    (u64::from_le_bytes(s), u32::from_le_bytes([buf[8], buf[9], buf[10], buf[11]]))
}
