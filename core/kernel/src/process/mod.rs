//! Processos de usuário em ring 3 (fase C5d-1).
//!
//! - Cada processo tem sua própria tabela P4: as entradas do kernel são
//!   copiadas (sem permissão de usuário) e a entrada 1 (`USER_START..USER_END`,
//!   512 GiB) é privada do processo.
//! - O processo roda numa tarefa normal do escalonador; a troca de tarefa
//!   carrega o CR3 dele e aponta o RSP0 da TSS para a pilha de kernel da tarefa.
//! - Falha em ring 3 (#PF, #GP, #UD...) encerra só o processo.
//!
//! Limitação: entradas P4 do kernel criadas **depois** do processo não
//! aparecem na tabela dele. Hoje todas as regiões do kernel já existem antes
//! do primeiro processo (ver `docs/kernel.md`).

pub mod programs;
pub mod syscall;

use alloc::string::String;
use alloc::vec::Vec;
use core::sync::atomic::{AtomicUsize, Ordering};

use spin::Mutex;
use x86_64::instructions::interrupts::without_interrupts;
use x86_64::structures::paging::{
    FrameAllocator, FrameDeallocator, Mapper, OffsetPageTable, Page, PageTable, PageTableFlags,
    PhysFrame, Size4KiB,
};
use x86_64::{PhysAddr, VirtAddr};

use crate::mm::{self, frame::GlobalFrames};
use crate::sched::{self, TaskId, stack};
use crate::{arch, kprintln};

const USER_P4_INDEX: usize = 1;
pub const USER_START: u64 = 0x0000_0080_0000_0000;
pub const USER_END: u64 = 0x0000_0100_0000_0000;
/// Onde o código do processo é carregado (e ponto de entrada).
pub const USER_CODE: u64 = USER_START;
pub const USER_STACK_TOP: u64 = 0x0000_00F0_0000_0000;
const USER_STACK_SIZE: u64 = 16 * 1024;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Exit {
    Running,
    Exited(i64),
    Faulted(&'static str),
    Killed,
}

struct Proc {
    name: &'static str,
    exit: Exit,
    logs: Vec<String>,
}

static PROCS: Mutex<Vec<Option<Proc>>> = Mutex::new(Vec::new());
/// Frames em uso por espaços de endereçamento de processos (tabelas + páginas).
static LIVE_FRAMES: AtomicUsize = AtomicUsize::new(0);
static LIVE_SPACES: AtomicUsize = AtomicUsize::new(0);

fn alloc_frame() -> Result<PhysFrame, &'static str> {
    let f = GlobalFrames.allocate_frame().ok_or("sem memória")?;
    // SAFETY: frame recém-alocado, acessível pelo mapeamento físico.
    unsafe {
        core::ptr::write_bytes(
            mm::phys_to_virt(f.start_address().as_u64()).as_mut_ptr::<u8>(),
            0,
            4096,
        )
    };
    LIVE_FRAMES.fetch_add(1, Ordering::Relaxed);
    Ok(f)
}

fn free_frame(phys: u64) {
    // SAFETY: frame alocado por `alloc_frame` e não mais referenciado.
    unsafe { GlobalFrames.deallocate_frame(PhysFrame::containing_address(PhysAddr::new(phys))) };
    LIVE_FRAMES.fetch_sub(1, Ordering::Relaxed);
}

/// Cria o espaço de endereçamento com `code` em `USER_CODE` e uma pilha.
/// Retorna o endereço físico da P4 (valor de CR3).
fn new_address_space(code: &[u8]) -> Result<u64, &'static str> {
    let kernel_p4 = mm::phys_to_virt(sched::kernel_cr3()).as_ptr::<PageTable>();
    let p4_frame = alloc_frame()?;
    let p4_phys = p4_frame.start_address().as_u64();
    let p4_ptr = mm::phys_to_virt(p4_phys).as_mut_ptr::<PageTable>();
    // SAFETY: as duas P4 estão mapeadas; a nova é exclusiva desta função.
    let p4 = unsafe {
        let (kernel_p4, p4) = (&*kernel_p4, &mut *p4_ptr);
        if !kernel_p4[USER_P4_INDEX].is_unused() {
            free_frame(p4_phys);
            return Err("entrada P4 de usuário ocupada pelo kernel");
        }
        for i in 0..512 {
            p4[i] = kernel_p4[i].clone();
        }
        p4
    };
    LIVE_SPACES.fetch_add(1, Ordering::Relaxed);

    // SAFETY: toda a memória física está mapeada em `phys_to_virt(0)`.
    let mut mapper = unsafe { OffsetPageTable::new(p4, mm::phys_to_virt(0)) };
    let parent =
        PageTableFlags::PRESENT | PageTableFlags::WRITABLE | PageTableFlags::USER_ACCESSIBLE;
    let mut map = |vaddr: u64, flags: PageTableFlags, data: &[u8]| -> Result<(), &'static str> {
        let frame = alloc_frame()?;
        let dst = mm::phys_to_virt(frame.start_address().as_u64()).as_mut_ptr::<u8>();
        // SAFETY: frame novo de 4 KiB; `data` tem no máximo 4 KiB.
        unsafe { core::ptr::copy_nonoverlapping(data.as_ptr(), dst, data.len()) };
        let page = Page::<Size4KiB>::containing_address(VirtAddr::new(vaddr));
        let mut tables = CountingFrames;
        // SAFETY: página na região privada do processo; frame exclusivo.
        unsafe {
            mapper
                .map_to_with_table_flags(
                    page,
                    frame,
                    flags | PageTableFlags::USER_ACCESSIBLE,
                    parent,
                    &mut tables,
                )
                .map_err(|_| "falha ao mapear página do processo")?
                .ignore(); // tabela ainda não está ativa
        }
        Ok(())
    };

    let mut fill = || -> Result<(), &'static str> {
        for (i, chunk) in code.chunks(4096).enumerate() {
            map(USER_CODE + i as u64 * 4096, PageTableFlags::PRESENT, chunk)?;
        }
        for i in 0..USER_STACK_SIZE / 4096 {
            map(
                USER_STACK_TOP - (i + 1) * 4096,
                PageTableFlags::PRESENT | PageTableFlags::WRITABLE,
                &[],
            )?;
        }
        Ok(())
    };
    match fill() {
        Ok(()) => Ok(p4_phys),
        Err(e) => {
            free_address_space(p4_phys);
            Err(e)
        }
    }
}

