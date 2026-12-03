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
//!
//! Erros são negativos: `-1` argumento inválido, `-12` sem memória,
//! `-38` syscall inexistente.

use alloc::string::String;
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
        _ => ENOSYS,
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
