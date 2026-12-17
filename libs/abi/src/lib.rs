//! `sora-abi` — a ABI de syscalls do SORAOS Core (x86_64) e as constantes compartilhadas entre o
//! kernel e o user-space (`user/appvm`): **a fonte única** dos números de syscall, dos códigos de
//! erro, dos direitos de handle e dos limites.
//!
//! # Convenção de chamada
//! `int 0x80`; número em `rax`; argumentos em `rdi`, `rsi`, `rdx`, `r10`, `r8`, `r9`; resultado em
//! `rax`. Um resultado negativo é um erro ([`err`]); o resto é sucesso (muitas chamadas devolvem um
//! tamanho, um id ou um handle). A mensagem do último erro, em texto, vem de [`syscall::SYS_LAST_ERROR`].
//! Os argumentos e retornos de cada chamada estão na tabela de `kernel/src/process/syscall.rs`.
//!
//! Os apps WASM não usam isto direto: falam a ABI WIT `sora:app` (`docs/abi.md`), que o `appvm`
//! traduz para estas syscalls. Aqui está só a camada de baixo.
//!
//! O número de uma syscall nunca muda nem é reaproveitado ([`syscall::ALL`] e os testes conferem:
//! sem buracos, sem repetição). Chamada nova = próximo número livre.

#![no_std]

#[cfg(test)]
extern crate std;

#[cfg(test)]
use std::{vec::Vec};

