//! Ganchos de plataforma do wasmtime sem SO (`wasmtime-platform.h`), sobre as syscalls do SORAOS.
//! Um processo, uma thread: TLS é uma variável estática e as travas não competem.

use core::ptr::null_mut;
use core::sync::atomic::{AtomicPtr, Ordering};

use crate::sys;

const PAGE: usize = 4096;

fn round(n: usize) -> usize {
    n.div_ceil(PAGE) * PAGE
}

/// # Safety
/// Contrato do wasmtime: `ret` é gravável.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn wasmtime_mmap_new(size: usize, prot_flags: u32, ret: &mut *mut u8) -> i32 {
    let size = round(size);
    let prot = prot_flags as u64;
    // Nunca W+X: o que pedir execução nasce gravável e só depois vira executável.
    let first = if prot & sys::PROT_X != 0 { sys::PROT_R | sys::PROT_W } else { prot };
    let Some(p) = sys::mem_map(size, first) else { return -1 };
    if first != prot && !sys::mem_protect(p, size, prot) {
        sys::mem_unmap(p, size);
        return -1;
    }
    *ret = p;
    0
}

/// Troca a região por páginas zeradas com `prot_flags`.
///
/// # Safety
/// `addr..addr+size` foi devolvido por `wasmtime_mmap_new`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn wasmtime_mmap_remap(addr: *mut u8, size: usize, prot_flags: u32) -> i32 {
    let size = round(size);
    if !sys::mem_protect(addr, size, sys::PROT_R | sys::PROT_W) {
        return -1;
    }
    // SAFETY: região do próprio processo, agora gravável.
    unsafe { core::ptr::write_bytes(addr, 0, size) };
    if prot_flags as u64 != sys::PROT_R | sys::PROT_W && !sys::mem_protect(addr, size, prot_flags as u64)
    {
        return -1;
    }
    0
}

/// # Safety
/// `ptr..ptr+size` foi devolvido por `wasmtime_mmap_new`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn wasmtime_munmap(ptr: *mut u8, size: usize) -> i32 {
    if sys::mem_unmap(ptr, round(size)) { 0 } else { -1 }
}

/// # Safety
/// `ptr..ptr+size` foi devolvido por `wasmtime_mmap_new`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn wasmtime_mprotect(ptr: *mut u8, size: usize, prot_flags: u32) -> i32 {
    if sys::mem_protect(ptr, round(size), prot_flags as u64) { 0 } else { -1 }
}

#[unsafe(no_mangle)]
pub extern "C" fn wasmtime_page_size() -> usize {
    PAGE
}

static TLS: [AtomicPtr<u8>; 4] = [const { AtomicPtr::new(null_mut()) }; 4];

#[unsafe(no_mangle)]
pub extern "C" fn wasmtime_tls_get(slot: usize) -> *mut u8 {
    TLS.get(slot).map_or(null_mut(), |s| s.load(Ordering::Relaxed))
}

#[unsafe(no_mangle)]
pub extern "C" fn wasmtime_tls_set(slot: usize, ptr: *mut u8) {
    if let Some(s) = TLS.get(slot) {
        s.store(ptr, Ordering::Relaxed);
    }
}

// Travas: uma thread só, então basta marcar. Pegar uma trava já pega seria um deadlock: falha alto.
fn take(lock: *mut usize) {
    // SAFETY: `lock` é uma palavra do wasmtime reservada para isso.
    unsafe {
        assert!(*lock == 0, "trava do wasmtime já tomada (deadlock)");
        *lock = 1;
    }
}

fn release(lock: *mut usize) {
    // SAFETY: idem.
    unsafe { *lock = 0 };
}

#[unsafe(no_mangle)]
pub extern "C" fn wasmtime_sync_lock_free(_lock: *mut usize) {}
#[unsafe(no_mangle)]
pub extern "C" fn wasmtime_sync_lock_acquire(lock: *mut usize) {
    take(lock);
}
#[unsafe(no_mangle)]
pub extern "C" fn wasmtime_sync_lock_release(lock: *mut usize) {
    release(lock);
}
// Leitores: contador em vez de marca.
#[unsafe(no_mangle)]
pub extern "C" fn wasmtime_sync_rwlock_read(lock: *mut usize) {
    // SAFETY: palavra do wasmtime.
    unsafe {
        assert!(*lock != usize::MAX, "rwlock: leitura com escritor ativo");
        *lock += 1;
    }
}
#[unsafe(no_mangle)]
pub extern "C" fn wasmtime_sync_rwlock_read_release(lock: *mut usize) {
    // SAFETY: palavra do wasmtime.
    unsafe { *lock -= 1 };
}
#[unsafe(no_mangle)]
pub extern "C" fn wasmtime_sync_rwlock_write(lock: *mut usize) {
    // SAFETY: palavra do wasmtime.
    unsafe {
        assert!(*lock == 0, "rwlock: escrita com outros ativos");
        *lock = usize::MAX;
    }
}
#[unsafe(no_mangle)]
pub extern "C" fn wasmtime_sync_rwlock_write_release(lock: *mut usize) {
    release(lock);
}
#[unsafe(no_mangle)]
pub extern "C" fn wasmtime_sync_rwlock_free(_lock: *mut usize) {}

// Sem imagens de memória copy-on-write: `NULL` em `ret` diz ao wasmtime para copiar os dados.
#[unsafe(no_mangle)]
pub extern "C" fn wasmtime_memory_image_new(_ptr: *const u8, _len: usize, ret: &mut *mut u8) -> i32 {
    *ret = null_mut();
    0
}
#[unsafe(no_mangle)]
pub extern "C" fn wasmtime_memory_image_map_at(_image: *mut u8, _addr: *mut u8, _len: usize) -> i32 {
    -1
}
#[unsafe(no_mangle)]
pub extern "C" fn wasmtime_memory_image_free(_image: *mut u8) {}
