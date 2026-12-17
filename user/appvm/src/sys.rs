//! Syscalls do SORAOS Core (`int 0x80`). Números em `kernel/src/process/syscall.rs`.

use alloc::string::String;
use alloc::vec::Vec;
use core::arch::asm;

const SYS_EXIT: u64 = 0;
const SYS_LOG: u64 = 1;
const SYS_TICKS: u64 = 4;
const SYS_MEM_GROW: u64 = 5;
const SYS_INPUT_LEN: u64 = 6;
const SYS_INPUT_READ: u64 = 7;
const SYS_RESULT: u64 = 8;
const SYS_GFX_CREATE: u64 = 9;
const SYS_GFX_PRESENT: u64 = 10;
const SYS_GFX_DESTROY: u64 = 11;
const SYS_INPUT_POLL: u64 = 12;
const SYS_LAST_ERROR: u64 = 13;
const SYS_CLOCK_MONOTONIC: u64 = 14;
const SYS_CLOCK_WALL: u64 = 15;
const SYS_RANDOM: u64 = 16;

const SYS_TERM_WRITE: u64 = 17;
const SYS_TERM_READ_LINE: u64 = 18;
const SYS_TERM_SIZE: u64 = 19;
const SYS_FS: u64 = 20;
const SYS_FS_REPLY: u64 = 21;
const SYS_PROC_RUN: u64 = 22;
const SYS_PROC_LIST: u64 = 23;
const SYS_TERM_READ_KEY: u64 = 24;
const SYS_STORAGE_DISKS: u64 = 25;
const SYS_STORAGE_READ: u64 = 26;
const SYS_STORAGE_WRITE: u64 = 81;
const SYS_GFX_RESIZE: u64 = 82;
const SYS_INPUT_WAIT: u64 = 27;
const SYS_PROC_SPAWN: u64 = 28;
const SYS_PROC_WAIT: u64 = 29;
const SYS_PROC_KILL: u64 = 77;
const SYS_PROC_KILL_PID: u64 = 78;
const SYS_PKG: u64 = 79;
const SYS_POWER_OFF: u64 = 83;
const SYS_UPDATE_IMAGE: u64 = 80;
const SYS_IPC_CHANNEL: u64 = 30;
const SYS_IPC_SEND: u64 = 31;
const SYS_IPC_RECV: u64 = 32;
const SYS_IPC_CLOSE: u64 = 33;
const SYS_IPC_INHERITED: u64 = 34;
const SYS_IPC_SEND_HANDLE: u64 = 52;
const SYS_IPC_RECV_HANDLE: u64 = 53;
const SYS_IPC_SEND_SURFACE: u64 = 54;
const SYS_IPC_RECV_SURFACE: u64 = 55;
const SYS_WM_WINDOWS: u64 = 35;
const SYS_WM_FOCUS: u64 = 36;
const SYS_WM_SCREEN: u64 = 37;
const SYS_WM_DESKTOP: u64 = 38;
const SYS_UPDATE_STATUS: u64 = 39;
const SYS_UPDATE_INSTALL: u64 = 40;
#[cfg(feature = "aot")]
const SYS_MEM_MAP: u64 = 41;
#[cfg(feature = "aot")]
const SYS_MEM_PROTECT: u64 = 42;
#[cfg(feature = "aot")]
const SYS_MEM_UNMAP: u64 = 43;
/// `SYS_IPC_RECV`: nada chegou no prazo.
const IPC_NONE: i64 = -3;

/// Operações de `SYS_FS`.
pub const FS_READ: u64 = 0;
pub const FS_WRITE: u64 = 1;
pub const FS_LIST: u64 = 2;
pub const FS_MKDIR: u64 = 3;
pub const FS_REMOVE: u64 = 4;
pub const FS_RENAME: u64 = 5;

/// Maior linha devolvida por `read-line`.
const MAX_LINE: usize = 4096;

/// Maior pedido de `SYS_RANDOM` aceito pelo kernel.
pub const RANDOM_CHUNK: usize = 1024 * 1024;

fn syscall(n: u64, a: u64, b: u64) -> i64 {
    syscall5(n, a, b, 0, 0, 0)
}

