//! Escalonador de tarefas de kernel (fase C2).
//!
//! - Round-robin preemptivo: a cada tick do timer (10 ms) a tarefa atual cede
//!   a CPU para a próxima pronta.
//! - Tabela fixa de `MAX_TASKS`, sem alocação no caminho do timer (o handler
//!   não pode tocar no heap: a tarefa interrompida pode estar com o lock dele).
//! - O lock `SCHED` só é tomado com interrupções desligadas.
//! - Tarefa 0 = `kmain` (o fluxo de boot, na pilha do bootloader).
//!   Tarefa `idle` sempre pronta: libera pilhas de tarefas mortas e faz `hlt`.
//!
//! Ver `docs/kernel.md` (seção Escalonador).

mod context;
pub mod stack;
pub mod workqueue;

use core::sync::atomic::{AtomicU64, Ordering};

use spin::Mutex;
use x86_64::PhysAddr;
use x86_64::instructions::interrupts::{self, without_interrupts};
use x86_64::registers::control::{Cr3, Cr3Flags};
use x86_64::structures::paging::PhysFrame;

use crate::kprintln;

pub const MAX_TASKS: usize = 64;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    Ready,
    Running,
    Sleeping {
        until: u64,
    },
    Blocked,
    Dead,
    /// Morta, com a pilha sendo liberada pela `idle`.
    Reaping,
}

#[derive(Debug, Clone, Copy)]
struct Task {
    name: &'static str,
    state: State,
    rsp: u64,
    /// Tamanho da pilha própria (slot em `stack`); 0 = sem pilha própria
    /// (a tarefa 0 usa a do bootloader).
    stack_size: u64,
    /// CR3 do processo (0 = espaço do kernel).
    cr3: u64,
}

struct Scheduler {
    tasks: [Option<Task>; MAX_TASKS],
    current: usize,
}

static SCHED: Mutex<Scheduler> = Mutex::new(Scheduler {
    tasks: [None; MAX_TASKS],
    current: 0,
});

static SWITCHES: AtomicU64 = AtomicU64::new(0);
/// CR3 do kernel (o da tarefa `kmain`), usado por todas as tarefas de kernel.
static KERNEL_CR3: AtomicU64 = AtomicU64::new(0);
static REAPED: AtomicU64 = AtomicU64::new(0);

/// Identificador de tarefa (índice na tabela).
pub type TaskId = usize;

pub fn init() {
    KERNEL_CR3.store(Cr3::read().0.start_address().as_u64(), Ordering::SeqCst);
    without_interrupts(|| {
        let mut s = SCHED.lock();
        s.tasks[0] = Some(Task {
            name: "kmain",
            state: State::Running,
            rsp: 0,
            stack_size: 0,
            cr3: 0,
        });
        s.current = 0;
    });
    spawn("idle", idle).expect("não foi possível criar a tarefa idle");
    workqueue::init();
}

/// Cria uma tarefa de kernel (pilha de 64 KiB) que executa `entry`.
/// Ao retornar, a tarefa termina.
pub fn spawn(name: &'static str, entry: fn()) -> Result<TaskId, &'static str> {
    spawn_with(
        name,
        stack::KERNEL_STACK,
        call_unit,
        entry as *const () as u64,
    )
}

/// Adapta `fn()` para a entrada `fn(u64)`.
fn call_unit(f: u64) {
    // SAFETY: `f` veio de um `fn()` em `spawn`.
    let f: fn() = unsafe { core::mem::transmute::<usize, fn()>(f as usize) };
    f();
}

/// Cria uma tarefa com pilha de `stack_size` bytes que executa `entry(arg)`.
pub fn spawn_with(
    name: &'static str,
    stack_size: u64,
    entry: fn(u64),
    arg: u64,
) -> Result<TaskId, &'static str> {
    spawn_inner(name, stack_size, entry, arg, 0)
}

/// Cria a tarefa de um processo de usuário: roda com o CR3 `cr3`. O espaço
/// de endereçamento é liberado (`process::free_address_space`) no `reap`.
pub fn spawn_user(
    name: &'static str,
    stack_size: u64,
    entry: fn(u64),
    arg: u64,
    cr3: u64,
) -> Result<TaskId, &'static str> {
    spawn_inner(name, stack_size, entry, arg, cr3)
}

pub fn kernel_cr3() -> u64 {
    KERNEL_CR3.load(Ordering::SeqCst)
}

fn spawn_inner(
    name: &'static str,
    stack_size: u64,
    entry: fn(u64),
    arg: u64,
    cr3: u64,
) -> Result<TaskId, &'static str> {
    // Reserva o slot (com IRQs desligadas), mapeia a pilha fora do lock
    // (mapear aloca frames e tabelas: não pode rodar com SCHED travado).
    let id = without_interrupts(|| {
        let mut s = SCHED.lock();
        let id = s.tasks.iter().position(Option::is_none)?;
        s.tasks[id] = Some(Task {
            name,
            state: State::Blocked, // ainda não executável
            rsp: 0,
            stack_size,
            cr3,
        });
        Some(id)
    })
    .ok_or("tabela de tarefas cheia")?;

    if let Err(e) = stack::map(id, stack_size) {
        without_interrupts(|| SCHED.lock().tasks[id] = None);
        return Err(e);
    }
    // SAFETY: a pilha do slot `id` acabou de ser mapeada; o topo é alinhado.
    let rsp = unsafe { context::init_stack(stack::top(id), entry, arg) };

    without_interrupts(|| {
        let mut s = SCHED.lock();
        let t = s.tasks[id].as_mut().expect("slot reservado");
        t.rsp = rsp;
        t.state = State::Ready;
    });
    Ok(id)
}

