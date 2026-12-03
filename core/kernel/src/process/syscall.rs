//! Syscalls dos processos de ring 3.
//!
//! | rax | nome | argumentos | retorno |
//! |---|---|---|---|
//! | 0 | `exit` | rdi = código | não retorna |
//! | 1 | `log` | rdi = ptr, rsi = len (≤ 1 KiB, UTF-8) | 0 ou erro |
//! | 2 | `yield` | — | 0 |
//! | 3 | `getpid` | — | id da tarefa |
//!
//! Erros são negativos: `-1` argumento inválido, `-38` syscall inexistente.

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

const EINVAL: i64 = -1;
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
        _ => ENOSYS,
    }
}

/// A página de `vaddr` está mapeada com permissão de usuário no espaço ativo?
fn user_page_ok(vaddr: u64) -> bool {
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
        table = entry.addr().as_u64();
    }
    true
}

/// Copia `len` bytes da memória do processo, validando faixa e permissões.
fn copy_from_user(ptr: u64, len: u64, max: u64) -> Option<alloc::vec::Vec<u8>> {
    let end = ptr.checked_add(len)?;
    if len > max || ptr < USER_START || end > USER_END {
        return None;
    }
    let mut page = ptr & !0xFFF;
    while page < end {
        if !user_page_ok(page) {
            return None;
        }
        page += 4096;
    }
    let mut buf = vec![0u8; len as usize];
    // SAFETY: todas as páginas da faixa estão mapeadas para o processo atual
    // (CR3 ativo) e o kernel pode lê-las (SMAP desligado).
    unsafe { core::ptr::copy_nonoverlapping(ptr as *const u8, buf.as_mut_ptr(), len as usize) };
    Some(buf)
}