/// Alocador de tabelas intermediárias que contabiliza em `LIVE_FRAMES`.
struct CountingFrames;

// SAFETY: delega ao alocador global (frames livres, cada um uma vez).
unsafe impl FrameAllocator<Size4KiB> for CountingFrames {
    fn allocate_frame(&mut self) -> Option<PhysFrame<Size4KiB>> {
        alloc_frame().ok()
    }
}

/// Libera tudo sob a entrada P4 de usuário e a própria P4.
/// Chamado pelo `reap` do escalonador (com o CR3 do kernel ativo).
pub fn free_address_space(cr3: u64) {
    let table = |phys: u64| mm::phys_to_virt(phys).as_ptr::<PageTable>();
    // SAFETY: tabelas criadas por `new_address_space`, não mais ativas.
    unsafe {
        let p4 = &*table(cr3);
        let e4 = &p4[USER_P4_INDEX];
        if !e4.is_unused() {
            let p3 = &*table(e4.addr().as_u64());
            for e3 in p3.iter().filter(|e| !e.is_unused()) {
                let p2 = &*table(e3.addr().as_u64());
                for e2 in p2.iter().filter(|e| !e.is_unused()) {
                    let p1 = &*table(e2.addr().as_u64());
                    for e1 in p1.iter().filter(|e| !e.is_unused()) {
                        free_frame(e1.addr().as_u64());
                    }
                    free_frame(e2.addr().as_u64());
                }
                free_frame(e3.addr().as_u64());
            }
            free_frame(e4.addr().as_u64());
        }
    }
    free_frame(cr3);
    LIVE_SPACES.fetch_sub(1, Ordering::Relaxed);
}

/// Entrada (em ring 0) da tarefa de um processo: salta para ring 3.
fn user_entry(_: u64) {
    let sel = arch::gdt::selectors();
    // SAFETY: o escalonador já carregou o CR3 do processo, onde USER_CODE e a
    // pilha estão mapeados com permissão de usuário.
    unsafe {
        arch::syscall::enter_user(
            USER_CODE,
            USER_STACK_TOP,
            sel.user_code.0 as u64,
            sel.user_data.0 as u64,
        )
    }
}

/// Cria um processo que executa `code` (código de máquina x86-64, carregado
/// em `USER_CODE`).
pub fn spawn(name: &'static str, code: &[u8]) -> Result<TaskId, &'static str> {
    let cr3 = new_address_space(code)?;
    // Sem interrupções, o processo não roda antes de estar na tabela.
    without_interrupts(|| {
        let id = match sched::spawn_user(name, stack::KERNEL_STACK, user_entry, 0, cr3) {
            Ok(id) => id,
            Err(e) => {
                free_address_space(cr3);
                return Err(e);
            }
        };
        let mut procs = PROCS.lock();
        if procs.len() < sched::MAX_TASKS {
            procs.resize_with(sched::MAX_TASKS, || None);
        }
        procs[id] = Some(Proc {
            name,
            exit: Exit::Running,
            logs: Vec::new(),
        });
        Ok(id)
    })
}

fn set_exit(id: TaskId, exit: Exit) {
    if let Some(Some(p)) = PROCS.lock().get_mut(id)
        && p.exit == Exit::Running
    {
        p.exit = exit;
    }
}

/// Encerra o processo atual (syscall `exit`).
pub fn exit_current(code: i64) -> ! {
    set_exit(sched::current(), Exit::Exited(code));
    sched::exit();
}

/// Encerra o processo atual por falha em ring 3 (chamado pelos handlers).
pub fn fault_current(reason: &'static str) -> ! {
    let id = sched::current();
    kprintln!("[proc {id}] encerrado: {reason}");
    set_exit(id, Exit::Faulted(reason));
    sched::exit();
}

/// Mata um processo (que não seja o atual).
pub fn kill(id: TaskId) -> bool {
    let killed = sched::kill(id);
    if killed {
        set_exit(id, Exit::Killed);
    }
    killed
}

pub(crate) fn log_current(msg: String) {
    let id = sched::current();
    let mut procs = PROCS.lock();
    if let Some(Some(p)) = procs.get_mut(id) {
        kprintln!("[{}] {msg}", p.name);
        p.logs.push(msg);
    }
}

/// Espera o processo terminar **e** ser liberado; devolve saída e logs.
pub fn wait(id: TaskId, timeout_ticks: u64) -> Option<(Exit, Vec<String>)> {
    for _ in 0..timeout_ticks {
        let done = matches!(PROCS.lock().get(id), Some(Some(p)) if p.exit != Exit::Running);
        if done && !sched::exists(id) {
            return PROCS.lock().get_mut(id)?.take().map(|p| (p.exit, p.logs));
        }
        sched::sleep_ticks(1);
    }
    None
}

pub fn live_frames() -> usize {
    LIVE_FRAMES.load(Ordering::Relaxed)
}

pub fn live_spaces() -> usize {
    LIVE_SPACES.load(Ordering::Relaxed)
}
