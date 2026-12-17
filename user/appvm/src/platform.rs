//! `Platform` do runtime em ring 3: gráficos, entrada, relógios e aleatório
//! pelas syscalls do kernel. O kernel aplica as mesmas regras
//! (`host_common::gfx`) e as capabilities.

use alloc::boxed::Box;
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;

use sora_appvm::Platform;
use sora_host_common::fs::{Entry, Fs, FsError, decode_list};
use sora_host_common::gfx::{EventKind, InputEvent};
use sora_host_common::wasi::EDITION_VAR;

use crate::sys;

/// Evento de 20 bytes do kernel (kind, surface, code, x, y; LE).
fn parse_event(ev: &[u8; 20]) -> Option<InputEvent> {
    let u = |i: usize| u32::from_le_bytes([ev[i], ev[i + 1], ev[i + 2], ev[i + 3]]);
    Some(InputEvent {
        kind: EventKind::from_u8(u(0) as u8)?,
        surface: u(4),
        code: u(8),
        x: u(12) as i32,
        y: u(16) as i32,
    })
}

/// Buffer de swapchain: páginas compartilhadas com o compositor, mapeadas neste processo.
struct MappedBuf {
    handle: u64,
    ptr: *mut u8,
    len: usize,
}

// SAFETY: o processo do runtime tem uma só thread; o `Send` é exigido só pelo trait.
unsafe impl Send for MappedBuf {}

impl sora_host_common::gfx::BufMem for MappedBuf {
    fn len(&self) -> usize {
        self.len
    }
    fn write(&mut self, offset: usize, data: &[u8]) {
        if offset.checked_add(data.len()).is_some_and(|e| e <= self.len) {
            // SAFETY: `[offset, offset + data.len())` está dentro do mapeamento (`len` bytes), que
            // vale enquanto este objeto existir; `data` é um slice próprio, sem sobreposição.
            unsafe { core::ptr::copy_nonoverlapping(data.as_ptr(), self.ptr.add(offset), data.len()) };
        }
    }
}

impl Drop for MappedBuf {
    fn drop(&mut self) {
        sys::handle_unmap(self.ptr);
        sys::handle_close(self.handle);
    }
}

pub struct Syscalls {
    /// Argumentos do app (depois do nome), vindos do kernel.
    pub args: Vec<String>,
    /// Diretório de trabalho (herdado do kernel; muda com `fs.chdir`).
    pub cwd: String,
    /// `sora:app/net`: cada chamada vira a syscall `net`.
    pub net: sora_host_common::net::wire::Remote<fn(&[u8]) -> Result<Vec<u8>, String>>,
}

impl Syscalls {
    pub fn new(args: Vec<String>, cwd: String) -> Self {
        Self { args, cwd, net: sora_host_common::net::wire::Remote(sys::net_call) }
    }
}

fn fs_call(op: u64, path: &str, data: &[u8]) -> Result<Vec<u8>, FsError> {
    sys::fs(op, path, data).map_err(FsError::Message)
}

impl Fs for Syscalls {
    fn read(&mut self, path: &str) -> Result<Vec<u8>, FsError> {
        fs_call(sys::FS_READ, path, &[])
    }
    fn write(&mut self, path: &str, data: &[u8]) -> Result<(), FsError> {
        fs_call(sys::FS_WRITE, path, data).map(|_| ())
    }
    fn list(&mut self, path: &str) -> Result<Vec<Entry>, FsError> {
        let raw = fs_call(sys::FS_LIST, path, &[])?;
        decode_list(&raw).ok_or_else(|| FsError::Io("listagem malformada".into()))
    }
    fn mkdir(&mut self, path: &str) -> Result<(), FsError> {
        fs_call(sys::FS_MKDIR, path, &[]).map(|_| ())
    }
    fn remove(&mut self, path: &str) -> Result<(), FsError> {
        fs_call(sys::FS_REMOVE, path, &[]).map(|_| ())
    }
    fn rename(&mut self, from: &str, to: &str) -> Result<(), FsError> {
        fs_call(sys::FS_RENAME, from, to.as_bytes()).map(|_| ())
    }
}

impl Platform for Syscalls {
    fn net(&mut self) -> Option<&mut dyn sora_host_common::net::Net> {
        Some(&mut self.net)
    }

    fn create(&mut self, title: &str, width: u32, height: u32) -> Result<u32, String> {
        sys::gfx_create(title, width, height)
    }

    fn present(
        &mut self,
        id: u32,
        pixels: Vec<u8>,
        damage: &[(u32, u32, u32, u32)],
    ) -> Result<(), String> {
        let mut raw = Vec::with_capacity(damage.len() * 16);
        for &(x, y, w, h) in damage {
            for v in [x, y, w, h] {
                raw.extend_from_slice(&v.to_le_bytes());
            }
        }
        sys::gfx_present(id, &pixels, &raw)
    }

    fn resize(&mut self, id: u32, width: u32, height: u32) -> Result<(), String> {
        sys::gfx_resize(id, width, height)
    }

    fn destroy(&mut self, id: u32) {
        sys::gfx_destroy(id);
    }

