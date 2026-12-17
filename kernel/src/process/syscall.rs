//! Syscalls dos processos de ring 3.
//!
//! | rax | nome | argumentos | retorno |
//! |---|---|---|---|
//! | 0 | `exit` | rdi = código | não retorna |
//! | 1 | `log` | rdi = ptr, rsi = len (≤ 1 KiB, UTF-8) | 0 ou erro |
//! | 2 | `yield` | — | 0 |
//! | 3 | `getpid` | — | id da tarefa |
//! | 4 | `ticks` | — | ticks desde o boot (10 ms) |
//! | 5 | `mem_grow` | rdi = bytes | início da região nova do heap |
//! | 6 | `input_len` | — | tamanho da entrada anexada pelo kernel |
//! | 7 | `input_read` | rdi = ptr, rsi = len | bytes copiados |
//! | 8 | `result` | rdi = ptr, rsi = len (≤ 4 MiB) | 0 |
//! | 9 | `gfx_create` | rdi = título, rsi = len, rdx = largura<<32 \| altura | id (> 0) |
//! | 10 | `gfx_present` | rdi = id, rsi = pixels, rdx = len, r10 = rects, r8 = nº de rects | 0 |
//! | 11 | `gfx_destroy` | rdi = id | 0 |
//! | 12 | `input_poll` | rdi = ptr p/ 20 bytes (kind, surface, code, x, y) | 1 = evento, 0 = vazio |
//! | 13 | `last_error` | rdi = ptr, rsi = len | bytes copiados da mensagem do último erro |
//! | 14 | `clock_monotonic` | rdi = ptr p/ resolução (u64, ns) ou 0 | nanossegundos |
//! | 15 | `clock_wall` | rdi = ptr p/ 12 bytes (segundos u64, nanos u32) | 0 |
//! | 16 | `random` | rdi = ptr, rsi = len (≤ 1 MiB) | 0 |
//! | 17 | `term_write` | rdi = ptr, rsi = len (≤ 64 KiB) | 0 |
//! | 18 | `term_read_line` | rdi = ptr, rsi = capacidade | bytes da linha; -2 = fim da entrada (bloqueia) |
//! | 19 | `term_size` | — | colunas<<32 \| linhas |
//! | 20 | `fs` | rdi = op, rsi = caminho, rdx = len, r10 = dados, r8 = len (≤ 16 MiB) | bytes da resposta |
//! | 21 | `fs_reply` | rdi = ptr, rsi = len | bytes copiados (e a resposta é descartada) |
//!
//! | 22 | `proc_run` | rdi = nome, rsi = len, rdx = args (`host_common::proc::encode_args`), r10 = len | 0 (bloqueia até o filho terminar) |
//! | 24 | `term_read_key` | rdi = ptr p/ 12 bytes (código, caractere, ctrl; u32 cada) | 1 = tecla; -2 = fim da entrada (bloqueia) |
//! | 27 | `input_wait` | rdi = ptr p/ 20 bytes, rsi = prazo em ms | 1 = evento, 0 = prazo esgotado (bloqueia) |
//! | 25 | `storage_disks` | — | bytes da resposta (`host_common::storage::encode_disks`, lida com 21) |
//! | 26 | `storage_read` | rdi = disco, rsi = lba, rdx = setores (1..=256) | bytes da resposta (lida com 21) |
//! | 81 | `storage_write` | rdi = disco, rsi = lba, rdx/r10 = dados (ptr, len) | 0 (I5c; `storage` + `disk-write`) |
//! | 23 | `proc_list` | — | bytes da resposta (nomes separados por `\n`, lida com `fs_reply`) |
//! | 28 | `proc_spawn` | rdi = `encode_args([nome, args...])`, rsi = len, rdx = pontas (u32 LE), r10 = quantas, r8 = bits dos fluxos padrão ligados às primeiras pontas (U0) | id do filho (A4a) |
//! | 29 | `proc_wait` | rdi = id, rsi = prazo em ms | 0 = terminou bem, 1 = terminou com erro (`last_error`), 2 = rodando (bloqueia) |
//! | 30 | `ipc_channel` | — | ponta a << 32 \| ponta b |
//! | 31 | `ipc_send` | rdi = ponta, rsi = ptr, rdx = len (≤ 64 KiB) | 0 |
//! | 32 | `ipc_recv` | rdi = ponta, rsi = prazo em ms | bytes da mensagem (lida com 21); -3 = nada no prazo (bloqueia) |
//! | 33 | `ipc_close` | rdi = ponta | 0 |
//! | 34 | `ipc_inherited` | — | bytes da resposta (u32 LE cada, lida com 21) |
//! | 35 | `wm_windows` | — | bytes da resposta (`host_common::wm::encode_windows`, lida com 21) (A4b) |
//! | 36 | `wm_focus` | rdi = id da janela | 0 |
//! | 37 | `wm_screen` | — | largura << 32 \| altura |
//! | 38 | `wm_desktop` | — | id da superfície da área de trabalho |
//! | 76 | `net` | rdi = pedido (ptr), rsi = len (≤ 128 KiB) | bytes da resposta (lida com 21); exige `net` (ADR-032) |
//! | 77 | `proc_kill` | rdi = id do filho (o de `proc_wait`) | 0 = ok; erro → `last_error` (I0) |
//! | 79 | `pkg` | rdi = op (0 index, 1 install, 2 list, 3 remove), rsi/rdx = nome, r10/r8 = dados (≤ 16 MiB); exige `pkg` | bytes da resposta (lidos com 21); erro → `last_error` (I4b) |
//! | 78 | `proc_kill_pid` | rdi = pid (de `sys_procs`); exige `proc-admin` | 0 = ok; erro → `last_error` (I0) |
//! | 66 | `settings_get` | rdi/rsi = chave (ptr, len) | bytes do valor (lidos com 21); vazio se a chave não existe |
//! | 67 | `settings_set` | rdi/rsi = chave, rdx/r10 = valor | 0; -1 + `last_error` se o valor é inválido (aplica na hora e grava em `/data/settings.cfg`) |
//! | 39 | `update_status` | — | bytes da resposta (`host_common::update::encode_status`, lida com 21) (C9b) |
//! | 40 | `update_install` | rdi = URL, rsi = len (≤ 2 KiB) | bytes da resposta (`encode_installed`, lida com 21; bloqueia no download) |
//! | 44 | `handle_blob` | rdi = tamanho (1..=1 MiB), rsi = direitos | handle (H1) |
//! | 45 | `handle_dup` | rdi = handle, rsi = máscara de direitos | handle novo, com `direitos & máscara` (exige DUP) |
//! | 46 | `handle_close` | rdi = handle | 0 |
//! | 47 | `handle_info` | rdi = handle | espécie << 32 \| direitos |
//! | 48 | `handle_read` | rdi = handle, rsi = deslocamento, rdx = ptr, r10 = len (≤ 64 KiB) | bytes lidos (exige READ) |
//! | 49 | `handle_write` | rdi = handle, rsi = deslocamento, rdx = ptr, r10 = len (≤ 64 KiB) | bytes gravados (exige WRITE) |
//! | 50 | `handle_open` | rdi = caminho, rsi = len, rdx = direitos \| `OPEN_CREATE` (0x100) | handle de arquivo da pasta pessoal; exige a capability `fs` |
//! | 51 | `handle_size` | rdi = handle | tamanho em bytes |
//! | 52 | `ipc_send_handle` | rdi = ponta, rsi = caminho, rdx = len (≤ 512), r10 = direitos | 0 (exige `ipc` e `fs`) |
//! | 54 | `ipc_send_surface` | rdi = ponta, rsi = superfície, rdx = direitos (1 present, 2 destroy, 4 transfer) | 0 (exige `ipc` e `gfx`) |
//! | 55 | `ipc_recv_surface` | rdi = ponta, rsi = prazo em ms | id local da superfície emprestada (bit 31 ligado); -3 = nada no prazo (bloqueia) |
//! | 56 | `handle_shared` | rdi = tamanho (1..=64 MiB), rsi = direitos | handle de memória compartilhada (G1) |
//! | 57 | `handle_map` | rdi = handle, rsi = prot (1 leitura, 2 escrita; exige READ / WRITE) | endereço do mapeamento |
//! | 58 | `handle_unmap` | rdi = endereço devolvido por `handle_map` | 0 |
//! | 59 | `ipc_send_object` | rdi = ponta, rsi = handle (exige TRANSFER), rdx = máscara de direitos | 0 (exige `ipc`) |
//! | 60 | `ipc_recv_object` | rdi = ponta, rsi = prazo em ms | handle novo; -3 = nada no prazo (bloqueia) |
//! | 61 | `fb_map` | rdi = ptr p/ 20 bytes (largura, altura, bytes por linha, bytes por pixel, formato 0 RGB/1 BGR/2 outro) | endereço do framebuffer; só processo de exibição |
//! | 62 | `input_grab` | — | 0; o processo de exibição passa a receber toda a entrada bruta (`input_poll`/`input_wait`); -13 se não for de exibição |
//! | 53 | `ipc_recv_handle` | rdi = ponta, rsi = prazo em ms | bytes da resposta (lida com 21): direitos u32 LE + caminho; -3 = nada no prazo (bloqueia) |
//!
//! `fs` ops: 0 read, 1 write, 2 list (listagem codificada por
//! `host_common::fs::encode_list`), 3 mkdir, 4 remove.
//!
//! Gráficos e entrada exigem as capabilities `gfx`/`input` do manifesto (o
//! kernel confere, além do runtime). Em erro, a mensagem fica em `last_error`.
//!
//! Erros são negativos: `-1` argumento inválido, `-12` sem memória,
//! `-38` syscall inexistente.