/// Números de syscall (`rax`).
pub mod syscall {
    /// `exit`.
    pub const SYS_EXIT: u64 = 0;
    /// `log`.
    pub const SYS_LOG: u64 = 1;
    /// `yield`.
    pub const SYS_YIELD: u64 = 2;
    /// `getpid`.
    pub const SYS_GETPID: u64 = 3;
    /// `ticks`.
    pub const SYS_TICKS: u64 = 4;
    /// `mem_grow`.
    pub const SYS_MEM_GROW: u64 = 5;
    /// `input_len`.
    pub const SYS_INPUT_LEN: u64 = 6;
    /// `input_read`.
    pub const SYS_INPUT_READ: u64 = 7;
    /// `result`.
    pub const SYS_RESULT: u64 = 8;
    /// `gfx_create`.
    pub const SYS_GFX_CREATE: u64 = 9;
    /// `gfx_present`.
    pub const SYS_GFX_PRESENT: u64 = 10;
    /// `gfx_destroy`.
    pub const SYS_GFX_DESTROY: u64 = 11;
    /// `input_poll`.
    pub const SYS_INPUT_POLL: u64 = 12;
    /// `last_error`.
    pub const SYS_LAST_ERROR: u64 = 13;
    /// `clock_monotonic`.
    pub const SYS_CLOCK_MONOTONIC: u64 = 14;
    /// `clock_wall`.
    pub const SYS_CLOCK_WALL: u64 = 15;
    /// `random`.
    pub const SYS_RANDOM: u64 = 16;
    /// `term_write`.
    pub const SYS_TERM_WRITE: u64 = 17;
    /// `term_read_line`.
    pub const SYS_TERM_READ_LINE: u64 = 18;
    /// `term_size`.
    pub const SYS_TERM_SIZE: u64 = 19;
    /// `fs`.
    pub const SYS_FS: u64 = 20;
    /// `fs_reply`.
    pub const SYS_FS_REPLY: u64 = 21;
    /// `proc_run`.
    pub const SYS_PROC_RUN: u64 = 22;
    /// `proc_list`.
    pub const SYS_PROC_LIST: u64 = 23;
    /// `term_read_key`.
    pub const SYS_TERM_READ_KEY: u64 = 24;
    /// `storage_disks`.
    pub const SYS_STORAGE_DISKS: u64 = 25;
    /// `storage_read`.
    pub const SYS_STORAGE_READ: u64 = 26;
    /// `input_wait`.
    pub const SYS_INPUT_WAIT: u64 = 27;
    /// `proc_spawn`.
    pub const SYS_PROC_SPAWN: u64 = 28;
    /// `proc_wait`.
    pub const SYS_PROC_WAIT: u64 = 29;
    /// `ipc_channel`.
    pub const SYS_IPC_CHANNEL: u64 = 30;
    /// `ipc_send`.
    pub const SYS_IPC_SEND: u64 = 31;
    /// `ipc_recv`.
    pub const SYS_IPC_RECV: u64 = 32;
    /// `ipc_close`.
    pub const SYS_IPC_CLOSE: u64 = 33;
    /// `ipc_inherited`.
    pub const SYS_IPC_INHERITED: u64 = 34;
    /// `wm_windows`.
    pub const SYS_WM_WINDOWS: u64 = 35;
    /// `wm_focus`.
    pub const SYS_WM_FOCUS: u64 = 36;
    /// `wm_screen`.
    pub const SYS_WM_SCREEN: u64 = 37;
    /// `wm_desktop`.
    pub const SYS_WM_DESKTOP: u64 = 38;
    /// `update_status`.
    pub const SYS_UPDATE_STATUS: u64 = 39;
    /// `update_install`.
    pub const SYS_UPDATE_INSTALL: u64 = 40;
    pub const SYS_MEM_MAP: u64 = 41;
    pub const SYS_MEM_PROTECT: u64 = 42;
    pub const SYS_MEM_UNMAP: u64 = 43;
    /// `handle_blob`.
    pub const SYS_HANDLE_BLOB: u64 = 44;
    /// `handle_dup`.
    pub const SYS_HANDLE_DUP: u64 = 45;
    /// `handle_close`.
    pub const SYS_HANDLE_CLOSE: u64 = 46;
    /// `handle_info`.
    pub const SYS_HANDLE_INFO: u64 = 47;
    /// `handle_read`.
    pub const SYS_HANDLE_READ: u64 = 48;
    /// `handle_write`.
    pub const SYS_HANDLE_WRITE: u64 = 49;
    /// `handle_open`.
    pub const SYS_HANDLE_OPEN: u64 = 50;
    /// `handle_size`.
    pub const SYS_HANDLE_SIZE: u64 = 51;
    /// `ipc_send_handle`.
    pub const SYS_IPC_SEND_HANDLE: u64 = 52;
    /// `ipc_recv_handle`.
    pub const SYS_IPC_RECV_HANDLE: u64 = 53;
    /// `ipc_send_surface`.
    pub const SYS_IPC_SEND_SURFACE: u64 = 54;
    /// `ipc_recv_surface`.
    pub const SYS_IPC_RECV_SURFACE: u64 = 55;
    /// `handle_shared`.
    pub const SYS_HANDLE_SHARED: u64 = 56;
    /// `handle_map`.
    pub const SYS_HANDLE_MAP: u64 = 57;
    /// `handle_unmap`.
    pub const SYS_HANDLE_UNMAP: u64 = 58;
    /// `ipc_send_object`.
    pub const SYS_IPC_SEND_OBJECT: u64 = 59;
    /// `ipc_recv_object`.
    pub const SYS_IPC_RECV_OBJECT: u64 = 60;
    /// `fb_map`.
    pub const SYS_FB_MAP: u64 = 61;
    /// `input_grab`.
    pub const SYS_INPUT_GRAB: u64 = 62;
    pub const SYS_SWAP_CREATE: u64 = 63;
    pub const SYS_SWAP_COMMIT: u64 = 64;
    pub const SYS_SWAP_POLL: u64 = 65;
    /// `settings_get`.
    pub const SYS_SETTINGS_GET: u64 = 66;
    /// `settings_set`.
    pub const SYS_SETTINGS_SET: u64 = 67;
    pub const SYS_VFS_LIST: u64 = 68;
    pub const SYS_VFS_VOLUME: u64 = 69;
    pub const SYS_VFS_RENAME: u64 = 70;
    pub const SYS_SYS_STATS: u64 = 71;
    pub const SYS_SYS_PROCS: u64 = 72;
    pub const SYS_STDIO_WRITE: u64 = 73;
    pub const SYS_STDIO_READ: u64 = 74;
    pub const SYS_CWD_SET: u64 = 75;
    /// `net`.
    pub const SYS_NET: u64 = 76;
    /// `proc_kill`.
    pub const SYS_PROC_KILL: u64 = 77;
    /// `proc_kill_pid`.
    pub const SYS_PROC_KILL_PID: u64 = 78;
    /// `pkg`.
    pub const SYS_PKG: u64 = 79;
    pub const SYS_UPDATE_IMAGE: u64 = 80;
    /// `storage_write`.
    pub const SYS_STORAGE_WRITE: u64 = 81;
    pub const SYS_GFX_RESIZE: u64 = 82;
    pub const SYS_POWER_OFF: u64 = 83;

