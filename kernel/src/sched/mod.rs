//! Escalonador de tarefas de kernel (fase C2; por CPU desde a C10e-2).
//!
//! - Round-robin preemptivo: a cada tick do timer (10 ms) a tarefa atual cede
//!   a CPU para a próxima pronta. Cada CPU tem o próprio timer do LAPIC; só o
//!   tick do BSP avança o relógio e acorda quem está dormindo.
//! - Tabela global fixa de `MAX_TASKS`, sem alocação no caminho do timer (o
//!   handler não pode tocar no heap: a tarefa interrompida pode estar com o
//!   lock dele). O lock `SCHED` só é tomado com interrupções desligadas, então
//!   numa mesma CPU ele nunca é disputado por um handler; entre CPUs é um
//!   spinlock comum.
//! - Uma tarefa atual **por CPU** (`CURRENT`). Cada CPU escolhe a próxima
//!   tarefa pronta que não esteja em outra CPU (`ON_CPU`) e que possa rodar
//!   nela (afinidade: as tarefas ociosas são fixas). Sem nenhuma, roda a
//!   tarefa ociosa dela.
//! - Troca entre CPUs: `ON_CPU[próxima]` é marcado sob o lock; o da anterior só
//!   é limpo **depois** do `switch_context` (`finish_switch`, já na pilha da
//!   próxima). Até lá nenhuma outra CPU pega a anterior, cujo `rsp` ainda não
//!   foi salvo.
//! - `wake` numa tarefa que ainda não dormiu deixa um aviso (`woken`): o
//!   próximo `block_if`/`sleep_if` volta na hora. Sem isso, um `wake` vindo de
//!   outra CPU entre o teste e o bloqueio se perderia.
//! - TLB: todo desmapeamento de memória do kernel incrementa
//!   `paging::tlb_gen`; cada CPU recarrega o CR3 ao escalonar quando a
//!   geração mudou (pilhas de tarefas mortas são reaproveitadas por outras).
//! - Tarefa 0 = `kmain` (o fluxo de boot, na pilha do bootloader). Cada CPU
//!   tem uma tarefa ociosa sempre pronta: libera tarefas mortas e faz `hlt`.
//!   A do BSP é criada aqui; a de cada AP é o próprio fluxo de boot dela
//!   ([`ap_main`]).
//!
//! Ver `docs/kernel.md` (seção Escalonador).

mod context;
mod fpu;
pub mod stack;
pub mod workqueue;

use core::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};

use spin::Mutex;
use x86_64::PhysAddr;
use x86_64::instructions::interrupts::{self, without_interrupts};
use x86_64::registers::control::{Cr3, Cr3Flags};
use x86_64::structures::paging::PhysFrame;

use crate::kprintln;
use crate::smp::{MAX_CPUS, cpu_index};

pub const MAX_TASKS: usize = 64;
const NONE: usize = usize::MAX;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    Ready,
    Running,
    Sleeping {
        until: u64,
    },
    Blocked,
    Dead,
    /// Morta, com a pilha sendo liberada por uma tarefa ociosa.
    Reaping,
}

#[derive(Debug, Clone, Copy)]
struct Task {
    name: &'static str,
    state: State,
    /// Tamanho da pilha própria (slot em `stack`); 0 = sem pilha própria
    /// (a `kmain` e as ociosas das APs usam a pilha do boot).
    stack_size: u64,
    /// CR3 do processo (0 = espaço do kernel).
    cr3: u64,
    /// Só roda nesta CPU (`None` = em qualquer uma).
    cpu: Option<u8>,
    /// Tarefa ociosa (só escolhida quando não há mais nada).
    idle: bool,
    /// Recebeu um `wake` enquanto não dormia.
    woken: bool,
    /// Ticks do timer em que esteve numa CPU (estatísticas).
    ticks: u64,
}

struct Scheduler {
    tasks: [Option<Task>; MAX_TASKS],
}

static SCHED: Mutex<Scheduler> = Mutex::new(Scheduler {
    tasks: [None; MAX_TASKS],
});