use alloc::string::{String, ToString};
use alloc::vec;

use x86_64::registers::control::Cr3;
use x86_64::structures::paging::{PageTable, PageTableFlags};

use super::{USER_END, USER_START};
use crate::arch::syscall::Regs;
use crate::{mm, sched};

pub const SYS_EXIT: u64 = 0;
pub const SYS_LOG: u64 = 1;
pub const SYS_YIELD: u64 = 2;
pub const SYS_GETPID: u64 = 3;
pub const SYS_TICKS: u64 = 4;
pub const SYS_MEM_GROW: u64 = 5;
pub const SYS_INPUT_LEN: u64 = 6;
pub const SYS_INPUT_READ: u64 = 7;
pub const SYS_RESULT: u64 = 8;
pub const SYS_GFX_CREATE: u64 = 9;
pub const SYS_GFX_PRESENT: u64 = 10;
pub const SYS_GFX_DESTROY: u64 = 11;
pub const SYS_INPUT_POLL: u64 = 12;
pub const SYS_LAST_ERROR: u64 = 13;
pub const SYS_CLOCK_MONOTONIC: u64 = 14;
pub const SYS_CLOCK_WALL: u64 = 15;
pub const SYS_RANDOM: u64 = 16;

pub const SYS_TERM_WRITE: u64 = 17;
pub const SYS_TERM_READ_LINE: u64 = 18;
pub const SYS_TERM_SIZE: u64 = 19;
pub const SYS_FS: u64 = 20;
pub const SYS_FS_REPLY: u64 = 21;
pub const SYS_PROC_RUN: u64 = 22;
pub const SYS_PROC_LIST: u64 = 23;
pub const SYS_TERM_READ_KEY: u64 = 24;
pub const SYS_STORAGE_DISKS: u64 = 25;
pub const SYS_STORAGE_READ: u64 = 26;
pub const SYS_INPUT_WAIT: u64 = 27;
pub const SYS_PROC_SPAWN: u64 = 28;
pub const SYS_PROC_WAIT: u64 = 29;
pub const SYS_IPC_CHANNEL: u64 = 30;
pub const SYS_IPC_SEND: u64 = 31;
pub const SYS_IPC_RECV: u64 = 32;
pub const SYS_IPC_CLOSE: u64 = 33;
pub const SYS_IPC_INHERITED: u64 = 34;
pub const SYS_WM_WINDOWS: u64 = 35;
pub const SYS_WM_FOCUS: u64 = 36;
pub const SYS_WM_SCREEN: u64 = 37;
pub const SYS_WM_DESKTOP: u64 = 38;
pub const SYS_UPDATE_STATUS: u64 = 39;
pub const SYS_UPDATE_INSTALL: u64 = 40;
pub const SYS_MEM_MAP: u64 = 41;
pub const SYS_MEM_PROTECT: u64 = 42;
pub const SYS_MEM_UNMAP: u64 = 43;
pub const SYS_HANDLE_BLOB: u64 = 44;
pub const SYS_HANDLE_DUP: u64 = 45;
pub const SYS_HANDLE_CLOSE: u64 = 46;
pub const SYS_HANDLE_INFO: u64 = 47;
pub const SYS_HANDLE_READ: u64 = 48;
pub const SYS_HANDLE_WRITE: u64 = 49;
pub const SYS_HANDLE_OPEN: u64 = 50;
pub const SYS_HANDLE_SIZE: u64 = 51;
pub const SYS_IPC_SEND_HANDLE: u64 = 52;
pub const SYS_IPC_RECV_HANDLE: u64 = 53;
pub const SYS_IPC_SEND_SURFACE: u64 = 54;
pub const SYS_IPC_RECV_SURFACE: u64 = 55;
pub const SYS_HANDLE_SHARED: u64 = 56;
pub const SYS_HANDLE_MAP: u64 = 57;
pub const SYS_HANDLE_UNMAP: u64 = 58;
pub const SYS_IPC_SEND_OBJECT: u64 = 59;
pub const SYS_IPC_RECV_OBJECT: u64 = 60;
pub const SYS_FB_MAP: u64 = 61;
pub const SYS_INPUT_GRAB: u64 = 62;
/// Swapchain com buffers compartilhados: `(id, count, out_ptr)` → handles; `(id, buffer)`; `(id)`.
pub const SYS_SWAP_CREATE: u64 = 63;
pub const SYS_SWAP_COMMIT: u64 = 64;
pub const SYS_SWAP_POLL: u64 = 65;
/// Preferências (`sora:app/settings`): `get(key ptr, len)` → bytes do valor (lidos com 21);
/// `set(key ptr, len, value ptr, len)` → 0, ou -1 com a mensagem em `last_error`.
pub const SYS_SETTINGS_GET: u64 = 66;
pub const SYS_SETTINGS_SET: u64 = 67;
/// Árvore do sistema e estatísticas (`sora:app/sysinfo`, ADR-026): `vfs_list(path ptr, len)` e
/// `vfs_volume(path ptr, len)` devolvem bytes (lidos com 21), `vfs_rename(from, to)` → 0 ou -1 +
/// `last_error`, `sys_stats()` e `sys_procs()` devolvem bytes. Formatos em `host_common::sysinfo`.
pub const SYS_VFS_LIST: u64 = 68;
pub const SYS_VFS_VOLUME: u64 = 69;
pub const SYS_VFS_RENAME: u64 = 70;
pub const SYS_SYS_STATS: u64 = 71;
pub const SYS_SYS_PROCS: u64 = 72;
/// Fluxos padrão ligados a pipes (U0, ADR-028): `stdio_write(fd, ptr, len)` → 0;
/// `stdio_read(block)` → bytes da resposta (lida com 21) ou `EOF`. Sem pipe: `STDIO_UNBOUND`
/// (o runtime usa o terminal).
pub const SYS_STDIO_WRITE: u64 = 73;
pub const SYS_STDIO_READ: u64 = 74;
/// Rede (`sora:app/net`, ADR-032): `net(ptr, len)` com o pedido codificado por
/// `host_common::net::wire` (≤ 128 KiB) → bytes da resposta (lida com 21); -1 + `last_error`.
pub const SYS_NET: u64 = 76;
pub const SYS_PROC_KILL: u64 = 77;
pub const SYS_PROC_KILL_PID: u64 = 78;
/// Pacotes (`sora:app/pkg`, I4b): `pkg(op, nome ptr/len, dados ptr/len)` → bytes da resposta (lidos com 21).
pub const SYS_PKG: u64 = 79;
/// Atualização em partes (`sora:app/update`, I6): `update_image(op, nome ptr/len, dados ptr/len)` → resposta (lida com 21).
pub const SYS_UPDATE_IMAGE: u64 = 80;
/// `storage.write` (I5c): `rdi` = disco, `rsi` = lba, `rdx`/`r10` = dados (ptr, len) → 0.
pub const SYS_STORAGE_WRITE: u64 = 81;
/// `surface.resize`: `rdi` = superfície, `rsi` = largura, `rdx` = altura → 0 (ou -1 + `last_error`).
pub const SYS_GFX_RESIZE: u64 = 82;
/// `power.off` (ADR-042): pede o desligamento (capability `power`) → 0 (ou -1 + `last_error`).
pub const SYS_POWER_OFF: u64 = 83;
/// Registra o diretório de trabalho do processo (UTF-8, até `MAX_CWD`); os filhos herdam.
pub const SYS_CWD_SET: u64 = 75;
const MAX_CWD: u64 = 1024;
/// O fluxo padrão não está ligado a um pipe.
const STDIO_UNBOUND: i64 = -4;
/// Bit de `handle_open`: cria o arquivo vazio se não existir.
pub const OPEN_CREATE: u64 = 0x100;
/// `ipc_recv`: nada chegou no prazo.
const IPC_NONE: i64 = -3;