/// Ponto de entrada comum (chamado pelo trampolim).
extern "sysv64" fn task_entry(entry: usize, arg: u64) -> ! {
    // SAFETY: `entry` foi gravado por `init_stack` a partir de um `fn(u64)`.
    let entry: fn(u64) = unsafe { core::mem::transmute::<usize, fn(u64)>(entry) };
    interrupts::enable();
    entry(arg);
    exit();
}

/// Termina a tarefa atual. A pilha é liberada depois, pela `idle`.
pub fn exit() -> ! {
    without_interrupts(|| {
        let mut s = SCHED.lock();
        let cur = s.current;
        if let Some(t) = s.tasks[cur].as_mut() {
            t.state = State::Dead;
        }
        drop(s);
        schedule();
    });
    unreachable!("tarefa morta foi reescalonada");
}

/// Cede a CPU voluntariamente.
pub fn yield_now() {
    without_interrupts(schedule);
}

/// Dorme por pelo menos `ticks` ticks do timer.
pub fn sleep_ticks(ticks: u64) {
    let until = crate::arch::apic::ticks() + ticks;
    without_interrupts(|| {
        let mut s = SCHED.lock();
        let cur = s.current;
        if let Some(t) = s.tasks[cur].as_mut() {
            t.state = State::Sleeping { until };
        }
        drop(s);
        schedule();
    });
}

/// Bloqueia a tarefa atual se `cond()` for verdadeira, de forma atômica em
/// relação a interrupções (evita perder um `wake` entre o teste e o bloqueio).
pub fn block_if(cond: impl FnOnce() -> bool) {
    without_interrupts(|| {
        if cond() {
            let mut s = SCHED.lock();
            let cur = s.current;
            if let Some(t) = s.tasks[cur].as_mut() {
                t.state = State::Blocked;
            }
            drop(s);
            schedule();
        }
    });
}

/// Dorme até `ticks` ticks **ou** até um `wake`, se `cond()` for verdadeira
/// (teste e sono atômicos em relação a interrupções).
pub fn sleep_if(ticks: u64, cond: impl FnOnce() -> bool) {
    let until = crate::arch::apic::ticks() + ticks;
    without_interrupts(|| {
        if cond() {
            let mut s = SCHED.lock();
            let cur = s.current;
            if let Some(t) = s.tasks[cur].as_mut() {
                t.state = State::Sleeping { until };
            }
            drop(s);
            schedule();
        }
    });
}

/// Mata uma tarefa que não seja a atual. A limpeza (pilha, espaço de
/// endereçamento) acontece no `reap`. Retorna se a tarefa existia.
pub fn kill(id: TaskId) -> bool {
    without_interrupts(|| {
        let mut s = SCHED.lock();
        if id == s.current || id == 0 {
            return false;
        }
        match s.tasks.get_mut(id).and_then(Option::as_mut) {
            Some(t) if !matches!(t.state, State::Dead | State::Reaping) => {
                t.state = State::Dead;
                true
            }
            _ => false,
        }
    })
}

/// Acorda uma tarefa bloqueada ou dormindo. Seguro em contexto de interrupção.
pub fn wake(id: TaskId) {
    without_interrupts(|| {
        let mut s = SCHED.lock();
        if let Some(t) = s.tasks.get_mut(id).and_then(Option::as_mut)
            && matches!(t.state, State::Blocked | State::Sleeping { .. })
        {
            t.state = State::Ready;
        }
    });
}

/// Identificador da tarefa atual.
pub fn current() -> TaskId {
    without_interrupts(|| SCHED.lock().current)
}

/// Chamado pelo handler do timer, depois do EOI, com interrupções desligadas.
pub fn on_tick(now: u64) {
    {
        let Some(mut s) = SCHED.try_lock() else {
            return; // alguém com o lock foi interrompido? (não deveria) — pula
        };
        for t in s.tasks.iter_mut().flatten() {
            if let State::Sleeping { until } = t.state
                && now >= until
            {
                t.state = State::Ready;
            }
        }
    }
    schedule();
}