/// `rsp` salvo de cada tarefa (fora do lock: o `switch_context` grava nele
/// depois de soltar o `SCHED`).
static RSP: [AtomicU64; MAX_TASKS] = [const { AtomicU64::new(0) }; MAX_TASKS];
/// A tarefa está numa CPU (rodando, ou saindo dela e com o `rsp` por salvar).
static ON_CPU: [AtomicBool; MAX_TASKS] = [const { AtomicBool::new(false) }; MAX_TASKS];
/// Tarefa atual de cada CPU.
static CURRENT: [AtomicUsize; MAX_CPUS] = [const { AtomicUsize::new(0) }; MAX_CPUS];
/// Tarefa que a CPU acabou de deixar (o `finish_switch` limpa o `ON_CPU`).
static PREV: [AtomicUsize; MAX_CPUS] = [const { AtomicUsize::new(NONE) }; MAX_CPUS];
/// Última geração do TLB que cada CPU aplicou.
static TLB_SEEN: [AtomicU64; MAX_CPUS] = [const { AtomicU64::new(0) }; MAX_CPUS];

/// Ticks do timer somados em todas as CPUs.
static TOTAL_TICKS: AtomicU64 = AtomicU64::new(0);
static SWITCHES: AtomicU64 = AtomicU64::new(0);
/// CR3 do kernel (o da tarefa `kmain`), usado por todas as tarefas de kernel.
static KERNEL_CR3: AtomicU64 = AtomicU64::new(0);
static REAPED: AtomicU64 = AtomicU64::new(0);
/// CPUs (bits) que já rodaram uma tarefa que não é ociosa.
static CPUS_USED: AtomicU64 = AtomicU64::new(0);
/// CPUs (bits) que já rodaram um processo de usuário.
static USER_CPUS: AtomicU64 = AtomicU64::new(0);

/// Identificador de tarefa (índice na tabela).
pub type TaskId = usize;

/// Como criar uma tarefa.
struct New {
    stack_size: u64,
    entry: fn(u64),
    arg: u64,
    cr3: u64,
    cpu: Option<u8>,
    idle: bool,
    /// Pronta já (`false` = fica bloqueada até um [`start`]).
    start: bool,
}

pub fn init() {
    KERNEL_CR3.store(Cr3::read().0.start_address().as_u64(), Ordering::SeqCst);
    without_interrupts(|| {
        let mut s = SCHED.lock();
        s.tasks[0] = Some(Task {
            name: "kmain",
            state: State::Running,
            stack_size: 0,
            cr3: 0,
            cpu: None,
            idle: false,
            woken: false,
            ticks: 0,
        });
        ON_CPU[0].store(true, Ordering::SeqCst);
        CURRENT[0].store(0, Ordering::SeqCst);
    });
    spawn_inner(
        "idle",
        New {
            stack_size: stack::KERNEL_STACK,
            entry: call_unit,
            arg: idle as *const () as u64,
            cr3: 0,
            cpu: Some(0),
            idle: true,
            start: true,
        },
    )
    .expect("não foi possível criar a tarefa idle");
    workqueue::init();
}

/// Entrada de uma CPU de aplicação no escalonador (C10e-2): o fluxo de boot
/// da AP vira a tarefa ociosa dela (fixa nela), o timer do LAPIC dela liga e
/// a partir daí ela roda o que estiver pronto.
pub fn ap_main(cpu: usize) -> ! {
    let registered = cpu < MAX_CPUS
        && without_interrupts(|| {
            let mut s = SCHED.lock();
            let Some(id) = s.tasks.iter().position(Option::is_none) else {
                return false;
            };
            s.tasks[id] = Some(Task {
                name: "idle-ap",
                state: State::Running,
                stack_size: 0,
                cr3: 0,
                cpu: Some(cpu as u8),
                idle: true,
                woken: false,
            ticks: 0,
            });
            ON_CPU[id].store(true, Ordering::SeqCst);
            CURRENT[cpu].store(id, Ordering::SeqCst);
            TLB_SEEN[cpu].store(crate::mm::paging::tlb_gen(), Ordering::SeqCst);
            true
        });
    if !registered {
        // Sem vaga na tabela: a CPU fica parada (as outras seguem).
        loop {
            interrupts::disable();
            x86_64::instructions::hlt();
        }
    }
    crate::arch::apic::start_timer();
    idle()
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
    // SAFETY: `f` veio de um `fn()` em `spawn`/`init`.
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
    spawn_inner(
        name,
        New {
            stack_size,
            entry,
            arg,
            cr3: 0,
            cpu: None,
            idle: false,
            start: true,
        },
    )
}