    /// Toda syscall, em ordem de número: (número, nome da função no kernel).
    pub const ALL: [(u64, &str); 84] = [
        (SYS_EXIT, "exit"),
        (SYS_LOG, "log"),
        (SYS_YIELD, "yield"),
        (SYS_GETPID, "getpid"),
        (SYS_TICKS, "ticks"),
        (SYS_MEM_GROW, "mem_grow"),
        (SYS_INPUT_LEN, "input_len"),
        (SYS_INPUT_READ, "input_read"),
        (SYS_RESULT, "result"),
        (SYS_GFX_CREATE, "gfx_create"),
        (SYS_GFX_PRESENT, "gfx_present"),
        (SYS_GFX_DESTROY, "gfx_destroy"),
        (SYS_INPUT_POLL, "input_poll"),
        (SYS_LAST_ERROR, "last_error"),
        (SYS_CLOCK_MONOTONIC, "clock_monotonic"),
        (SYS_CLOCK_WALL, "clock_wall"),
        (SYS_RANDOM, "random"),
        (SYS_TERM_WRITE, "term_write"),
        (SYS_TERM_READ_LINE, "term_read_line"),
        (SYS_TERM_SIZE, "term_size"),
        (SYS_FS, "fs"),
        (SYS_FS_REPLY, "fs_reply"),
        (SYS_PROC_RUN, "proc_run"),
        (SYS_PROC_LIST, "proc_list"),
        (SYS_TERM_READ_KEY, "term_read_key"),
        (SYS_STORAGE_DISKS, "storage_disks"),
        (SYS_STORAGE_READ, "storage_read"),
        (SYS_INPUT_WAIT, "input_wait"),
        (SYS_PROC_SPAWN, "proc_spawn"),
        (SYS_PROC_WAIT, "proc_wait"),
        (SYS_IPC_CHANNEL, "ipc_channel"),
        (SYS_IPC_SEND, "ipc_send"),
        (SYS_IPC_RECV, "ipc_recv"),
        (SYS_IPC_CLOSE, "ipc_close"),
        (SYS_IPC_INHERITED, "ipc_inherited"),
        (SYS_WM_WINDOWS, "wm_windows"),
        (SYS_WM_FOCUS, "wm_focus"),
        (SYS_WM_SCREEN, "wm_screen"),
        (SYS_WM_DESKTOP, "wm_desktop"),
        (SYS_UPDATE_STATUS, "update_status"),
        (SYS_UPDATE_INSTALL, "update_install"),
        (SYS_MEM_MAP, "mem_map"),
        (SYS_MEM_PROTECT, "mem_protect"),
        (SYS_MEM_UNMAP, "mem_unmap"),
        (SYS_HANDLE_BLOB, "handle_blob"),
        (SYS_HANDLE_DUP, "handle_dup"),
        (SYS_HANDLE_CLOSE, "handle_close"),
        (SYS_HANDLE_INFO, "handle_info"),
        (SYS_HANDLE_READ, "handle_read"),
        (SYS_HANDLE_WRITE, "handle_write"),
        (SYS_HANDLE_OPEN, "handle_open"),
        (SYS_HANDLE_SIZE, "handle_size"),
        (SYS_IPC_SEND_HANDLE, "ipc_send_handle"),
        (SYS_IPC_RECV_HANDLE, "ipc_recv_handle"),
        (SYS_IPC_SEND_SURFACE, "ipc_send_surface"),
        (SYS_IPC_RECV_SURFACE, "ipc_recv_surface"),
        (SYS_HANDLE_SHARED, "handle_shared"),
        (SYS_HANDLE_MAP, "handle_map"),
        (SYS_HANDLE_UNMAP, "handle_unmap"),
        (SYS_IPC_SEND_OBJECT, "ipc_send_object"),
        (SYS_IPC_RECV_OBJECT, "ipc_recv_object"),
        (SYS_FB_MAP, "fb_map"),
        (SYS_INPUT_GRAB, "input_grab"),
        (SYS_SWAP_CREATE, "swap_create"),
        (SYS_SWAP_COMMIT, "swap_commit"),
        (SYS_SWAP_POLL, "swap_poll"),
        (SYS_SETTINGS_GET, "settings_get"),
        (SYS_SETTINGS_SET, "settings_set"),
        (SYS_VFS_LIST, "vfs_list"),
        (SYS_VFS_VOLUME, "vfs_volume"),
        (SYS_VFS_RENAME, "vfs_rename"),
        (SYS_SYS_STATS, "sys_stats"),
        (SYS_SYS_PROCS, "sys_procs"),
        (SYS_STDIO_WRITE, "stdio_write"),
        (SYS_STDIO_READ, "stdio_read"),
        (SYS_CWD_SET, "cwd_set"),
        (SYS_NET, "net"),
        (SYS_PROC_KILL, "proc_kill"),
        (SYS_PROC_KILL_PID, "proc_kill_pid"),
        (SYS_PKG, "pkg"),
        (SYS_UPDATE_IMAGE, "update_image"),
        (SYS_STORAGE_WRITE, "storage_write"),
        (SYS_GFX_RESIZE, "gfx_resize"),
        (SYS_POWER_OFF, "power_off"),
    ];