/// "Fim da entrada" de `term_read_line`.
const EOF: i64 = -2;
const MAX_TERM_WRITE: u64 = 64 * 1024;

/// Maior pedido de `random` por syscall.
const MAX_RANDOM: u64 = 1024 * 1024;

/// Maior `present` aceito (64 MiB, o limite de memória de um app).
const MAX_PIXELS: u64 = 64 * 1024 * 1024;
const MAX_RECTS: u64 = 4096;

const EINVAL: i64 = -1;
const ENOMEM: i64 = -12;
const ENOSYS: i64 = -38;
const MAX_LOG: u64 = 1024;

pub fn handle(r: &mut Regs) -> i64 {
    match r.rax {
        SYS_EXIT => super::exit_current(r.rdi as i64),
        SYS_LOG => {
            match copy_from_user(r.rdi, r.rsi, MAX_LOG).and_then(|b| String::from_utf8(b).ok()) {
                Some(msg) => {
                    super::log_current(msg);
                    0
                }
                None => EINVAL,
            }
        }
        SYS_YIELD => {
            sched::yield_now();
            0
        }
        SYS_GETPID => sched::current() as i64,
        SYS_TICKS => crate::arch::apic::ticks() as i64,
        SYS_MEM_GROW => super::grow_heap(r.rdi).map_or(ENOMEM, |a| a as i64),
        SYS_MEM_MAP => super::mem_map(r.rdi, r.rsi).map_or(ENOMEM, |a| a as i64),
        SYS_MEM_PROTECT => super::mem_protect(r.rdi, r.rsi, r.rdx).map_or(EINVAL, |()| 0),
        SYS_HANDLE_BLOB => handle_result(super::with_handles(|t| {
            let obj = crate::handle::Object::blob(r.rdi as usize)?;
            t.insert(obj, r.rsi as u32)
        })
        .map(|h| h as i64)),
        SYS_HANDLE_SHARED => handle_result(super::with_handles(|t| {
            let obj = crate::handle::Object::shared(r.rdi as usize)?;
            t.insert(obj, r.rsi as u32)
        })
        .map(|h| h as i64)),
        SYS_HANDLE_MAP => handle_result(super::handle_map(r.rdi, r.rsi).map(|a| a as i64)),
        SYS_HANDLE_UNMAP => handle_result(super::handle_unmap(r.rdi).map(|()| 0i64)),
        SYS_IPC_SEND_OBJECT => fail_or(
            super::ipc_send_object(r.rdi as u32, r.rsi, r.rdx as u32),
            |()| 0,
        ),
        SYS_IPC_RECV_OBJECT => {
            match super::ipc_recv_object(r.rdi as u32, r.rsi.min(u32::MAX as u64) as u32) {
                Ok(Some(h)) => h as i64,
                Ok(None) => IPC_NONE,
                Err(e) => fail_or::<()>(Err(e), |()| 0),
            }
        }
        SYS_FB_MAP => match super::fb_map() {
            Ok((addr, info)) => {
                let mut rec = [0u8; 20];
                for (i, v) in info.iter().enumerate() {
                    rec[i * 4..i * 4 + 4].copy_from_slice(&v.to_le_bytes());
                }
                if copy_to_user(r.rdi, &rec) { addr as i64 } else { EINVAL }
            }
            Err(e) => fail_or::<()>(Err(e.into()), |()| 0),
        },
        SYS_INPUT_GRAB => {
            if super::is_display() {
                crate::input::grab(sched::current());
                0
            } else {
                -13
            }
        }
        SYS_HANDLE_DUP => handle_result(
            super::with_handles(|t| t.dup(r.rdi, r.rsi as u32)).map(|h| h as i64),
        ),
        SYS_HANDLE_CLOSE => handle_result(super::with_handles(|t| t.close(r.rdi)).map(|()| 0)),
        SYS_HANDLE_INFO => handle_result(
            super::with_handles(|t| t.info(r.rdi))
                .map(|(rights, kind)| ((kind as i64) << 32) | rights as i64),
        ),
        SYS_HANDLE_READ if r.r10 > HANDLE_IO_MAX => EINVAL,
        // A E/S (disco!) roda fora do lock dos processos: só o `Arc` do objeto sai da tabela.
        SYS_HANDLE_READ => match handle_object(r.rdi, crate::handle::READ)
            .and_then(|o| o.read(r.rsi, r.r10 as usize))
        {
            Ok(data) if copy_to_user(r.rdx, &data) => data.len() as i64,
            Ok(_) => EINVAL,
            Err(e) => handle_result::<i64>(Err(e)),
        },
        SYS_HANDLE_WRITE => match copy_from_user(r.rdx, r.r10, HANDLE_IO_MAX) {
            Some(data) => handle_result(
                handle_object(r.rdi, crate::handle::WRITE)
                    .and_then(|o| o.write(r.rsi, &data))
                    .map(|()| data.len() as i64),
            ),
            None => EINVAL,
        },
        SYS_HANDLE_OPEN => {
            let res = match copy_from_user(r.rdi, r.rsi, 512).and_then(|b| String::from_utf8(b).ok()) {
                Some(path) => super::handle_open(
                    &path,
                    (r.rdx & !OPEN_CREATE) as u32,
                    r.rdx & OPEN_CREATE != 0,
                ),
                None => Err("caminho inválido".into()),
            };
            fail_or(res, |h| h as i64)
        }
        SYS_HANDLE_SIZE => {
            handle_result(handle_object(r.rdi, 0).and_then(|o| o.size()).map(|n| n as i64))
        }
        SYS_MEM_UNMAP => super::mem_unmap(r.rdi, r.rsi).map_or(EINVAL, |()| 0),
        SYS_INPUT_LEN => super::input_len() as i64,
        SYS_INPUT_READ => match super::input_bytes() {
            Some(data) => {
                let n = (r.rsi as usize).min(data.len());
                if copy_to_user(r.rdi, &data[..n]) {
                    n as i64
                } else {
                    EINVAL
                }
            }
            None => 0,
        },
        SYS_RESULT => match copy_from_user(r.rdi, r.rsi, super::MAX_OUTPUT) {
            Some(data) => {
                super::set_output(data);
                0
            }
            None => EINVAL,
        },
        SYS_GFX_CREATE => {
            let r = copy_from_user(r.rdi, r.rsi, 1024)
                .and_then(|b| String::from_utf8(b).ok())
                .ok_or_else(|| String::from("título inválido"))
                .and_then(|t| super::gfx_create(&t, (r.rdx >> 32) as u32, r.rdx as u32));
            fail_or(r, |id| id as i64)
        }
        SYS_GFX_PRESENT => {
            let pixels = copy_from_user(r.rsi, r.rdx, MAX_PIXELS);
            let rects = (r.r8 <= MAX_RECTS)
                .then(|| copy_from_user(r.r10, r.r8 * 16, MAX_RECTS * 16))
                .flatten();
            let res = match (pixels, rects) {
                (Some(px), Some(raw)) => {
                    let u = |b: &[u8], i: usize| {
                        u32::from_le_bytes([b[i], b[i + 1], b[i + 2], b[i + 3]])
                    };
                    let damage: alloc::vec::Vec<_> = raw
                        .chunks_exact(16)
                        .map(|c| (u(c, 0), u(c, 4), u(c, 8), u(c, 12)))
                        .collect();
                    super::gfx_present(r.rdi as u32, px, &damage)
                }
                _ => Err("ponteiros de present inválidos".into()),
            };
            fail_or(res, |()| 0)
        }
        SYS_SWAP_CREATE => match super::swap_create(r.rdi as u32, r.rsi as u32) {
            Ok(handles) => {
                let mut raw = alloc::vec::Vec::new();
                for h in &handles {
                    raw.extend_from_slice(&h.to_le_bytes());
                }
                if copy_to_user(r.rdx, &raw) { 0 } else { EINVAL }
            }
            Err(None) => -38,
            Err(Some(e)) => fail_or::<()>(Err(e), |()| 0),
        },
        SYS_SWAP_COMMIT => {
            let res = fail_or(super::swap_commit(r.rdi as u32, r.rsi as u32), |()| 0);
            crate::compd::pump(); // o compositor vê o quadro já (sem travas aqui)
            res
        }
        SYS_SWAP_POLL => {
            crate::compd::pump();
            let got = super::swap_poll(r.rdi as u32);
            if got == 0 {
                // Nada devolvido ainda: o app está esperando o compositor, então cede a CPU a ele
                // (sem isso a espera dependia só da preempção por tempo).
                crate::sched::yield_now();
            }
            got as i64
        }
        SYS_GFX_DESTROY => {
            super::gfx_destroy(r.rdi as u32);
            0
        }
        SYS_GFX_RESIZE => fail_or(super::gfx_resize(r.rdi as u32, r.rsi as u32, r.rdx as u32), |()| 0),
        SYS_INPUT_POLL | SYS_INPUT_WAIT => match if r.rax == SYS_INPUT_WAIT {
            super::input_wait(r.rsi.min(u32::MAX as u64) as u32)
        } else {
            super::input_poll()
        } {
            Ok(Some(ev)) => {
                let mut rec = [0u8; 20];
                rec[0..4].copy_from_slice(&(ev.kind as u32).to_le_bytes());
                rec[4..8].copy_from_slice(&ev.surface.to_le_bytes());
                rec[8..12].copy_from_slice(&ev.code.to_le_bytes());
                rec[12..16].copy_from_slice(&ev.x.to_le_bytes());
                rec[16..20].copy_from_slice(&ev.y.to_le_bytes());
                if copy_to_user(r.rdi, &rec) { 1 } else { EINVAL }
            }
            Ok(None) => 0,
            Err(e) => fail_or::<()>(Err(e), |()| 0),
        },
        SYS_LAST_ERROR => {
            let msg = super::last_error();
            let n = (r.rsi as usize).min(msg.len());
            if copy_to_user(r.rdi, &msg.as_bytes()[..n]) {
                n as i64
            } else {
                EINVAL
            }
        }
        SYS_CLOCK_MONOTONIC => {
            let ns = crate::time::monotonic_ns();
            let res = crate::time::resolution_ns().to_le_bytes();
            if r.rdi == 0 || copy_to_user(r.rdi, &res) {
                ns as i64
            } else {
                EINVAL
            }
        }
        SYS_CLOCK_WALL => {
            let (s, n) = crate::time::wall();
            let mut rec = [0u8; 12];
            rec[..8].copy_from_slice(&s.to_le_bytes());
            rec[8..].copy_from_slice(&n.to_le_bytes());
            if copy_to_user(r.rdi, &rec) { 0 } else { EINVAL }
        }
        SYS_RANDOM => {
            if r.rsi > MAX_RANDOM {
                return fail_or::<()>(Err("random: pedido grande demais".into()), |()| 0);
            }
            let mut buf = vec![0u8; r.rsi as usize];
            // Falha fechado: sem entropia de hardware (RDRAND ou virtio-rng) não há aleatório.
            if crate::rng::fill_secure(&mut buf).is_err() {
                return fail_or::<()>(Err("sem entropia de hardware (aleatório falha fechado)".into()), |()| 0);
            }
            if copy_to_user(r.rdi, &buf) { 0 } else { EINVAL }
        }
        SYS_TERM_WRITE => {
            let r = copy_from_user(r.rdi, r.rsi, MAX_TERM_WRITE)
                .ok_or_else(|| String::from("texto inválido"))
                .map(|b| String::from_utf8_lossy(&b).into_owned())
                .and_then(|t| super::term_write(&t));
            fail_or(r, |()| 0)
        }
        SYS_TERM_READ_LINE => match super::term_read_line() {
            Ok(Some(line)) => {
                let n = (r.rsi as usize).min(line.len());
                if copy_to_user(r.rdi, &line.as_bytes()[..n]) {
                    n as i64
                } else {
                    EINVAL
                }
            }
            Ok(None) => EOF,
            Err(e) => fail_or::<()>(Err(e), |()| 0),
        },
        SYS_TERM_SIZE => ((crate::gui::TERM_COLS as i64) << 32) | crate::gui::TERM_ROWS as i64,
        SYS_FS => {
            let path = copy_from_user(r.rsi, r.rdx, 1024).and_then(|b| String::from_utf8(b).ok());
            let data = copy_from_user(r.r10, r.r8, sora_host_common::fs::MAX_FILE as u64);
            let res = match (path, data) {
                (Some(p), Some(d)) => super::fs_call(r.rdi, &p, &d),
                (None, _) => Err("caminho inválido".into()),
                (_, None) => Err(sora_host_common::fs::FsError::TooLarge.to_string()),
            };
            fail_or(res, |n| n as i64)
        }
        SYS_PROC_RUN => {
            let name = copy_from_user(r.rdi, r.rsi, 64).and_then(|b| String::from_utf8(b).ok());
            let args = copy_from_user(r.rdx, r.r10, 64 * 1024)
                .and_then(|b| sora_host_common::proc::decode_args(&b));
            let res = match (name, args) {
                (Some(n), Some(a)) => super::proc_run(&n, a),
                _ => Err("nome ou argumentos inválidos".into()),
            };
            fail_or(res, |()| 0)
        }
        SYS_TERM_READ_KEY => match super::term_read_key() {
            Ok(Some(k)) => {
                let mut rec = [0u8; 12];
                rec[0..4].copy_from_slice(&(k.code as u32).to_le_bytes());
                rec[4..8].copy_from_slice(&(k.ch as u32).to_le_bytes());
                rec[8..12].copy_from_slice(&u32::from(k.ctrl).to_le_bytes());
                if copy_to_user(r.rdi, &rec) { 1 } else { EINVAL }
            }
            Ok(None) => EOF,
            Err(e) => fail_or::<()>(Err(e), |()| 0),
        },
        SYS_STORAGE_DISKS => fail_or(super::storage_disks(), |n| n as i64),
        SYS_STORAGE_READ => fail_or(
            super::storage_read(r.rdi as u32, r.rsi, r.rdx as u32),
            |n| n as i64,
        ),
        SYS_STORAGE_WRITE => {
            let res = match copy_from_user(r.rdx, r.r10, 1 << 20) {
                Some(d) => super::storage_write(r.rdi as u32, r.rsi, &d),
                None => Err("quantidade inválida: escrita grande demais".into()),
            };
            fail_or(res, |()| 0)
        }
        SYS_PROC_LIST => fail_or(super::proc_list(), |n| n as i64),
        SYS_PROC_SPAWN => {
            let all = copy_from_user(r.rdi, r.rsi, 64 * 1024)
                .and_then(|b| sora_host_common::proc::decode_args(&b));
            let ends = copy_from_user(
                r.rdx,
                r.r10.saturating_mul(4),
                4 * sora_host_common::ipc::MAX_ENDS as u64,
            );
            let res = match (all, ends) {
                (Some(all), Some(ends)) if !all.is_empty() => {
                    let ends: alloc::vec::Vec<u32> = ends
                        .chunks_exact(4)
                        .map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
                        .collect();
                    super::proc_spawn(&all[0], all[1..].to_vec(), &ends, (r.r8 & 7) as u8)
                }
                _ => Err("nome, argumentos ou pontas inválidos".into()),
            };
            fail_or(res, |id| id as i64)
        }
        SYS_PROC_WAIT => match super::proc_wait(r.rdi as u32, r.rsi.min(u32::MAX as u64) as u32) {
            Ok(None) => 2,
            Ok(Some(Ok(()))) => 0,
            Ok(Some(Err(msg))) => {
                super::set_last_error(msg);
                1
            }
            Err(e) => fail_or::<()>(Err(e), |()| 0),
        },
        SYS_PKG => {
            let name = copy_from_user(r.rsi, r.rdx, 64).and_then(|b| String::from_utf8(b).ok());
            let data = copy_from_user(r.r10, r.r8, crate::pkg::MAX_DATA);
            let res = match (name, data) {
                (Some(n), Some(d)) => super::pkg_call(r.rdi, &n, &d),
                (None, _) => Err("nome inválido".into()),
                (_, None) => Err("pacote grande demais para o Core (máximo 16 MiB)".into()),
            };
            fail_or(res, |bytes| {
                let n = bytes.len() as i64;
                super::set_reply(bytes);
                n
            })
        }
        SYS_UPDATE_IMAGE => {
            let name = copy_from_user(r.rsi, r.rdx, 64).and_then(|b| String::from_utf8(b).ok());
            let data = copy_from_user(r.r10, r.r8, sora_sysimg::MAX_IMAGE);
            let res = match (name, data) {
                (Some(n), Some(d)) => super::update_image_call(r.rdi, &n, &d),
                (None, _) => Err("nome inválido".into()),
                (_, None) => Err("pedaço grande demais".into()),
            };
            fail_or(res, |bytes| {
                let n = bytes.len() as i64;
                super::set_reply(bytes);
                n
            })
        }
        SYS_PROC_KILL => fail_or(super::proc_kill(r.rdi as u32), |()| 0),
        SYS_PROC_KILL_PID => fail_or(super::proc_kill_pid(r.rdi as u32), |()| 0),
        SYS_POWER_OFF => fail_or(super::power_off(), |()| 0),
        SYS_STDIO_WRITE => {
            let data = copy_from_user(r.rsi, r.rdx, sora_host_common::ipc::MAX_MSG as u64);
            match data {
                Some(d) => match super::stdio_write(r.rdi as usize, &d) {
                    Ok(true) => 0,
                    Ok(false) => STDIO_UNBOUND,
                    Err(e) => fail_or::<()>(Err(e), |()| 0),
                },
                None => EINVAL,
            }
        }
        SYS_STDIO_READ => match super::stdio_read(r.rdi != 0) {
            Ok(Some(Some(b))) => {
                let n = b.len();
                super::set_reply(b);
                n as i64
            }
            Ok(Some(None)) => EOF,
            Ok(None) => STDIO_UNBOUND,
            Err(e) => fail_or::<()>(Err(e), |()| 0),
        },
        SYS_CWD_SET => match copy_from_user(r.rdi, r.rsi, MAX_CWD).and_then(|b| String::from_utf8(b).ok()) {
            Some(cwd) => {
                super::set_cwd(cwd);
                0
            }
            None => EINVAL,
        },
        SYS_IPC_CHANNEL => fail_or(super::ipc_channel(), |(a, b)| ((a as i64) << 32) | b as i64),
        SYS_IPC_SEND => {
            let len = r.rdx.min(sora_host_common::ipc::MAX_MSG as u64 + 1);
            let res = match copy_from_user(r.rsi, len, sora_host_common::ipc::MAX_MSG as u64 + 1) {
                Some(msg) => super::ipc_send(r.rdi as u32, &msg),
                None => Err("mensagem inválida".into()),
            };
            fail_or(res, |()| 0)
        }
        SYS_IPC_RECV => match super::ipc_recv(r.rdi as u32, r.rsi.min(u32::MAX as u64) as u32) {
            Ok(Some(n)) => n as i64,
            Ok(None) => IPC_NONE,
            Err(e) => fail_or::<()>(Err(e), |()| 0),
        },
        SYS_IPC_SEND_HANDLE => {
            let res = match copy_from_user(r.rsi, r.rdx, 512).and_then(|b| String::from_utf8(b).ok()) {
                Some(path) => super::ipc_send_grant(
                    r.rdi as u32,
                    sora_host_common::ipc::Grant {
                        path,
                        rights: r.r10 as u32,
                    },
                ),
                None => Err("caminho inválido".into()),
            };
            fail_or(res, |()| 0)
        }
        SYS_IPC_SEND_SURFACE => fail_or(
            super::ipc_send_surface(r.rdi as u32, r.rsi as u32, r.rdx as u32),
            |()| 0,
        ),
        SYS_IPC_RECV_SURFACE => {
            match super::ipc_recv_surface(r.rdi as u32, r.rsi.min(u32::MAX as u64) as u32) {
                Ok(Some(id)) => id as i64,
                Ok(None) => IPC_NONE,
                Err(e) => fail_or::<()>(Err(e), |()| 0),
            }
        }
        SYS_IPC_RECV_HANDLE => {
            match super::ipc_recv_grant(r.rdi as u32, r.rsi.min(u32::MAX as u64) as u32) {
                Ok(Some(n)) => n as i64,
                Ok(None) => IPC_NONE,
                Err(e) => fail_or::<()>(Err(e), |()| 0),
            }
        }
        SYS_IPC_CLOSE => fail_or(super::ipc_close(r.rdi as u32), |()| 0),
        SYS_IPC_INHERITED => fail_or(super::ipc_inherited(), |n| n as i64),
        SYS_WM_WINDOWS => fail_or(super::wm_windows(), |n| n as i64),
        SYS_WM_FOCUS => fail_or(super::wm_focus(r.rdi as u32), |()| 0),
        SYS_WM_SCREEN => fail_or(super::wm_screen(), |(w, h)| ((w as i64) << 32) | h as i64),
        SYS_WM_DESKTOP => fail_or(super::wm_desktop(), |id| id as i64),
        SYS_UPDATE_STATUS => fail_or(super::update_status(), |n| n as i64),
        SYS_UPDATE_INSTALL => {
            let res =
                match copy_from_user(r.rdi, r.rsi, 2048).and_then(|b| String::from_utf8(b).ok()) {
                    Some(url) => super::update_install(&url),
                    None => Err("URL inválida".into()),
                };
            fail_or(res, |n| n as i64)
        }
        SYS_NET => {
            let res = match copy_from_user(r.rdi, r.rsi, 128 * 1024) {
                Some(req) => super::net_call(&req),
                None => Err(String::from("pedido de rede inválido")),
            };
            fail_or(res, |n| n as i64)
        }
        SYS_SETTINGS_GET => {
            let key = copy_from_user(r.rdi, r.rsi, 64).and_then(|b| String::from_utf8(b).ok());
            let value = key.map(|k| crate::settings::get(&k)).unwrap_or_default();
            let n = value.len() as i64;
            super::set_reply(value.into_bytes());
            n
        }
        SYS_VFS_LIST | SYS_VFS_VOLUME => {
            let path = copy_from_user(r.rdi, r.rsi, 1024).and_then(|b| String::from_utf8(b).ok());
            let res = match path {
                None => Err(String::from("caminho inválido")),
                Some(p) if r.rax == SYS_VFS_LIST => {
                    crate::sysinfo::list(&p).map(|v| sora_host_common::sysinfo::encode_entries(&v))
                }
                Some(p) => crate::sysinfo::volume(&p).map(|v| sora_host_common::sysinfo::encode_volume(&v)),
            };
            fail_or(res, |bytes| {
                let n = bytes.len() as i64;
                super::set_reply(bytes);
                n
            })
        }
        SYS_VFS_RENAME => {
            let from = copy_from_user(r.rdi, r.rsi, 1024).and_then(|b| String::from_utf8(b).ok());
            let to = copy_from_user(r.rdx, r.r10, 1024).and_then(|b| String::from_utf8(b).ok());
            let res = match (from, to) {
                (Some(f), Some(t)) => crate::sysinfo::rename(&f, &t),
                _ => Err(String::from("caminho inválido")),
            };
            fail_or(res, |()| 0)
        }
        SYS_SYS_STATS | SYS_SYS_PROCS => {
            let bytes = if r.rax == SYS_SYS_STATS {
                sora_host_common::sysinfo::encode_stats(&crate::sysinfo::stats())
            } else {
                sora_host_common::sysinfo::encode_procs(&crate::sysinfo::procs())
            };
            let n = bytes.len() as i64;
            super::set_reply(bytes);
            n
        }
        SYS_SETTINGS_SET => {
            let key = copy_from_user(r.rdi, r.rsi, 64).and_then(|b| String::from_utf8(b).ok());
            let value = copy_from_user(r.rdx, r.r10, 256).and_then(|b| String::from_utf8(b).ok());
            let res = match (key, value) {
                (Some(k), Some(v)) => crate::settings::set(&k, &v),
                _ => Err("chave ou valor inválidos".into()),
            };
            fail_or(res, |()| 0)
        }
        SYS_FS_REPLY => {
            let reply = super::take_reply();
            let n = (r.rsi as usize).min(reply.len());
            if copy_to_user(r.rdi, &reply[..n]) {
                n as i64
            } else {
                EINVAL
            }
        }
        _ => ENOSYS,
    }
}