/// Até 5 argumentos: rdi, rsi, rdx, r10, r8.
fn syscall5(n: u64, a: u64, b: u64, c: u64, d: u64, e: u64) -> i64 {
    let ret: i64;
    // SAFETY: `int 0x80` entra no kernel, que valida os argumentos; o kernel
    // preserva todos os registradores exceto `rax` (retorno).
    unsafe {
        asm!(
            "int 0x80",
            inlateout("rax") n as i64 => ret,
            in("rdi") a, in("rsi") b, in("rdx") c, in("r10") d, in("r8") e,
            options(nostack)
        );
    }
    ret
}

/// Mensagem do último erro de syscall deste processo.
pub fn last_error() -> alloc::string::String {
    let mut buf = [0u8; 512];
    let n = syscall(SYS_LAST_ERROR, buf.as_mut_ptr() as u64, buf.len() as u64).max(0) as usize;
    alloc::string::String::from_utf8_lossy(&buf[..n.min(buf.len())]).into_owned()
}

pub fn gfx_create(title: &str, width: u32, height: u32) -> Result<u32, alloc::string::String> {
    let wh = (width as u64) << 32 | height as u64;
    let r = syscall5(
        SYS_GFX_CREATE,
        title.as_ptr() as u64,
        title.len() as u64,
        wh,
        0,
        0,
    );
    if r > 0 {
        Ok(r as u32)
    } else {
        Err(last_error())
    }
}

/// `damage`: registros de 16 bytes (x, y, largura, altura em u32 LE).
pub fn gfx_present(id: u32, pixels: &[u8], damage: &[u8]) -> Result<(), alloc::string::String> {
    let r = syscall5(
        SYS_GFX_PRESENT,
        id as u64,
        pixels.as_ptr() as u64,
        pixels.len() as u64,
        damage.as_ptr() as u64,
        (damage.len() / 16) as u64,
    );
    if r == 0 { Ok(()) } else { Err(last_error()) }
}

pub fn gfx_resize(id: u32, width: u32, height: u32) -> Result<(), alloc::string::String> {
    if syscall5(SYS_GFX_RESIZE, id as u64, width as u64, height as u64, 0, 0) == 0 {
        Ok(())
    } else {
        Err(last_error())
    }
}

pub fn gfx_destroy(id: u32) {
    syscall(SYS_GFX_DESTROY, id as u64, 0);
}

/// Evento de 20 bytes: kind, surface, code, x, y (u32/i32 LE). `None` se vazio.
/// (nanossegundos desde o boot, resolução em ns).
pub fn clock_monotonic() -> (u64, u64) {
    let mut res = 0u64;
    let ns = syscall(SYS_CLOCK_MONOTONIC, &raw mut res as u64, 0);
    (ns.max(0) as u64, res)
}

/// (segundos, nanossegundos) desde 1970-01-01 UTC.
pub fn clock_wall() -> (u64, u32) {
    let mut rec = [0u8; 12];
    if syscall(SYS_CLOCK_WALL, rec.as_mut_ptr() as u64, 0) != 0 {
        return (0, 0);
    }
    let secs = u64::from_le_bytes(rec[..8].try_into().unwrap());
    let nanos = u32::from_le_bytes(rec[8..].try_into().unwrap());
    (secs, nanos)
}

/// Bytes aleatórios do gerador do kernel (`buf.len() <= RANDOM_CHUNK`).
pub fn random(buf: &mut [u8]) -> Result<(), alloc::string::String> {
    if syscall(SYS_RANDOM, buf.as_mut_ptr() as u64, buf.len() as u64) == 0 {
        Ok(())
    } else {
        Err(last_error())
    }
}

pub fn term_write(text: &str) {
    syscall(SYS_TERM_WRITE, text.as_ptr() as u64, text.len() as u64);
}

/// Bloqueia até uma linha; `None` = fim da entrada.
pub fn term_read_line() -> Option<String> {
    let mut buf = alloc::vec![0u8; MAX_LINE];
    let n = syscall(
        SYS_TERM_READ_LINE,
        buf.as_mut_ptr() as u64,
        buf.len() as u64,
    );
    if n < 0 {
        return None;
    }
    buf.truncate(n as usize);
    Some(String::from_utf8_lossy(&buf).into_owned())
}