/// Cria a tarefa de um processo de usuário: roda com o CR3 `cr3`. O espaço
/// de endereçamento é liberado (`process::free_address_space`) no `reap`.
///
/// A tarefa nasce **parada**: só roda depois de [`start`], quando o processo
/// já está todo montado (com várias CPUs, outra poderia pegá-la na hora).
pub fn spawn_user(
    name: &'static str,
    stack_size: u64,
    entry: fn(u64),
    arg: u64,
    cr3: u64,
) -> Result<TaskId, &'static str> {
    spawn_inner(
        name,
        New {
            stack_size,
            entry,
            arg,
            cr3,
            cpu: None,
            idle: false,
            start: false,
        },
    )
}

/// Libera uma tarefa criada parada ([`spawn_user`]).
pub fn start(id: TaskId) {
    wake(id);
}

pub fn kernel_cr3() -> u64 {
    KERNEL_CR3.load(Ordering::SeqCst)
}

fn spawn_inner(name: &'static str, new: New) -> Result<TaskId, &'static str> {
    // Reserva o slot (com IRQs desligadas), mapeia a pilha fora do lock
    // (mapear aloca frames e tabelas: não pode rodar com SCHED travado).
    let id = without_interrupts(|| {
        let mut s = SCHED.lock();
        let id = s.tasks.iter().position(Option::is_none)?;
        s.tasks[id] = Some(Task {
            name,
            state: State::Blocked, // ainda não executável
            stack_size: new.stack_size,
            cr3: new.cr3,
            cpu: new.cpu,
            idle: new.idle,
            woken: false,
            ticks: 0,
        });
        Some(id)
    })
    .ok_or("tabela de tarefas cheia")?;

    if let Err(e) = stack::map(id, new.stack_size) {
        without_interrupts(|| SCHED.lock().tasks[id] = None);
        return Err(e);
    }
    // SAFETY: a pilha do slot `id` acabou de ser mapeada; o topo é alinhado.
    let rsp = unsafe { context::init_stack(stack::top(id), new.entry, new.arg) };
    fpu::reset(id);
    RSP[id].store(rsp, Ordering::SeqCst);

    if new.start {
        without_interrupts(|| {
            let mut s = SCHED.lock();
            s.tasks[id].as_mut().expect("slot reservado").state = State::Ready;
        });
    }
    Ok(id)
}

/// Ponto de entrada comum (chamado pelo trampolim).
extern "sysv64" fn task_entry(entry: usize, arg: u64) -> ! {
    // Primeira execução: termina a troca que trouxe esta tarefa.
    finish_switch();
    // SAFETY: `entry` foi gravado por `init_stack` a partir de um `fn(u64)`.
    let entry: fn(u64) = unsafe { core::mem::transmute::<usize, fn(u64)>(entry) };
    interrupts::enable();
    entry(arg);
    exit();
}

/// Termina a tarefa atual. A pilha é liberada depois, por uma tarefa ociosa.
pub fn exit() -> ! {
    without_interrupts(|| {
        let mut s = SCHED.lock();
        let cur = CURRENT[cpu_index()].load(Ordering::Relaxed);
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

/// Põe a tarefa atual em `state` (se ainda estiver rodando: uma tarefa morta
/// por `kill` enquanto rodava em outra CPU continua morta) e escalona.
/// `consume_wake`: um `wake` pendente cancela a espera.
/// Interrupções desligadas.
fn wait_in(state: State, consume_wake: bool) {
    let mut s = SCHED.lock();
    let cur = CURRENT[cpu_index()].load(Ordering::Relaxed);
    if let Some(t) = s.tasks[cur].as_mut() {
        if consume_wake && t.woken {
            t.woken = false;
            return;
        }
        if t.state == State::Running {
            t.state = state;
        }
    }
    drop(s);
    schedule();
}

/// Esquece um `wake` pendente da tarefa atual. Interrupções desligadas.
fn clear_woken() {
    let mut s = SCHED.lock();
    let cur = CURRENT[cpu_index()].load(Ordering::Relaxed);
    if let Some(t) = s.tasks[cur].as_mut() {
        t.woken = false;
    }
}

/// Dorme por pelo menos `ticks` ticks do timer.
pub fn sleep_ticks(ticks: u64) {
    let until = crate::arch::apic::ticks() + ticks;
    without_interrupts(|| wait_in(State::Sleeping { until }, false));
}

/// Bloqueia a tarefa atual se `cond()` for verdadeira. Um `wake` que chegue
/// depois do início (mesmo de outra CPU, entre o teste e o bloqueio) não se
/// perde: o bloqueio volta na hora.
pub fn block_if(cond: impl FnOnce() -> bool) {
    without_interrupts(|| {
        clear_woken();
        if cond() {
            wait_in(State::Blocked, true);
        }
    });
}

/// Dorme até `ticks` ticks **ou** até um `wake`, se `cond()` for verdadeira
/// (com a mesma garantia de [`block_if`]).
pub fn sleep_if(ticks: u64, cond: impl FnOnce() -> bool) {
    let until = crate::arch::apic::ticks() + ticks;
    without_interrupts(|| {
        clear_woken();
        if cond() {
            wait_in(State::Sleeping { until }, true);
        }
    });
}

/// Mata uma tarefa que não seja a atual (nem a `kmain` nem uma ociosa). Se
/// ela estiver rodando em outra CPU, sai de lá no próximo tick. A limpeza
/// (pilha, espaço de endereçamento) acontece no `reap`, quando ela já saiu da
/// CPU. Retorna se a tarefa existia.
pub fn kill(id: TaskId) -> bool {
    without_interrupts(|| {
        let mut s = SCHED.lock();
        if id == CURRENT[cpu_index()].load(Ordering::Relaxed) || id == 0 {
            return false;
        }
        match s.tasks.get_mut(id).and_then(Option::as_mut) {
            Some(t) if !t.idle && !matches!(t.state, State::Dead | State::Reaping) => {
                t.state = State::Dead;
                true
            }
            _ => false,
        }
    })
}

/// Acorda uma tarefa bloqueada ou dormindo; numa que ainda está rodando (ou
/// pronta), deixa o aviso para a próxima espera. Seguro em interrupção.
pub fn wake(id: TaskId) {
    without_interrupts(|| {
        let mut s = SCHED.lock();
        if let Some(t) = s.tasks.get_mut(id).and_then(Option::as_mut) {
            match t.state {
                State::Blocked | State::Sleeping { .. } => t.state = State::Ready,
                State::Running | State::Ready => t.woken = true,
                State::Dead | State::Reaping => {}
            }
        }
    });
}

/// Identificador da tarefa atual (desta CPU).
pub fn current() -> TaskId {
    without_interrupts(|| CURRENT[cpu_index()].load(Ordering::Relaxed))
}

/// Chamado pelo handler do timer, depois do EOI, com interrupções desligadas.
/// Só o tick do BSP acorda quem dorme; todas as CPUs escalonam.
pub fn on_tick(now: u64, bsp: bool) {
    // Contabilidade de CPU: este tick pertence à tarefa que está nesta CPU.
    TOTAL_TICKS.fetch_add(1, Ordering::Relaxed);
    {
        let cur = CURRENT[cpu_index()].load(Ordering::Relaxed);
        if let Some(mut s) = SCHED.try_lock()
            && let Some(Some(t)) = s.tasks.get_mut(cur)
        {
            t.ticks += 1;
        }
    }
    if bsp {
        let mut s = SCHED.lock();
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

/// A tarefa `i` pode ser escolhida pela CPU `cpu`? (`idle`: procura a ociosa)
fn eligible(s: &Scheduler, i: usize, cpu: usize, idle: bool) -> bool {
    match s.tasks[i] {
        Some(t) => {
            t.state == State::Ready
                && t.idle == idle
                && t.cpu.is_none_or(|c| c as usize == cpu)
                && !ON_CPU[i].load(Ordering::Acquire)
        }
        None => false,
    }
}

/// Escolhe a próxima tarefa pronta para esta CPU e troca para ela.
/// Interrupções desligadas.
fn schedule() {
    let cpu = cpu_index();
    let (old_rsp, new_rsp) = {
        let mut s = SCHED.lock();
        let cur = CURRENT[cpu].load(Ordering::Relaxed);
        // `Ready` aqui = acordada por outra CPU entre `wait_in` e este lock
        // (ainda está nesta CPU): pode simplesmente continuar.
        let cur_running =
            s.tasks[cur].is_some_and(|t| matches!(t.state, State::Running | State::Ready));
        let pick = (1..=MAX_TASKS)
            .map(|i| (cur + i) % MAX_TASKS)
            .find(|&i| eligible(&s, i, cpu, false));
        let next = match pick {
            Some(n) => n,
            // Ninguém mais pronto: se a atual pode continuar, continua; senão
            // vai para a ociosa desta CPU.
            None if cur_running => {
                s.tasks[cur].as_mut().expect("tarefa atual existe").state = State::Running;
                return;
            }
            None => match (0..MAX_TASKS).find(|&i| eligible(&s, i, cpu, true)) {
                Some(n) => n,
                None => return,
            },
        };
        if next == cur {
            return;
        }
        if cur_running {
            s.tasks[cur].as_mut().expect("tarefa atual existe").state = State::Ready;
        }
        let t = s.tasks[next].as_mut().expect("tarefa escolhida existe");
        t.state = State::Running;
        let t = *t;
        ON_CPU[next].store(true, Ordering::Release);
        CURRENT[cpu].store(next, Ordering::Relaxed);
        PREV[cpu].store(cur, Ordering::Relaxed);
        if !t.idle {
            CPUS_USED.fetch_or(1 << (cpu % 64), Ordering::Relaxed);
        }
        if t.cr3 != 0 {
            USER_CPUS.fetch_or(1 << (cpu % 64), Ordering::Relaxed);
        }

        // Pilha de kernel para interrupções vindas de ring 3 e espaço de
        // endereçamento da próxima tarefa.
        if t.stack_size > 0 {
            crate::arch::gdt::set_kernel_stack(cpu, stack::top(next));
        }
        let cr3 = if t.cr3 != 0 {
            t.cr3
        } else {
            KERNEL_CR3.load(Ordering::Relaxed)
        };
        // Geração do TLB: lida sob o lock, depois de quem desmapeou ter
        // incrementado (o slot só volta a ser usado depois disso).
        let generation = crate::mm::paging::tlb_gen();
        let stale = TLB_SEEN[cpu].swap(generation, Ordering::Relaxed) != generation;
        if stale || Cr3::read().0.start_address().as_u64() != cr3 {
            let frame = PhysFrame::containing_address(PhysAddr::new(cr3));
            // SAFETY: `cr3` é a P4 do kernel ou de um processo, que contém
            // todos os mapeamentos do kernel (inclusive esta pilha e este
            // código). Recarregar descarta o TLB (as páginas não são globais).
            unsafe { Cr3::write(frame, Cr3Flags::empty()) };
        }
        (RSP[cur].as_ptr(), RSP[next].load(Ordering::Acquire))
        // o lock é liberado aqui, antes da troca
    };
    SWITCHES.fetch_add(1, Ordering::Relaxed);
    // Salva o estado SSE/FPU de quem sai (o `PREV` foi gravado sob o lock); o de quem entra é
    // restaurado em `finish_switch`.
    let leaving = PREV[cpu_index()].load(Ordering::Relaxed);
    if leaving != NONE {
        // SAFETY: `leaving` roda nesta CPU até o `switch_context`; EM = 0.
        unsafe { fpu::save(leaving) };
    }
    // SAFETY: `old_rsp` aponta para um `AtomicU64` estático (endereço
    // estável, mesmo leiaute de `u64`); `new_rsp` foi salvo por
    // `switch_context` ou `init_stack`, e ninguém mais usa a próxima tarefa
    // (`ON_CPU`). Interrupções estão desligadas.
    unsafe { context::switch_context(old_rsp, new_rsp) };
    finish_switch();
}

/// Depois de uma troca, já na pilha da tarefa nova: a anterior saiu de vez
/// desta CPU (o `rsp` dela está salvo) e pode ser escolhida por outra.
fn finish_switch() {
    let cpu = cpu_index();
    let prev = PREV[cpu].swap(NONE, Ordering::Relaxed);
    // SAFETY: a tarefa atual é esta; o estado foi salvo por quem a tirou da CPU (ou é o inicial).
    unsafe { fpu::restore(CURRENT[cpu].load(Ordering::Relaxed)) };
    if prev != NONE {
        ON_CPU[prev].store(false, Ordering::Release);
    }
}

/// Tarefa ociosa (uma por CPU): libera pilhas de tarefas mortas e espera
/// interrupções.
///
/// Se uma interrupção (ex.: fim de leitura do disco) acordou alguém, cede a vez
/// **na hora**, em vez de esperar o próximo tique do timer (até 10 ms por
/// operação de E/S). A checagem e o `hlt` são atômicos (`sti; hlt`).
fn idle() -> ! {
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

/// Há tarefa (não ociosa) pronta para esta CPU? (interrupções desligadas)
fn anyone_ready() -> bool {
    let cpu = cpu_index();
    let s = SCHED.lock();
    (0..MAX_TASKS).any(|i| eligible(&s, i, cpu, false))
}

/// Libera os slots de tarefas mortas que já saíram da CPU (contexto de
/// tarefa, nunca de IRQ).
fn reap() {
    loop {
        let dead = without_interrupts(|| {
            let mut s = SCHED.lock();
            let id = (0..MAX_TASKS).find(|&i| {
                matches!(
                    s.tasks[i],
                    Some(Task {
                        state: State::Dead,
                        ..
                    })
                ) && !ON_CPU[i].load(Ordering::Acquire)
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
        crate::process::revoke_surfaces_of(id);
        crate::gui::forget_owner(id);
        without_interrupts(|| SCHED.lock().tasks[id] = None);
        REAPED.fetch_add(1, Ordering::Relaxed);
    }
}

// --- Consultas (diagnóstico e gates) -----------------------------------------

/// Tarefa para as estatísticas: (id, nome, executando agora?, ticks, ociosa?).
pub struct TaskStat {
    pub id: TaskId,
    pub name: &'static str,
    pub running: bool,
    pub ticks: u64,
    pub idle: bool,
}

/// Fotografia das tarefas vivas e do total de ticks (todas as CPUs).
pub fn task_stats() -> (alloc::vec::Vec<TaskStat>, u64) {
    without_interrupts(|| {
        let s = SCHED.lock();
        let list = s
            .tasks
            .iter()
            .enumerate()
            .filter_map(|(id, t)| {
                let t = (*t)?;
                (!matches!(t.state, State::Dead | State::Reaping)).then_some(TaskStat {
                    id,
                    name: t.name,
                    running: ON_CPU[id].load(Ordering::Relaxed) && !t.idle,
                    ticks: t.ticks,
                    idle: t.idle,
                })
            })
            .collect();
        (list, TOTAL_TICKS.load(Ordering::Relaxed))
    })
}

pub fn switches() -> u64 {
    SWITCHES.load(Ordering::Relaxed)
}

pub fn reaped() -> u64 {
    REAPED.load(Ordering::Relaxed)
}

/// CPUs (bits) que já rodaram tarefas que não são ociosas.
pub fn cpus_used() -> u64 {
    CPUS_USED.load(Ordering::Relaxed)
}

/// CPUs (bits) que já rodaram processos de usuário.
pub fn user_cpus() -> u64 {
    USER_CPUS.load(Ordering::Relaxed)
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
                kprintln!(
                    "  tarefa {i:2} {:10} {:?} cpu {:?} na cpu {}",
                    t.name,
                    t.state,
                    t.cpu,
                    ON_CPU[i].load(Ordering::Relaxed)
                );
            }
        }
    });
}