/// Em erro, guarda a mensagem (lida com `last_error`) e devolve -1.
/// Máximo por `handle_read`/`handle_write`.
const HANDLE_IO_MAX: u64 = 64 * 1024;

/// O objeto de `h` (exigindo `need`), tirado da tabela com o lock solto logo em seguida.
fn handle_object(
    h: u64,
    need: u32,
) -> Result<alloc::sync::Arc<crate::handle::Object>, crate::handle::Error> {
    super::with_handles(|t| t.get(h, need)).map(|(obj, _)| obj)
}

/// Erros de handle: `-9` handle inválido, `-13` sem o direito, `-1` argumento inválido, `-24` cheia.
fn handle_result<T: Into<i64>>(r: Result<T, crate::handle::Error>) -> i64 {
    use crate::handle::Error;
    match r {
        Ok(v) => v.into(),
        Err(Error::BadHandle) => -9,
        Err(Error::Denied) => -13,
        Err(Error::Invalid) => EINVAL,
        Err(Error::Full) => -24,
        Err(Error::Io) => -5,
    }
}

fn fail_or<T>(r: Result<T, String>, ok: impl FnOnce(T) -> i64) -> i64 {
    match r {
        Ok(v) => ok(v),
        Err(msg) => {
            super::set_last_error(msg);
            EINVAL
        }
    }
}