    fn create_swapchain_mem(
        &mut self,
        id: u32,
        count: u32,
        bytes: usize,
    ) -> Option<Result<Vec<Box<dyn sora_host_common::gfx::BufMem>>, String>> {
        let handles = match sys::swap_create(id, count) {
            Ok(h) => h,
            Err(None) => return None,
            Err(Some(e)) => return Some(Err(e)),
        };
        let mut mems: Vec<Box<dyn sora_host_common::gfx::BufMem>> = Vec::new();
        for h in handles {
            match sys::handle_map_rw(h) {
                Some(ptr) => mems.push(Box::new(MappedBuf { handle: h, ptr, len: bytes })),
                None => {
                    sys::handle_close(h);
                    return Some(Err("não foi possível mapear o buffer do swapchain".into()));
                }
            }
        }
        Some(Ok(mems))
    }

    fn present_buffer(&mut self, id: u32, buffer: u32, _damage: &[(u32, u32, u32, u32)]) -> Result<(), String> {
        sys::swap_commit(id, buffer)
    }

    fn poll_buffer_release(&mut self, id: u32) -> Option<u32> {
        sys::swap_poll(id)
    }

    fn poll(&mut self) -> Option<InputEvent> {
        parse_event(&sys::input_poll()?)
    }

    fn wait(&mut self, timeout_ms: u32) -> Option<InputEvent> {
        parse_event(&sys::input_wait(timeout_ms)?)
    }

    fn initial_cwd(&mut self) -> String {
        self.cwd.clone()
    }

    fn cwd_changed(&mut self, cwd: &str) {
        self.cwd = String::from(cwd);
        sys::cwd_set(cwd);
    }

    fn args(&mut self) -> Vec<String> {
        self.args.clone()
    }

    fn env(&mut self) -> Vec<(String, String)> {
        vec![(EDITION_VAR.into(), "core".into())]
    }

    fn monotonic_ns(&mut self) -> u64 {
        sys::clock_monotonic().0
    }

    fn monotonic_resolution_ns(&mut self) -> u64 {
        sys::clock_monotonic().1
    }

    fn wall_clock(&mut self) -> (u64, u32) {
        sys::clock_wall()
    }

    fn random(&mut self, buf: &mut [u8]) -> Result<(), String> {
        buf.chunks_mut(sys::RANDOM_CHUNK).try_for_each(sys::random)
    }

    fn term_write(&mut self, text: &str) {
        sys::term_write(text);
    }

    fn term_size(&mut self) -> (u32, u32) {
        sys::term_size()
    }

    fn term_read_line(&mut self) -> Option<String> {
        sys::term_read_line()
    }

    fn term_read_key(&mut self) -> Option<sora_host_common::keys::Key> {
        sys::term_read_key()
    }

    fn proc_run(&mut self, name: &str, args: &[String]) -> Result<(), String> {
        sys::proc_run(name, args)
    }

    fn proc_list(&mut self) -> Vec<String> {
        sys::proc_list()
    }

    fn storage_disks(&mut self) -> Vec<sora_host_common::storage::DiskInfo> {
        sys::storage_disks()
    }

    fn storage_read(&mut self, disk: u32, lba: u64, count: u32) -> Result<Vec<u8>, String> {
        sys::storage_read(disk, lba, count)
    }
    fn storage_write(&mut self, disk: u32, lba: u64, data: &[u8]) -> Result<(), String> {
        sys::storage_write(disk, lba, data)
    }

    fn settings_get(&mut self, key: &str) -> String {
        sys::settings_get(key)
    }

    fn settings_set(&mut self, key: &str, value: &str) -> Result<(), String> {
        sys::settings_set(key, value)
    }

    fn vfs_list(&mut self, path: &str) -> Result<Vec<sora_host_common::sysinfo::VEntry>, String> {
        let b = sys::vfs_list(path)?;
        sora_host_common::sysinfo::decode_entries(&b).ok_or_else(|| String::from("resposta inválida do kernel"))
    }

    fn vfs_volume(&mut self, path: &str) -> Result<sora_host_common::sysinfo::Volume, String> {
        let b = sys::vfs_volume(path)?;
        sora_host_common::sysinfo::decode_volume(&b).ok_or_else(|| String::from("resposta inválida do kernel"))
    }

    fn vfs_rename(&mut self, from: &str, to: &str) -> Result<(), String> {
        sys::vfs_rename(from, to)
    }

    fn sys_stats(&mut self) -> sora_host_common::sysinfo::Stats {
        sora_host_common::sysinfo::decode_stats(&sys::sys_stats()).unwrap_or_default()
    }

    fn sys_procs(&mut self) -> Vec<sora_host_common::sysinfo::ProcInfo> {
        sora_host_common::sysinfo::decode_procs(&sys::sys_procs()).unwrap_or_default()
    }

    fn update_status(&mut self) -> Result<sora_host_common::update::BootStatus, String> {
        sys::update_status()
    }

    fn update_check(&mut self, channel: &str, index: &[u8]) -> Result<String, String> {
        sys::update_image(0, channel, index).map(|b| String::from_utf8_lossy(&b).into_owned())
    }