/// Bloqueia até uma tecla (sem eco); `None` = fim da entrada.
pub fn term_read_key() -> Option<sora_host_common::keys::Key> {
    use sora_host_common::keys::{Key, KeyCode};
    let mut rec = [0u8; 12];
    if syscall(SYS_TERM_READ_KEY, rec.as_mut_ptr() as u64, 0) != 1 {
        return None;
    }
    let u = |i: usize| u32::from_le_bytes(rec[i..i + 4].try_into().unwrap());
    Some(Key {
        code: KeyCode::from_u8(u(0) as u8)?,
        ch: char::from_u32(u(4)).unwrap_or('\0'),
        ctrl: u(8) != 0,
    })
}

pub fn term_size() -> (u32, u32) {
    let v = syscall(SYS_TERM_SIZE, 0, 0) as u64;
    ((v >> 32) as u32, v as u32)
}

/// Operação de arquivo; devolve a resposta (conteúdo ou listagem codificada).
pub fn fs(op: u64, path: &str, data: &[u8]) -> Result<Vec<u8>, String> {
    let n = syscall5(
        SYS_FS,
        op,
        path.as_ptr() as u64,
        path.len() as u64,
        data.as_ptr() as u64,
        data.len() as u64,
    );
    if n < 0 {
        return Err(last_error());
    }
    let mut reply = alloc::vec![0u8; n as usize];
    let got = syscall(SYS_FS_REPLY, reply.as_mut_ptr() as u64, reply.len() as u64);
    reply.truncate(got.max(0) as usize);
    Ok(reply)
}

/// Executa outro app até o fim (bloqueia).
pub fn proc_run(name: &str, args: &[String]) -> Result<(), String> {
    let blob = sora_host_common::proc::encode_args(args);
    let r = syscall5(
        SYS_PROC_RUN,
        name.as_ptr() as u64,
        name.len() as u64,
        blob.as_ptr() as u64,
        blob.len() as u64,
        0,
    );
    if r == 0 { Ok(()) } else { Err(last_error()) }
}

/// Pega a resposta pendente de `n` bytes (syscall 21).
fn take_reply(n: i64) -> Vec<u8> {
    let mut reply = alloc::vec![0u8; n.max(0) as usize];
    if n > 0 {
        let got = syscall(SYS_FS_REPLY, reply.as_mut_ptr() as u64, reply.len() as u64);
        reply.truncate(got.max(0) as usize);
    }
    reply
}

pub fn storage_disks() -> Vec<sora_host_common::storage::DiskInfo> {
    let n = syscall(SYS_STORAGE_DISKS, 0, 0);
    sora_host_common::storage::decode_disks(&take_reply(n)).unwrap_or_default()
}

pub fn storage_read(disk: u32, lba: u64, count: u32) -> Result<Vec<u8>, String> {
    let n = syscall5(SYS_STORAGE_READ, disk as u64, lba, count as u64, 0, 0);
    if n < 0 {
        Err(last_error())
    } else {
        Ok(take_reply(n))
    }
}

pub fn storage_write(disk: u32, lba: u64, data: &[u8]) -> Result<(), String> {
    let n = syscall5(SYS_STORAGE_WRITE, disk as u64, lba, data.as_ptr() as u64, data.len() as u64, 0);
    if n < 0 { Err(last_error()) } else { Ok(()) }
}

pub fn update_status() -> Result<sora_host_common::update::BootStatus, String> {
    let n = syscall(SYS_UPDATE_STATUS, 0, 0);
    if n < 0 {
        return Err(last_error());
    }
    sora_host_common::update::decode_status(&take_reply(n))
        .ok_or_else(|| "resposta inválida do kernel".into())
}

pub fn update_install(url: &str) -> Result<sora_host_common::update::Installed, String> {
    let n = syscall(SYS_UPDATE_INSTALL, url.as_ptr() as u64, url.len() as u64);
    if n < 0 {
        return Err(last_error());
    }
    sora_host_common::update::decode_installed(&take_reply(n))
        .ok_or_else(|| "resposta inválida do kernel".into())
}