/// A página de `vaddr` está mapeada com permissão de usuário (e de escrita,
/// se `write`) no espaço ativo?
fn user_page_ok(vaddr: u64, write: bool) -> bool {
    let (p4, _) = Cr3::read();
    let mut table = p4.start_address().as_u64();
    let indexes = [
        (vaddr >> 39) & 0x1FF,
        (vaddr >> 30) & 0x1FF,
        (vaddr >> 21) & 0x1FF,
        (vaddr >> 12) & 0x1FF,
    ];
    for idx in indexes {
        // SAFETY: tabelas de página em RAM, acessíveis pelo mapeamento físico;
        // só leitura.
        let entry = unsafe { &(&*mm::phys_to_virt(table).as_ptr::<PageTable>())[idx as usize] };
        let flags = entry.flags();
        if !flags.contains(PageTableFlags::PRESENT | PageTableFlags::USER_ACCESSIBLE)
            || flags.contains(PageTableFlags::HUGE_PAGE)
        {
            return false;
        }
        if write && !flags.contains(PageTableFlags::WRITABLE) {
            return false;
        }
        table = entry.addr().as_u64();
    }
    true
}

fn user_range_ok(ptr: u64, len: u64, write: bool) -> bool {
    let Some(end) = ptr.checked_add(len) else {
        return false;
    };
    if ptr < USER_START || end > USER_END {
        return false;
    }
    let mut page = ptr & !0xFFF;
    while page < end {
        if !user_page_ok(page, write) {
            return false;
        }
        page += 4096;
    }
    true
}