/// Escolhe a próxima tarefa pronta e troca para ela. Interrupções desligadas.
fn schedule() {
    let (old_rsp, new_rsp) = {
        let mut s = SCHED.lock();
        let cur = s.current;
        let next = (1..=MAX_TASKS).map(|i| (cur + i) % MAX_TASKS).find(|&i| {
            matches!(
                s.tasks[i],
                Some(Task {
                    state: State::Ready,
                    ..
                })
            )
        });

        let Some(next) = next else {
            // Ninguém mais pronto: se a atual pode continuar, continua.
            return;
        };
        if next == cur {
            return;
        }
        if let Some(t) = s.tasks[cur].as_mut()
            && t.state == State::Running
        {
            t.state = State::Ready;
        }
        s.tasks[next]
            .as_mut()
            .expect("tarefa escolhida existe")
            .state = State::Running;
        s.current = next;

        let old: *mut u64 = &mut s.tasks[cur].as_mut().expect("tarefa atual existe").rsp;
        let t = s.tasks[next].as_ref().expect("existe");
        let new = t.rsp;
        // Pilha de kernel para interrupções vindas de ring 3 e espaço de
        // endereçamento da próxima tarefa.
        if t.stack_size > 0 {
            crate::arch::gdt::set_kernel_stack(stack::top(next));
        }
        let cr3 = if t.cr3 != 0 {
            t.cr3
        } else {
            KERNEL_CR3.load(Ordering::Relaxed)
        };
        if Cr3::read().0.start_address().as_u64() != cr3 {
            let frame = PhysFrame::containing_address(PhysAddr::new(cr3));
            // SAFETY: `cr3` é a P4 do kernel ou de um processo, que contém
            // todos os mapeamentos do kernel (inclusive esta pilha e este código).
            unsafe { Cr3::write(frame, Cr3Flags::empty()) };
        }
        (old, new)
        // o lock é liberado aqui, antes da troca
    };
    SWITCHES.fetch_add(1, Ordering::Relaxed);
    // SAFETY: `old_rsp` aponta para um campo da tabela estática (endereço
    // estável); `new_rsp` foi salvo por `switch_context` ou `init_stack`.
    // Interrupções estão desligadas.
    unsafe { context::switch_context(old_rsp, new_rsp) };
}

/// Tarefa ociosa: libera pilhas de tarefas mortas e espera interrupções.
///
/// Se uma interrupção (ex.: fim de leitura do disco) acordou alguém, cede a vez
/// **na hora**, em vez de esperar o próximo tique do timer (até 10 ms por
/// operação de E/S). A checagem e o `hlt` são atômicos (`sti; hlt`).
fn idle() {
    use x86_64::instructions::interrupts;
    loop {
        reap();
        interrupts::disable();
        if anyone_ready() {
            interrupts::enable();
            yield_now();
        } else {
            interrupts::enable_and_hlt();
        }
    }
}

/// Alguma tarefa além da atual está pronta? (interrupções desligadas)
fn anyone_ready() -> bool {
    let s = SCHED.lock();
    let cur = s.current;
    s.tasks.iter().enumerate().any(|(i, t)| {
        i != cur
            && matches!(
                t,
                Some(Task {
                    state: State::Ready,
                    ..
                })
            )
    })
}

/// Libera os slots de tarefas mortas (contexto de tarefa, nunca de IRQ).
fn reap() {
    loop {
        let dead = without_interrupts(|| {
            let mut s = SCHED.lock();
            let cur = s.current;
            let id = s.tasks.iter().enumerate().position(|(i, t)| {
                i != cur
                    && matches!(
                        t,
                        Some(Task {
                            state: State::Dead,
                            ..
                        })
                    )
            })?;
            let (size, cr3) = s.tasks[id]
                .as_ref()
                .map_or((0, 0), |t| (t.stack_size, t.cr3));
            // Marca como "em liberação" para ninguém reutilizar o slot ainda.
            s.tasks[id].as_mut().expect("existe").state = State::Reaping;
            Some((id, size, cr3))
        });
        let Some((id, size, cr3)) = dead else { return };
        if size > 0 {
            stack::unmap(id, size);
        }
        if cr3 != 0 {
            crate::process::free_address_space(cr3);
        }
        crate::gui::forget_owner(id);
        without_interrupts(|| SCHED.lock().tasks[id] = None);
        REAPED.fetch_add(1, Ordering::Relaxed);
    }
}

// --- Consultas (diagnóstico e gates) -----------------------------------------

pub fn switches() -> u64 {
    SWITCHES.load(Ordering::Relaxed)
}

pub fn reaped() -> u64 {
    REAPED.load(Ordering::Relaxed)
}

pub fn exists(id: TaskId) -> bool {
    without_interrupts(|| SCHED.lock().tasks.get(id).is_some_and(Option::is_some))
}

/// Nome da tarefa dona do slot (para mensagens de falha). Não trava.
pub fn task_name(id: TaskId) -> &'static str {
    SCHED
        .try_lock()
        .and_then(|s| s.tasks.get(id).copied().flatten())
        .map(|t| t.name)
        .unwrap_or("?")
}

#[allow(dead_code)] // usado em diagnóstico
pub fn dump() {
    without_interrupts(|| {
        let s = SCHED.lock();
        for (i, t) in s.tasks.iter().enumerate() {
            if let Some(t) = t {
                kprintln!("  tarefa {i:2} {:10} {:?}", t.name, t.state);
            }
        }
    });
}