    /// Nome de uma syscall, ou `None` se o número não existe.
    pub fn name(n: u64) -> Option<&'static str> {
        ALL.get(usize::try_from(n).ok()?).filter(|(k, _)| *k == n).map(|(_, s)| *s)
    }
}

/// Códigos de erro (resultado negativo em `rax`). Valores do estilo errno quando há equivalente.
pub mod err {
    /// Argumento inválido (também o erro genérico: o texto vem de `last_error`).
    pub const EINVAL: i64 = -1;
    /// Fim da entrada (`term_read_line`, `term_read_key`, `stdio_read`).
    pub const EOF: i64 = -2;
    /// Nada chegou no prazo (`ipc_recv*`).
    pub const IPC_NONE: i64 = -3;
    /// O fluxo padrão não está ligado a um pipe (o runtime usa o terminal).
    pub const STDIO_UNBOUND: i64 = -4;
    /// Handle inválido.
    pub const EBADF: i64 = -9;
    /// Sem memória.
    pub const ENOMEM: i64 = -12;
    /// Sem o direito ou sem a capability.
    pub const EACCES: i64 = -13;
    /// Tabela de handles cheia.
    pub const EMFILE: i64 = -24;
    /// Syscall inexistente.
    pub const ENOSYS: i64 = -38;
}

/// Direitos de um handle (máscara de `handle_*`).
pub mod rights {
    pub const READ: u32 = 1;
    pub const WRITE: u32 = 2;
    pub const DUP: u32 = 4;
    pub const TRANSFER: u32 = 8;
    pub const ALL: u32 = READ | WRITE | DUP | TRANSFER;
}

/// Proteção de `handle_map`.
pub mod prot {
    pub const READ: u64 = 1;
    pub const WRITE: u64 = 2;
}

/// Direitos de uma superfície emprestada por `ipc_send_surface`.
pub mod surface_rights {
    pub const PRESENT: u64 = 1;
    pub const DESTROY: u64 = 2;
    pub const TRANSFER: u64 = 4;
}

/// Operações de `fs` (`rdi`).
pub mod fs_op {
    pub const READ: u64 = 0;
    pub const WRITE: u64 = 1;
    pub const LIST: u64 = 2;
    pub const MKDIR: u64 = 3;
    pub const REMOVE: u64 = 4;
    /// `path` = origem; dados = destino (UTF-8).
    pub const RENAME: u64 = 5;
}

/// Operações de `pkg` (`rdi`).
pub mod pkg_op {
    pub const INDEX: u64 = 0;
    pub const INSTALL: u64 = 1;
    pub const LIST: u64 = 2;
    pub const REMOVE: u64 = 3;
}