/// Copia `data` para a memória do processo, validando faixa e permissões.
fn copy_to_user(ptr: u64, data: &[u8]) -> bool {
    if data.is_empty() {
        return true;
    }
    if !user_range_ok(ptr, data.len() as u64, true) {
        return false;
    }
    // SAFETY: páginas presentes, de usuário e graváveis no CR3 ativo; SMAP
    // aberto só durante a cópia.
    crate::arch::cpu::user_access(|| unsafe {
        core::ptr::copy_nonoverlapping(data.as_ptr(), ptr as *mut u8, data.len())
    });
    true
}

/// Copia `len` bytes da memória do processo, validando faixa e permissões.
fn copy_from_user(ptr: u64, len: u64, max: u64) -> Option<alloc::vec::Vec<u8>> {
    // Lista vazia: o Rust/a ABI canônica passam um ponteiro "pendurado"
    // (alinhado, não nulo, sem memória atrás). Nada a copiar, nada a validar.
    if len == 0 {
        return Some(alloc::vec::Vec::new());
    }
    if len > max || !user_range_ok(ptr, len, false) {
        return None;
    }
    let mut buf = vec![0u8; len as usize];
    // SAFETY: todas as páginas da faixa estão mapeadas para o processo atual
    // (CR3 ativo); SMAP aberto só durante a cópia.
    crate::arch::cpu::user_access(|| unsafe {
        core::ptr::copy_nonoverlapping(ptr as *const u8, buf.as_mut_ptr(), len as usize)
    });
    Some(buf)
}