/// Apps instalados.
pub fn proc_list() -> Vec<String> {
    let n = syscall(SYS_PROC_LIST, 0, 0);
    if n <= 0 {
        return Vec::new();
    }
    let mut reply = alloc::vec![0u8; n as usize];
    let got = syscall(SYS_FS_REPLY, reply.as_mut_ptr() as u64, reply.len() as u64);
    reply.truncate(got.max(0) as usize);
    String::from_utf8_lossy(&reply)
        .split('\n')
        .filter(|s| !s.is_empty())
        .map(String::from)
        .collect()
}

/// Espera até `timeout_ms` por um evento (bloqueia dormindo no kernel).
pub fn input_wait(timeout_ms: u32) -> Option<[u8; 20]> {
    let mut ev = [0u8; 20];
    (syscall(SYS_INPUT_WAIT, ev.as_mut_ptr() as u64, timeout_ms as u64) == 1).then_some(ev)
}

pub fn input_poll() -> Option<[u8; 20]> {
    let mut ev = [0u8; 20];
    (syscall(SYS_INPUT_POLL, ev.as_mut_ptr() as u64, 0) == 1).then_some(ev)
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

/// `proc.spawn` (A4a): nome e argumentos no mesmo blob (`[nome, args...]`),
/// pontas como u32 LE.
pub fn proc_spawn(name: &str, args: &[String], ends: &[u32], stdio: u8) -> Result<u32, String> {
    let mut all = Vec::with_capacity(args.len() + 1);
    all.push(String::from(name));
    all.extend(args.iter().cloned());
    let blob = sora_host_common::proc::encode_args(&all);
    let ends: Vec<u8> = ends.iter().flat_map(|e| e.to_le_bytes()).collect();
    let r = syscall5(
        SYS_PROC_SPAWN,
        blob.as_ptr() as u64,
        blob.len() as u64,
        ends.as_ptr() as u64,
        (ends.len() / 4) as u64,
        stdio as u64,
    );
    if r >= 0 {
        Ok(r as u32)
    } else {
        Err(last_error())
    }
}

/// `proc.wait`: 0 = terminou bem, 1 = terminou com erro, 2 = rodando.
pub fn proc_wait(pid: u32, timeout_ms: u32) -> Option<Result<(), String>> {
    match syscall(SYS_PROC_WAIT, pid as u64, timeout_ms as u64) {
        0 => Some(Ok(())),
        2 => None,
        _ => Some(Err(last_error())),
    }
}

/// `proc.kill` (I0).
pub fn proc_kill(job: u32) -> Result<(), String> {
    if syscall(SYS_PROC_KILL, job as u64, 0) >= 0 {
        Ok(())
    } else {
        Err(last_error())
    }
}

/// `proc.kill-pid` (I0).
pub fn proc_kill_pid(pid: u32) -> Result<(), String> {
    if syscall(SYS_PROC_KILL_PID, pid as u64, 0) >= 0 {
        Ok(())
    } else {
        Err(last_error())
    }
}

/// `sora:app/power` (ADR-042): pede o desligamento ao kernel.
pub fn power_off() -> Result<(), String> {
    if syscall(SYS_POWER_OFF, 0, 0) >= 0 {
        Ok(())
    } else {
        Err(last_error())
    }
}

/// `sora:app/pkg` (I4b): `op` 0 index, 1 install, 2 list, 3 remove; devolve o texto da resposta.
pub fn pkg(op: u64, name: &str, data: &[u8]) -> Result<String, String> {
    let n = syscall5(SYS_PKG, op, name.as_ptr() as u64, name.len() as u64, data.as_ptr() as u64, data.len() as u64);
    reply_or_err(n).map(|b| String::from_utf8_lossy(&b).into_owned())
}

/// `sora:app/update` em partes (I6): `op` 0 = check (`name` = canal, `data` = índice), 1 = begin
/// (`name` = tamanho em decimal), 2 = write, 3 = commit. A resposta é texto (ou o `installed`).
pub fn update_image(op: u64, name: &str, data: &[u8]) -> Result<Vec<u8>, String> {
    let n = syscall5(SYS_UPDATE_IMAGE, op, name.as_ptr() as u64, name.len() as u64, data.as_ptr() as u64, data.len() as u64);
    reply_or_err(n)
}

pub fn ipc_channel() -> Result<(u32, u32), String> {
    let r = syscall(SYS_IPC_CHANNEL, 0, 0);
    if r >= 0 {
        Ok(((r >> 32) as u32, r as u32))
    } else {
        Err(last_error())
    }
}

pub fn ipc_send(end: u32, msg: &[u8]) -> Result<(), String> {
    let r = syscall5(
        SYS_IPC_SEND,
        end as u64,
        msg.as_ptr() as u64,
        msg.len() as u64,
        0,
        0,
    );
    if r == 0 { Ok(()) } else { Err(last_error()) }
}

pub fn ipc_recv(end: u32, timeout_ms: u32) -> Result<Option<Vec<u8>>, String> {
    match syscall(SYS_IPC_RECV, end as u64, timeout_ms as u64) {
        IPC_NONE => Ok(None),
        n if n >= 0 => Ok(Some(take_reply(n))),
        _ => Err(last_error()),
    }
}

pub fn ipc_send_grant(end: u32, g: &sora_host_common::ipc::Grant) -> Result<(), String> {
    let r = syscall5(
        SYS_IPC_SEND_HANDLE,
        end as u64,
        g.path.as_ptr() as u64,
        g.path.len() as u64,
        g.rights as u64,
        0,
    );
    if r == 0 { Ok(()) } else { Err(last_error()) }
}

pub fn ipc_recv_grant(
    end: u32,
    timeout_ms: u32,
) -> Result<Option<sora_host_common::ipc::Grant>, String> {
    match syscall(SYS_IPC_RECV_HANDLE, end as u64, timeout_ms as u64) {
        IPC_NONE => Ok(None),
        n if n >= 4 => {
            let b = take_reply(n);
            let path = String::from_utf8(b.get(4..).unwrap_or_default().to_vec())
                .map_err(|_| String::from("handle recebido inválido"))?;
            let rights = u32::from_le_bytes([b[0], b[1], b[2], b[3]]);
            Ok(Some(sora_host_common::ipc::Grant { path, rights }))
        }
        n if n >= 0 => Err(String::from("handle recebido inválido")),
        _ => Err(last_error()),
    }
}

pub fn ipc_send_surface(end: u32, surface: u32, rights: u32) -> Result<(), String> {
    let r = syscall5(
        SYS_IPC_SEND_SURFACE,
        end as u64,
        surface as u64,
        rights as u64,
        0,
        0,
    );
    if r == 0 { Ok(()) } else { Err(last_error()) }
}

pub fn ipc_recv_surface(end: u32, timeout_ms: u32) -> Result<Option<u32>, String> {
    match syscall(SYS_IPC_RECV_SURFACE, end as u64, timeout_ms as u64) {
        IPC_NONE => Ok(None),
        n if n >= 0 => Ok(Some(n as u32)),
        _ => Err(last_error()),
    }
}

pub fn ipc_close(end: u32) {
    syscall(SYS_IPC_CLOSE, end as u64, 0);
}

pub fn ipc_inherited() -> Vec<u32> {
    let n = syscall(SYS_IPC_INHERITED, 0, 0);
    take_reply(n)
        .chunks_exact(4)
        .map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
        .collect()
}

/// `wm.windows` (A4b).
pub fn wm_windows() -> Vec<sora_host_common::wm::WindowInfo> {
    let n = syscall(SYS_WM_WINDOWS, 0, 0);
    if n < 0 {
        return Vec::new();
    }
    sora_host_common::wm::decode_windows(&take_reply(n)).unwrap_or_default()
}

pub fn wm_focus(id: u32) -> Result<(), String> {
    if syscall(SYS_WM_FOCUS, id as u64, 0) == 0 {
        Ok(())
    } else {
        Err(last_error())
    }
}

pub fn wm_screen() -> (u32, u32) {
    let r = syscall(SYS_WM_SCREEN, 0, 0);
    if r < 0 {
        (0, 0)
    } else {
        ((r >> 32) as u32, r as u32)
    }
}

pub fn wm_desktop() -> Result<u32, String> {
    let r = syscall(SYS_WM_DESKTOP, 0, 0);
    if r >= 0 {
        Ok(r as u32)
    } else {
        Err(last_error())
    }
}

/// Proteções de `mem_map`/`mem_protect` (R = 1, W = 2, X = 4; W e X juntos o kernel recusa).
#[cfg(feature = "aot")]
pub const PROT_R: u64 = 1;
#[cfg(feature = "aot")]
pub const PROT_W: u64 = 2;
#[cfg(feature = "aot")]
pub const PROT_X: u64 = 4;

/// Reserva `bytes` com a proteção `prot` (0 = só reserva endereços; frames vêm em `mem_protect`).
#[cfg(feature = "aot")]
pub fn mem_map(bytes: usize, prot: u64) -> Option<*mut u8> {
    let r = syscall5(SYS_MEM_MAP, bytes as u64, prot, 0, 0, 0);
    (r > 0).then_some(r as *mut u8)
}

#[cfg(feature = "aot")]
pub fn mem_protect(addr: *mut u8, len: usize, prot: u64) -> bool {
    syscall5(SYS_MEM_PROTECT, addr as u64, len as u64, prot, 0, 0) == 0
}

#[cfg(feature = "aot")]
pub fn mem_unmap(addr: *mut u8, len: usize) -> bool {
    syscall5(SYS_MEM_UNMAP, addr as u64, len as u64, 0, 0, 0) == 0
}

// --- Swapchain com memória compartilhada (G1, degrau 4) -----------------------------

const SYS_HANDLE_CLOSE: u64 = 46;
const SYS_HANDLE_MAP: u64 = 57;
const SYS_HANDLE_UNMAP: u64 = 58;
const SYS_SWAP_CREATE: u64 = 63;
const SYS_SWAP_COMMIT: u64 = 64;
const SYS_SWAP_POLL: u64 = 65;
const SYS_SETTINGS_GET: u64 = 66;
const SYS_SETTINGS_SET: u64 = 67;
const SYS_VFS_LIST: u64 = 68;
const SYS_VFS_VOLUME: u64 = 69;
const SYS_VFS_RENAME: u64 = 70;
const SYS_SYS_STATS: u64 = 71;
const SYS_SYS_PROCS: u64 = 72;
const SYS_STDIO_WRITE: u64 = 73;
const SYS_STDIO_READ: u64 = 74;
const SYS_CWD_SET: u64 = 75;
const SYS_NET: u64 = 76;
/// O fluxo padrão não está ligado a um pipe (o runtime usa o terminal).
const STDIO_UNBOUND: i64 = -4;
const EOF: i64 = -2;
const ENOSYS: i64 = -38;

/// Cria os buffers do swapchain da superfície `id` e devolve um handle por buffer.
/// `Err(None)`: este kernel/compositor não tem (o runtime usa buffers próprios).
pub fn swap_create(id: u32, count: u32) -> Result<Vec<u64>, Option<String>> {
    let mut out = alloc::vec![0u64; count as usize];
    let r = syscall5(SYS_SWAP_CREATE, id as u64, count as u64, out.as_mut_ptr() as u64, 0, 0);
    match r {
        0 => Ok(out),
        ENOSYS => Err(None),
        _ => Err(Some(last_error())),
    }
}

/// Mapeia um buffer (leitura e escrita).
pub fn handle_map_rw(handle: u64) -> Option<*mut u8> {
    let r = syscall(SYS_HANDLE_MAP, handle, 3);
    (r > 0).then_some(r as *mut u8)
}

pub fn handle_unmap(addr: *mut u8) {
    syscall(SYS_HANDLE_UNMAP, addr as u64, 0);
}

pub fn handle_close(handle: u64) {
    syscall(SYS_HANDLE_CLOSE, handle, 0);
}

/// Entrega o buffer ao compositor.
pub fn swap_commit(id: u32, buffer: u32) -> Result<(), String> {
    if syscall(SYS_SWAP_COMMIT, id as u64, buffer as u64) == 0 { Ok(()) } else { Err(last_error()) }
}

/// Próximo buffer que o compositor terminou de ler.
pub fn swap_poll(id: u32) -> Option<u32> {
    let r = syscall(SYS_SWAP_POLL, id as u64, 0);
    (r > 0).then(|| (r - 1) as u32)
}

/// Valor da preferência `key` (vazio se não existe).
pub fn settings_get(key: &str) -> String {
    let n = syscall(SYS_SETTINGS_GET, key.as_ptr() as u64, key.len() as u64);
    String::from_utf8_lossy(&take_reply(n)).into_owned()
}

/// Altera a preferência `key`; erro com a mensagem do kernel se o valor for inválido.
pub fn settings_set(key: &str, value: &str) -> Result<(), String> {
    let r = syscall5(
        SYS_SETTINGS_SET,
        key.as_ptr() as u64,
        key.len() as u64,
        value.as_ptr() as u64,
        value.len() as u64,
        0,
    );
    if r == 0 { Ok(()) } else { Err(last_error()) }
}

/// Bytes de resposta de uma syscall que devolve `n >= 0` ou erro (mensagem em `last_error`).
fn reply_or_err(n: i64) -> Result<Vec<u8>, String> {
    if n < 0 { Err(last_error()) } else { Ok(take_reply(n)) }
}

/// `sora:app/net`: um pedido codificado (`host_common::net::wire`) → a resposta do kernel.
pub fn net_call(req: &[u8]) -> Result<Vec<u8>, String> {
    reply_or_err(syscall(SYS_NET, req.as_ptr() as u64, req.len() as u64))
}

pub fn vfs_list(path: &str) -> Result<Vec<u8>, String> {
    reply_or_err(syscall(SYS_VFS_LIST, path.as_ptr() as u64, path.len() as u64))
}

pub fn vfs_volume(path: &str) -> Result<Vec<u8>, String> {
    reply_or_err(syscall(SYS_VFS_VOLUME, path.as_ptr() as u64, path.len() as u64))
}

pub fn vfs_rename(from: &str, to: &str) -> Result<(), String> {
    let r = syscall5(
        SYS_VFS_RENAME,
        from.as_ptr() as u64,
        from.len() as u64,
        to.as_ptr() as u64,
        to.len() as u64,
        0,
    );
    if r == 0 { Ok(()) } else { Err(last_error()) }
}

pub fn sys_stats() -> Vec<u8> {
    take_reply(syscall(SYS_SYS_STATS, 0, 0))
}

pub fn sys_procs() -> Vec<u8> {
    take_reply(syscall(SYS_SYS_PROCS, 0, 0))
}

/// Escreve no fluxo padrão `fd` (1 saída, 2 erro). `Ok(false)` = sem pipe (use o terminal).
pub fn stdio_write(fd: u8, data: &[u8]) -> Result<bool, String> {
    let mut first = true;
    for chunk in data.chunks(sora_host_common::ipc::MAX_MSG) {
        match syscall5(SYS_STDIO_WRITE, fd as u64, chunk.as_ptr() as u64, chunk.len() as u64, 0, 0) {
            0 => {}
            STDIO_UNBOUND if first => return Ok(false),
            _ => return Err(last_error()),
        }
        first = false;
    }
    Ok(true)
}

/// Informa ao kernel o diretório de trabalho do processo (os filhos herdam).
pub fn cwd_set(cwd: &str) {
    syscall(SYS_CWD_SET, cwd.as_ptr() as u64, cwd.len() as u64);
}

/// Lê da entrada padrão ligada a um pipe: `Ok(None)` = sem pipe; `Ok(Some(None))` = fim.
pub fn stdio_read(block: bool) -> Result<Option<Option<Vec<u8>>>, String> {
    match syscall(SYS_STDIO_READ, block as u64, 0) {
        STDIO_UNBOUND => Ok(None),
        EOF => Ok(Some(None)),
        n if n >= 0 => Ok(Some(Some(take_reply(n)))),
        _ => Err(last_error()),
    }
}