    fn update_files(&mut self, channel: &str, index: &[u8]) -> Result<String, String> {
        sys::update_image(4, channel, index).map(|b| String::from_utf8_lossy(&b).into_owned())
    }

    fn update_image_begin(&mut self, size: u64) -> Result<(), String> {
        sys::update_image(1, &alloc::format!("{size}"), &[]).map(|_| ())
    }

    fn update_image_write(&mut self, data: &[u8]) -> Result<(), String> {
        sys::update_image(2, "", data).map(|_| ())
    }

    fn update_image_commit(&mut self) -> Result<sora_host_common::update::Installed, String> {
        let b = sys::update_image(3, "", &[])?;
        sora_host_common::update::decode_installed(&b).ok_or_else(|| "resposta inválida do kernel".into())
    }

    fn update_install(&mut self, url: &str) -> Result<sora_host_common::update::Installed, String> {
        sys::update_install(url)
    }

    fn proc_spawn(&mut self, name: &str, args: &[String], ends: &[u32]) -> Result<u32, String> {
        sys::proc_spawn(name, args, ends, 0)
    }

    fn proc_spawn_io(
        &mut self,
        name: &str,
        args: &[String],
        ends: &[u32],
        mask: u8,
    ) -> Result<u32, String> {
        sys::proc_spawn(name, args, ends, mask)
    }

    fn stdio_write(&mut self, fd: u8, data: &[u8]) {
        // Com pipe, vai para ele; sem pipe (ou falha), para o terminal.
        if !matches!(sys::stdio_write(fd, data), Ok(true)) {
            self.term_write(&String::from_utf8_lossy(data));
        }
    }

    fn stdio_read(&mut self, block: bool) -> Option<Vec<u8>> {
        match sys::stdio_read(block) {
            Ok(Some(r)) => r,
            _ => {
                if !block {
                    return Some(Vec::new());
                }
                self.term_read_line().map(|l| {
                    let mut b = l.into_bytes();
                    b.push(b'\n');
                    b
                })
            }
        }
    }

    fn proc_wait(&mut self, pid: u32, timeout_ms: u32) -> Option<Result<(), String>> {
        sys::proc_wait(pid, timeout_ms)
    }

    fn proc_kill(&mut self, job: u32) -> Result<(), String> {
        sys::proc_kill(job)
    }

    fn proc_kill_pid(&mut self, pid: u32) -> Result<(), String> {
        sys::proc_kill_pid(pid)
    }

    fn pkg_index(&mut self, data: &[u8]) -> Result<String, String> {
        sys::pkg(0, "", data)
    }

    fn pkg_install(&mut self, name: &str, data: &[u8]) -> Result<String, String> {
        sys::pkg(1, name, data)
    }

    fn pkg_list(&mut self) -> String {
        sys::pkg(2, "", &[]).unwrap_or_default()
    }

    fn pkg_remove(&mut self, name: &str) -> Result<(), String> {
        sys::pkg(3, name, &[]).map(|_| ())
    }

    fn power_off(&mut self) -> Result<(), String> {
        sys::power_off()
    }

    fn ipc_channel(&mut self) -> Result<(u32, u32), String> {
        sys::ipc_channel()
    }

    fn ipc_send(&mut self, end: u32, msg: &[u8]) -> Result<(), String> {
        sys::ipc_send(end, msg)
    }

    fn ipc_recv(&mut self, end: u32, timeout_ms: u32) -> Result<Option<Vec<u8>>, String> {
        sys::ipc_recv(end, timeout_ms)
    }

    fn ipc_send_grant(&mut self, end: u32, grant: sora_host_common::ipc::Grant) -> Result<(), String> {
        sys::ipc_send_grant(end, &grant)
    }

    fn ipc_recv_grant(
        &mut self,
        end: u32,
        timeout_ms: u32,
    ) -> Result<Option<sora_host_common::ipc::Grant>, String> {
        sys::ipc_recv_grant(end, timeout_ms)
    }

    fn ipc_send_surface(&mut self, end: u32, surface: u32, rights: u32) -> Result<(), String> {
        sys::ipc_send_surface(end, surface, rights)
    }

    fn ipc_recv_surface(&mut self, end: u32, timeout_ms: u32) -> Result<Option<u32>, String> {
        sys::ipc_recv_surface(end, timeout_ms)
    }

    fn ipc_close(&mut self, end: u32) {
        sys::ipc_close(end);
    }

    fn ipc_inherited(&mut self) -> Vec<u32> {
        sys::ipc_inherited()
    }

    fn wm_windows(&mut self) -> Vec<sora_host_common::wm::WindowInfo> {
        sys::wm_windows()
    }

    fn wm_focus(&mut self, id: u32) -> Result<(), String> {
        sys::wm_focus(id)
    }

    fn wm_screen(&mut self) -> (u32, u32) {
        sys::wm_screen()
    }

    fn wm_desktop(&mut self) -> Result<u32, String> {
        sys::wm_desktop()
    }
}