/// Resultados de `proc_wait`.
pub mod wait {
    /// O filho terminou bem.
    pub const OK: i64 = 0;
    /// O filho terminou com erro (a mensagem vem de `last_error`).
    pub const FAILED: i64 = 1;
    /// O filho ainda roda.
    pub const RUNNING: i64 = 2;
}

/// Flag de `handle_open`: cria o arquivo vazio se não existir.
pub const OPEN_CREATE: u64 = 0x100;

/// Tamanho do evento de entrada de `input_poll`/`input_wait`: cinco `u32` (kind, surface, code, x, y).
pub const INPUT_EVENT_LEN: usize = 20;

/// Formato do framebuffer de `fb_map` (`u32` no quinto campo).
pub mod fb_format {
    pub const RGB: u32 = 0;
    pub const BGR: u32 = 1;
    pub const OTHER: u32 = 2;
}

/// Limites que o kernel impõe (ver a tabela de `kernel/src/process/syscall.rs`).
pub mod limits {
    /// `log`: bytes por mensagem.
    pub const LOG_MAX: usize = 1024;
    /// `result`: bytes.
    pub const RESULT_MAX: usize = 4 << 20;
    /// `random`: bytes por chamada.
    pub const RANDOM_MAX: usize = 1 << 20;
    /// `term_write`: bytes por chamada.
    pub const TERM_WRITE_MAX: usize = 64 << 10;
    /// `ipc_send`: bytes por mensagem.
    pub const IPC_MSG_MAX: usize = 64 << 10;
    /// `fs`: dados por chamada.
    pub const FS_DATA_MAX: usize = 16 << 20;
    /// `handle_read`/`handle_write`: bytes por chamada.
    pub const HANDLE_IO_MAX: usize = 64 << 10;
    /// Handles por processo.
    pub const MAX_HANDLES: usize = 256;
    /// `handle_blob`: tamanho máximo.
    pub const MAX_BLOB: usize = 1 << 20;
    /// `handle_shared`: tamanho máximo.
    pub const MAX_SHARED: usize = 64 << 20;
    /// `net`: pedido máximo.
    pub const NET_REQUEST_MAX: usize = 128 << 10;
    /// `storage_read`: setores por chamada.
    pub const STORAGE_READ_MAX_SECTORS: u64 = 256;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numeros_sem_buracos_nem_repeticao() {
        for (i, (n, name)) in syscall::ALL.iter().enumerate() {
            assert_eq!(*n, i as u64, "{name}: números têm de ser contíguos a partir de 0");
        }
        let mut names: Vec<&str> = syscall::ALL.iter().map(|(_, s)| *s).collect();
        names.sort_unstable();
        names.dedup();
        assert_eq!(names.len(), syscall::ALL.len(), "nome de syscall repetido");
    }

    #[test]
    fn nomes() {
        assert_eq!(syscall::name(0), Some("exit"));
        assert_eq!(syscall::name(83), Some("power_off"));
        assert_eq!(syscall::name(syscall::ALL.len() as u64), None);
        assert_eq!(syscall::name(u64::MAX), None);
    }

    #[test]
    fn valores_fixados() {
        // Estes números são ABI: mudar um quebra todo app já compilado.
        assert_eq!(syscall::SYS_EXIT, 0);
        assert_eq!(syscall::SYS_FS, 20);
        assert_eq!(syscall::SYS_NET, 76);
        assert_eq!(syscall::SYS_POWER_OFF, 83);
        assert_eq!(err::EINVAL, -1);
        assert_eq!(err::ENOSYS, -38);
        assert_eq!(rights::ALL, 15);
    }

    #[test]
    fn erros_sao_negativos_e_distintos() {
        let e = [err::EINVAL, err::EOF, err::IPC_NONE, err::STDIO_UNBOUND, err::EBADF, err::ENOMEM, err::EACCES, err::EMFILE, err::ENOSYS];
        for (i, a) in e.iter().enumerate() {
            assert!(*a < 0);
            assert!(!e[i + 1..].contains(a), "erro repetido: {a}");
        }
    }
}
