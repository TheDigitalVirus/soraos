//! Processos de usuário em ring 3 (fases C5d-1 e C5d-2).
//!
//! - Cada processo tem sua própria tabela P4: as entradas do kernel são
//!   copiadas (sem permissão de usuário) e a entrada 1 (`USER_START..USER_END`,
//!   512 GiB) é privada do processo.
//! - O processo roda numa tarefa normal do escalonador; a troca de tarefa
//!   carrega o CR3 dele e aponta o RSP0 da TSS para a pilha de kernel da tarefa.
//! - Falha em ring 3 (#PF, #GP, #UD...) encerra só o processo.
//!
//! - Imagem: ELF PIE (`elf::load`) ou código plano (`programs`), carregada em
//!   `USER_CODE`; heap a partir de `USER_HEAP_START`, que cresce por syscall;
//!   pilha abaixo de `USER_STACK_TOP`.
//! - Dados: o kernel pode anexar uma **entrada** (lida por `input_read`) e o
//!   processo devolve uma **saída** (`result`), usadas pelo runtime de apps.
//!
//! Limitação: entradas P4 do kernel criadas **depois** do processo não
//! aparecem na tabela dele. Hoje todas as regiões do kernel já existem antes
//! do primeiro processo (ver `docs/kernel.md`).

pub mod elf;
pub mod programs;
pub mod syscall;

use crate::sync::IrqMutex;
use alloc::collections::VecDeque;
use alloc::string::String;
use alloc::vec::Vec;
use core::sync::atomic::{AtomicUsize, Ordering};

use sora_host_common::Capability;
use sora_host_common::gfx::{Frame, InputEvent, Surfaces};
use sora_host_common::keys::{Key, KeyCode};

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
/// Onde a imagem do processo é carregada.
pub const USER_CODE: u64 = USER_START;
/// Início do heap (cresce com a syscall `mem_grow`).
pub const USER_HEAP_START: u64 = 0x0000_00A0_0000_0000;
pub const USER_HEAP_MAX: u64 = 256 * 1024 * 1024;
/// Região de `mem_map` (W1): memória de usuário com permissões trocáveis (RW → RX para o código AOT).
pub const USER_MAP_START: u64 = 0x0000_00B0_0000_0000;
pub const USER_MAP_MAX: u64 = 1024 * 1024 * 1024;
pub const USER_STACK_TOP: u64 = 0x0000_00F0_0000_0000;
/// Pilha dos programas de teste escritos à mão.
const FLAT_STACK: u64 = 16 * 1024;
/// Maior saída aceita de um processo (`result`).
pub const MAX_OUTPUT: u64 = 4 * 1024 * 1024;

/// Imagem pronta para carregar: bytes a partir de `USER_CODE`, uma flag de
/// escrita por página, ponto de entrada absoluto e tamanho da pilha.
pub struct Image {
    pub bytes: Vec<u8>,
    pub writable: Vec<bool>,
    /// Páginas executáveis (segmentos `PF_X`); as outras têm NX (C10d).
    pub exec: Vec<bool>,
    pub entry: u64,
    pub stack_size: u64,
}

impl Image {
    /// Código de máquina plano (somente leitura), entrada no início.
    pub fn flat(code: &[u8]) -> Self {
        Self {
            bytes: code.to_vec(),
            writable: alloc::vec![false; code.len().div_ceil(4096).max(1)],
            exec: alloc::vec![true; code.len().div_ceil(4096).max(1)],
            entry: USER_CODE,
            stack_size: FLAT_STACK,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Exit {
    Running,
    Exited(i64),
    Faulted(&'static str),
    Killed,
}

struct Proc {
    name: &'static str,
    /// Diretório de trabalho (informado pelo runtime; os filhos herdam).
    cwd: String,
    exit: Exit,
    logs: Vec<String>,
    input: Option<Vec<u8>>,
    output: Option<Vec<u8>>,
    heap_end: u64,
    /// Fim da região de `mem_map` (os endereços não são reaproveitados).
    map_end: u64,
    /// Capabilities do app (o kernel também confere, além do runtime).
    caps: Vec<Capability>,
    surfaces: Surfaces,
    /// Swapchains com buffers compartilhados (G1): superfície → buffers e último entregue.
    swaps: alloc::collections::BTreeMap<u32, MappedSwap>,
    events: VecDeque<InputEvent>,
    last_error: String,
    /// Título das janelas do processo (nome do app).
    label: String,
    /// `sora:app/term` roteirizado (testes): linhas e teclas; acabou = fim da
    /// entrada. Os dois `None` = teclado de verdade.
    term_input: Option<VecDeque<String>>,
    script_keys: Option<VecDeque<Key>>,
    /// Teclas do teclado ainda não lidas, e a linha em edição por `read-line`.
    keys_in: VecDeque<Key>,
    term_line: String,
    /// Tudo o que o processo escreveu no terminal (até `MAX_TERM_OUTPUT`).
    term_output: String,
    /// Resposta pendente da última syscall de arquivo (lida por `fs_reply`).
    reply: Vec<u8>,
    /// Processo cujo terminal este usa (ele mesmo, ou quem o iniciou por
    /// `sora:app/proc`).
    term_owner: TaskId,
    /// Nível na cadeia de apps iniciados uns pelos outros (0 = primeiro).
    depth: usize,
    /// Filhos de `proc.spawn` ainda não esperados (A4a).
    children: Vec<crate::apps::JobId>,
    /// Handles com direitos (H1).
    handles: crate::handle::HandleTable,
    /// Pode mapear o framebuffer e assumir a entrada (`Spawn::display`).
    display: bool,
    /// Região do framebuffer mapeada (início, fim): não é do processo, nunca é liberada.
    fb_range: Option<(u64, u64)>,
    /// Mapeamentos de memória compartilhada (`handle_map`): (início, páginas, objeto). O `Arc`
    /// mantém os frames vivos enquanto houver mapeamento.
    shared_maps: Vec<(u64, u64, alloc::sync::Arc<crate::handle::Object>)>,
    /// Superfícies de outros processos que este pode usar (H1, passo 4).
    borrowed: sora_host_common::gfx::BorrowedTable,
}

impl Proc {
    /// Terminal com entrada roteirizada (testes)?
    fn scripted(&self) -> bool {
        self.term_input.is_some() || self.script_keys.is_some()
    }
}

/// Mais teclas pendentes por terminal (o excesso é descartado).
const MAX_KEYS: usize = 256;

/// Saída de terminal guardada por processo (o excesso só vai para a tela).
const MAX_TERM_OUTPUT: usize = 64 * 1024;
/// Maior linha digitada.
const MAX_TERM_LINE: usize = 4096;

/// Opções de criação de processo.
#[derive(Default)]
pub struct Spawn {
    /// Dados entregues pela syscall `input_read`.
    pub input: Option<Vec<u8>>,
    pub caps: Vec<Capability>,
    /// Eventos de entrada já na fila ao começar (testes, conformance).
    pub events: Vec<InputEvent>,
    /// Título das janelas (nome do app).
    pub label: String,
    /// Linhas para `term.read-line` (`None` = teclado).
    pub term_input: Option<Vec<String>>,
    /// Teclas para `term.read-key` (com `term_input`, roteiro; `None` = teclado).
    pub term_keys: Option<Vec<Key>>,
    /// Usar o terminal deste processo (filho de `proc.run`).
    pub term_owner: Option<TaskId>,
    pub depth: usize,
    /// Não começa a rodar até [`start`] (ex.: `proc.spawn`, que ainda passa
    /// pontas de canal ao filho).
    pub paused: bool,
    /// Processo de exibição (o compositor): pode mapear o framebuffer (`fb_map`) e assumir a
    /// entrada (`input_grab`). Só o kernel concede; o manifesto não tem como pedir.
    pub display: bool,
    /// Diretório de trabalho inicial (relativo à raiz da pasta pessoal).
    pub cwd: String,
}

/// Mais eventos pendentes por processo (o excesso é descartado).
const MAX_EVENTS: usize = 256;

/// Resultado de `wait`.
#[derive(Debug)]
pub struct Finished {
    pub exit: Exit,
    pub logs: Vec<String>,
    pub output: Option<Vec<u8>>,
    /// Último quadro de cada superfície que o processo criou.
    pub frames: Vec<Frame>,
    /// O que o processo escreveu no terminal.
    pub term_output: String,
}

/// Usado por tarefas (apps, compositor) e por syscalls: lock que desliga as
/// interrupções.
static PROCS: IrqMutex<Vec<Option<Proc>>> = IrqMutex::new(Vec::new());

/// Canais entre apps (`sora:app/ipc`, A4a). Regras em `host_common::ipc`;
/// o processo é identificado pelo `TaskId`. Nunca travado junto com `PROCS`.
static IPC: Mutex<sora_host_common::ipc::Hub> = Mutex::new(sora_host_common::ipc::Hub::new());
/// Frames em uso por espaços de endereçamento de processos (tabelas + páginas).
static LIVE_FRAMES: AtomicUsize = AtomicUsize::new(0);
static LIVE_SPACES: AtomicUsize = AtomicUsize::new(0);

/// Frame zerado para objetos `Shared` (devolva com [`free_frame_phys`]).
pub(crate) fn alloc_frame_phys() -> Result<u64, &'static str> {
    alloc_frame().map(|f| f.start_address().as_u64())
}

pub(crate) fn free_frame_phys(phys: u64) {
    free_frame(phys);
}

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

/// Cria o espaço de endereçamento com a imagem em `USER_CODE` e a pilha.
/// Retorna o endereço físico da P4 (valor de CR3).
fn new_address_space(img: &Image) -> Result<u64, &'static str> {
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
        for (i, chunk) in img.bytes.chunks(4096).enumerate() {
            let mut flags = PageTableFlags::PRESENT;
            if img.writable.get(i).copied().unwrap_or(false) {
                flags |= PageTableFlags::WRITABLE;
            }
            if !img.exec.get(i).copied().unwrap_or(false) {
                flags |= PageTableFlags::NO_EXECUTE;
            }
            map(USER_CODE + i as u64 * 4096, flags, chunk)?;
        }
        for i in 0..img.stack_size.div_ceil(4096) {
            map(
                USER_STACK_TOP - (i + 1) * 4096,
                PageTableFlags::PRESENT | PageTableFlags::WRITABLE | PageTableFlags::NO_EXECUTE,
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

/// W^X dos processos (gate `USER wx`): monta um espaço de endereçamento com
/// uma página de código e uma de dados (como um ELF com `PF_X` só no código),
/// confere a metade de usuário e libera.
pub fn wx_audit_user() -> Result<crate::mm::wx::Audit, &'static str> {
    let img = Image {
        bytes: alloc::vec![0u8; 8192],
        writable: alloc::vec![false, true],
        exec: alloc::vec![true, false],
        entry: USER_CODE,
        stack_size: 8192,
    };
    let p4 = new_address_space(&img)?;
    let a = crate::mm::wx::audit(Some(p4));
    free_address_space(p4);
    Ok(a)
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
                        // Memória compartilhada (BIT_9): o dono dos frames é o objeto.
                        if !e1.flags().contains(SHARED_PTE) {
                            free_frame(e1.addr().as_u64());
                        }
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

/// Cria um espaço de endereçamento com `code`, ativa-o (com interrupções
/// desligadas) só durante `f` e o destrói. Para autotestes de proteção.
pub fn with_test_space<T>(code: &[u8], f: impl FnOnce() -> T) -> Result<T, &'static str> {
    let cr3 = new_address_space(&Image::flat(code))?;
    let kernel = x86_64::registers::control::Cr3::read();
    let r = without_interrupts(|| {
        let frame = PhysFrame::containing_address(PhysAddr::new(cr3));
        // SAFETY: a P4 nova contém todos os mapeamentos do kernel; voltamos à
        // P4 do kernel antes de reabilitar interrupções.
        unsafe { x86_64::registers::control::Cr3::write(frame, kernel.1) };
        let r = f();
        // SAFETY: P4 original do kernel.
        unsafe { x86_64::registers::control::Cr3::write(kernel.0, kernel.1) };
        r
    });
    free_address_space(cr3);
    Ok(r)
}

/// Entrada (em ring 0) da tarefa de um processo: salta para ring 3 em `entry`.
fn user_entry(entry: u64) {
    let sel = arch::gdt::selectors();
    // SAFETY: o escalonador já carregou o CR3 do processo, onde a imagem e a
    // pilha estão mapeadas com permissão de usuário. `rsp` fica ≡ 8 (mod 16),
    // como logo após um `call`, que é o que o código Rust de entrada espera.
    unsafe {
        arch::syscall::enter_user(
            entry,
            USER_STACK_TOP - 8,
            sel.user_code.0 as u64,
            sel.user_data.0 as u64,
        )
    }
}

/// Cria um processo que executa `code` (código de máquina x86-64 plano).
pub fn spawn(name: &'static str, code: &[u8]) -> Result<TaskId, &'static str> {
    spawn_image(name, &Image::flat(code), Spawn::default())
}

/// Cria um processo a partir de uma imagem, com uma entrada opcional.
pub fn spawn_image(name: &'static str, img: &Image, opts: Spawn) -> Result<TaskId, &'static str> {
    let cr3 = new_address_space(img)?;
    let entry = img.entry;
    let paused = opts.paused;
    // A tarefa nasce parada (`sched::spawn_user`) e só é liberada com o
    // processo já na tabela: com várias CPUs, outra a pegaria na hora.
    let id = without_interrupts(|| {
        let id = match sched::spawn_user(name, stack::KERNEL_STACK, user_entry, entry, cr3) {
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
            cwd: opts.cwd,
            exit: Exit::Running,
            logs: Vec::new(),
            input: opts.input,
            output: None,
            heap_end: USER_HEAP_START,
            map_end: USER_MAP_START,
            caps: opts.caps,
            surfaces: Surfaces::default(),
            swaps: alloc::collections::BTreeMap::new(),
            events: opts.events.into_iter().collect(),
            last_error: String::new(),
            label: if opts.label.is_empty() {
                name.into()
            } else {
                opts.label
            },
            term_input: opts.term_input.map(VecDeque::from),
            script_keys: opts.term_keys.map(VecDeque::from),
            keys_in: VecDeque::new(),
            term_line: String::new(),
            term_output: String::new(),
            reply: Vec::new(),
            term_owner: opts.term_owner.unwrap_or(id),
            depth: opts.depth,
            children: Vec::new(),
            handles: crate::handle::HandleTable::new(),
            display: opts.display,
            fb_range: None,
            shared_maps: Vec::new(),
            borrowed: Default::default(),
        });
        Ok(id)
    })?;
    if !paused {
        sched::start(id);
    }
    Ok(id)
}

/// Libera um processo criado com `Spawn::paused`.
pub fn start(id: TaskId) {
    sched::start(id);
}

fn set_exit(id: TaskId, exit: Exit) {
    if let Some(Some(p)) = PROCS.lock().get_mut(id)
        && p.exit == Exit::Running
    {
        p.exit = exit;
    }
    // As pontas de canal do processo fecham assim que ele termina.
    without_interrupts(|| IPC.lock().remove_process(id as u64));
    // Os sockets de rede do processo fecham junto (U4b).
    crate::net::sock::close_all(id);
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

/// Espera o processo terminar **e** ser liberado.
pub fn wait(id: TaskId, timeout_ticks: u64) -> Option<Finished> {
    for _ in 0..timeout_ticks {
        // Teste e retirada sob o mesmo lock: o slot pode ser reaproveitado
        // por outro processo (em outra CPU) assim que a tarefa sai da tabela.
        let mut procs = PROCS.lock();
        let done = matches!(procs.get(id), Some(Some(p)) if p.exit != Exit::Running);
        if done && !sched::exists(id) {
            return procs.get_mut(id)?.take().map(|mut p| {
                // O app escreveu direto na memória compartilhada: o último quadro vem de lá.
                for (&sid, m) in &p.swaps {
                    if let Some(last) = m.last
                        && let Ok(px) = m.objs[last].read(0, m.len)
                    {
                        p.surfaces.note_mapped(sid, px, m.commits);
                    }
                }
                p
            }).map(|p| Finished {
                exit: p.exit,
                logs: p.logs,
                output: p.output,
                frames: p.surfaces.into_frames(),
                term_output: p.term_output,
            });
        }
        drop(procs);
        sched::sleep_ticks(1);
    }
    None
}

/// Nome do app e memória mapeada (heap + mapeamentos) do processo `id`, se for um processo.
pub(crate) fn proc_summary(id: usize) -> Option<(String, u64)> {
    let g = PROCS.lock();
    let p = g.get(id)?.as_ref()?;
    let mem = p.heap_end.saturating_sub(USER_HEAP_START) + p.map_end.saturating_sub(USER_MAP_START);
    let name = if p.label.is_empty() { String::from(p.name) } else { p.label.clone() };
    Some((name, mem))
}

fn with_current<T>(f: impl FnOnce(&mut Proc) -> T) -> Option<T> {
    let id = sched::current();
    PROCS.lock().get_mut(id)?.as_mut().map(f)
}

/// Executa `f` na tabela de handles do processo atual.
pub(crate) fn with_handles<T>(
    f: impl FnOnce(&mut crate::handle::HandleTable) -> Result<T, crate::handle::Error>,
) -> Result<T, crate::handle::Error> {
    with_current(|p| f(&mut p.handles)).unwrap_or(Err(crate::handle::Error::BadHandle))
}

/// `handle_open`: abre um arquivo da pasta pessoal como handle (exige a capability `fs`).
pub(crate) fn handle_open(path: &str, rights: u32, create: bool) -> Result<u64, String> {
    with_current(|p| require(p, Capability::Fs)).unwrap_or_else(|| Err("sem processo".into()))?;
    let real =
        crate::fs::home::open(path, create).map_err(|e| alloc::string::ToString::to_string(&e))?;
    // (`home::open` fez a E/S antes, fora do lock; aqui só se mexe na tabela.)
    with_handles(|t| t.insert(crate::handle::Object::file(real), rights))
        .map_err(|e| alloc::format!("handle: {e:?}"))
}

pub(crate) fn input_len() -> usize {
    with_current(|p| p.input.as_ref().map_or(0, Vec::len)).unwrap_or(0)
}

/// Entrada inteira do processo atual (cópia para a syscall `input_read`).
pub(crate) fn input_bytes() -> Option<Vec<u8>> {
    with_current(|p| p.input.clone()).flatten()
}

pub(crate) fn set_output(data: Vec<u8>) {
    with_current(|p| p.output = Some(data));
}

pub(crate) fn set_last_error(msg: String) {
    with_current(|p| p.last_error = msg);
}

pub(crate) fn last_error() -> String {
    with_current(|p| p.last_error.clone()).unwrap_or_default()
}

fn require(p: &Proc, cap: Capability) -> Result<(), String> {
    if p.caps.contains(&cap) {
        Ok(())
    } else {
        Err(alloc::format!(
            "capability '{}' negada pelo kernel",
            cap.as_str()
        ))
    }
}

/// Buffers de um swapchain compartilhado com o compositor.
struct MappedSwap {
    objs: Vec<alloc::sync::Arc<crate::handle::Object>>,
    /// Bytes úteis de cada buffer (`largura * altura * 4`; o objeto é arredondado a páginas).
    len: usize,
    /// Buffers entregues que o app ainda não viu liberados (se o `compd` morrer, são devolvidos de uma vez).
    outstanding: Vec<bool>,
    /// Último buffer entregue e quantos já foram.
    last: Option<usize>,
    commits: u32,
}

/// `Err(None)`: não há compositor de ring 3 (o runtime usa buffers próprios).
type SwapErr = Option<String>;

/// Cria `count` buffers compartilhados (leitura e escrita para o app) para a superfície `id` e
/// devolve um handle por buffer. O compositor recebe os mesmos objetos só para leitura.
pub(crate) fn swap_create(id: u32, count: u32) -> Result<Vec<u64>, SwapErr> {
    use crate::handle::{Object, READ, WRITE};
    let owner = sched::current();
    if !(1..=8).contains(&count) || id & sora_host_common::gfx::BORROWED_BIT != 0 {
        return Err(Some("swapchain inválido".into()));
    }
    with_current(|p| {
        require(p, Capability::Gfx).map_err(Some)?;
        let (w, h) = p.surfaces.frame(id).map(|f| (f.width, f.height)).ok_or_else(|| Some("superfície inválida".into()))?;
        if p.swaps.contains_key(&id) {
            return Err(Some("a superfície já tem swapchain".into()));
        }
        if !crate::compd::active() {
            return Err(None);
        }
        let len = w as usize * h as usize * 4;
        let mut objs = Vec::new();
        let mut handles = Vec::new();
        for _ in 0..count {
            let obj = Object::shared(len).map_err(|e| Some(alloc::format!("memória: {e:?}")))?;
            let hd = p.handles.insert(obj.clone(), READ | WRITE).map_err(|e| Some(alloc::format!("handle: {e:?}")))?;
            objs.push(obj);
            handles.push(hd);
        }
        if !crate::gui::swap_rebuffer(owner, id, objs.clone()) {
            for hd in handles {
                let _ = p.handles.close(hd);
            }
            return Err(None);
        }
        p.swaps.insert(id, MappedSwap { outstanding: alloc::vec![false; objs.len()], objs, len, last: None, commits: 0 });
        Ok(handles)
    })
    .unwrap_or_else(|| Err(Some("sem processo".into())))
}

/// Entrega o buffer `buffer` da superfície `id` ao compositor.
pub(crate) fn swap_commit(id: u32, buffer: u32) -> Result<(), String> {
    let owner = sched::current();
    with_current(|p| {
        require(p, Capability::Gfx)?;
        let m = p.swaps.get_mut(&id).ok_or("superfície sem swapchain compartilhado")?;
        if buffer as usize >= m.objs.len() {
            return Err("buffer inexistente".into());
        }
        if crate::gui::remote_mode() {
            crate::gui::swap_commit(owner, id, buffer).map_err(String::from)?;
            m.outstanding[buffer as usize] = true;
        } else {
            // O `compd` morreu e o kernel voltou a desenhar: copia o buffer para o motor e devolve
            // o buffer ao app já (`swap_poll`).
            let px = m.objs[buffer as usize].read(0, m.len).map_err(|e| alloc::format!("buffer: {e:?}"))?;
            crate::gui::present(owner, id, &px);
            m.outstanding[buffer as usize] = true;
        }
        m.last = Some(buffer as usize);
        m.commits += 1;
        Ok(())
    })
    .unwrap_or_else(|| Err("sem processo".into()))
}

/// Próximo buffer devolvido pelo compositor (+1; 0 = nenhum).
pub(crate) fn swap_poll(id: u32) -> u32 {
    let owner = sched::current();
    if with_current(|p| p.swaps.contains_key(&id)) != Some(true) {
        return 0;
    }
    if !crate::gui::remote_mode() {
        // Sem compositor de ring 3 ninguém devolve os buffers: libera o que ficou com ele e o que
        // foi copiado para o motor do kernel.
        let b = with_current(|p| {
            let m = p.swaps.get_mut(&id)?;
            let i = m.outstanding.iter().position(|o| *o)?;
            m.outstanding[i] = false;
            Some(i as u32 + 1)
        })
        .flatten();
        if let Some(b) = b {
            return b;
        }
    }
    let r = crate::gui::swap_poll(owner, id);
    if r != 0 {
        with_current(|p| {
            if let Some(m) = p.swaps.get_mut(&id) {
                m.outstanding[r as usize - 1] = false;
            }
        });
    }
    r
}

/// `surface.create` do processo atual: valida, registra e abre a janela.
pub(crate) fn gfx_create(title: &str, w: u32, h: u32) -> Result<u32, String> {
    let owner = sched::current();
    with_current(|p| {
        require(p, Capability::Gfx)?;
        let id = p.surfaces.create(title.into(), w, h)?;
        crate::gui::create(owner, id, &p.label, title, w, h);
        Ok(id)
    })
    .unwrap_or_else(|| Err("sem processo".into()))
}

/// `surface.present` do processo atual.
pub(crate) fn gfx_present(
    id: u32,
    pixels: Vec<u8>,
    damage: &[(u32, u32, u32, u32)],
) -> Result<(), String> {
    let owner = sched::current();
    with_current(|p| {
        require(p, Capability::Gfx)?;
        if p.swaps.contains_key(&id) {
            return Err("a superfície usa swapchain compartilhado: apresente por ele".into());
        }
        // Superfície emprestada: vale o direito `present`; a janela é do dono.
        if id & sora_host_common::gfx::BORROWED_BIT != 0 {
            let b = *p.borrowed.for_present(id)?;
            sora_host_common::gfx::check_frame(&b, pixels.len())?;
            crate::gui::present(b.owner as usize, b.id, &pixels);
            return Ok(());
        }
        p.surfaces.present(id, pixels, damage)?;
        if let Some(f) = p.surfaces.frame(id) {
            crate::gui::present(owner, id, &f.pixels);
        }
        Ok(())
    })
    .unwrap_or_else(|| Err("sem processo".into()))
}

/// `surface.resize` do processo atual: muda o tamanho da superfície e da janela. Superfície com
/// swapchain compartilhado ou emprestada não muda de tamanho.
pub(crate) fn gfx_resize(id: u32, w: u32, h: u32) -> Result<(), String> {
    let owner = sched::current();
    with_current(|p| {
        require(p, Capability::Gfx)?;
        if id & sora_host_common::gfx::BORROWED_BIT != 0 {
            return Err("superfície emprestada não muda de tamanho".into());
        }
        if p.swaps.contains_key(&id) {
            return Err("a superfície usa swapchain compartilhado: não muda de tamanho".into());
        }
        p.surfaces.resize(id, w, h)?;
        crate::gui::resize(owner, id, w, h);
        Ok(())
    })
    .unwrap_or_else(|| Err("sem processo".into()))
}

pub(crate) fn gfx_destroy(id: u32) {
    let owner = sched::current();
    let foreign = with_current(|p| {
        if require(p, Capability::Gfx).is_err() {
            return None;
        }
        if id & sora_host_common::gfx::BORROWED_BIT != 0 {
            // Com `destroy`, destrói a janela do dono; sem, só solta o id daqui.
            return p.borrowed.release(id).flatten();
        }
        p.surfaces.destroy(id);
        crate::gui::destroy(owner, id);
        None
    })
    .flatten();
    if let Some(b) = foreign {
        // Fora do lock do processo atual: o dono é outra entrada de `PROCS`.
        if let Some(Some(o)) = PROCS.lock().get_mut(b.owner as usize) {
            o.surfaces.destroy(b.id);
        }
        crate::gui::destroy(b.owner as usize, b.id);
    }
}

/// O processo `owner` vai ser liberado: as superfícies dele que outros tinham emprestadas somem.
pub(crate) fn revoke_surfaces_of(owner: usize) {
    for p in PROCS.lock().iter_mut().flatten() {
        p.borrowed.revoke_owner(owner as u64);
    }
}

fn ipc_gfx_require() -> Result<u64, String> {
    with_current(|p| require(p, Capability::Gfx)).unwrap_or_else(|| Err("sem processo".into()))?;
    ipc_require()
}

/// `ipc.send-surface`: o dono passa uma superfície sua (todos os direitos); quem a recebeu só
/// passa adiante com `transfer`. Os direitos só diminuem.
pub(crate) fn ipc_send_surface(end: u32, id: u32, mask: u32) -> Result<(), String> {
    use sora_host_common::gfx::{Borrowed, SURFACE_ALL, narrow};
    let pid = ipc_gfx_require()?;
    let grant = with_current(|p| {
        if id & sora_host_common::gfx::BORROWED_BIT != 0 {
            p.borrowed.export(id, mask)
        } else {
            let f = p
                .surfaces
                .frame(id)
                .ok_or_else(|| alloc::format!("superfície inválida: {id}"))?;
            let own = Borrowed {
                owner: pid,
                id,
                width: f.width,
                height: f.height,
                rights: SURFACE_ALL,
            };
            narrow(own, mask, false)
        }
    })
    .unwrap_or_else(|| Err("sem processo".into()))?;
    without_interrupts(|| IPC.lock().send_surface(pid, end, grant))
}

/// `ipc.recv-surface`: espera até o prazo; devolve o id local da superfície emprestada.
pub(crate) fn ipc_recv_surface(end: u32, timeout_ms: u32) -> Result<Option<u32>, String> {
    let pid = ipc_gfx_require()?;
    let deadline = crate::arch::apic::ticks() + ms_to_ticks(timeout_ms);
    loop {
        match without_interrupts(|| IPC.lock().try_recv_surface(pid, end))? {
            Some(b) => {
                return with_current(|p| p.borrowed.insert(b).map(Some))
                    .unwrap_or_else(|| Err("sem processo".into()));
            }
            None if crate::arch::apic::ticks() < deadline => sched::sleep_ticks(1),
            None => return Ok(None),
        }
    }
}

/// `input.poll` do processo atual.
pub(crate) fn input_poll() -> Result<Option<InputEvent>, String> {
    with_current(|p| {
        require(p, Capability::Input)?;
        Ok(p.events.pop_front())
    })
    .unwrap_or_else(|| Err("sem processo".into()))
}

/// `input.wait` do processo atual: dorme até um evento ou o prazo.
pub(crate) fn input_wait(timeout_ms: u32) -> Result<Option<InputEvent>, String> {
    let ms_per_tick = 1000 / crate::arch::apic::HZ;
    let deadline = crate::arch::apic::ticks() + (timeout_ms as u64).div_ceil(ms_per_tick);
    loop {
        if let Some(ev) = input_poll()? {
            return Ok(Some(ev));
        }
        if crate::arch::apic::ticks() >= deadline {
            return Ok(None);
        }
        sched::sleep_ticks(1);
    }
}

/// Executa `f` sobre o processo dono do terminal do processo atual.
fn with_term<T>(f: impl FnOnce(TaskId, &mut Proc) -> T) -> Option<T> {
    let id = sched::current();
    let mut procs = PROCS.lock();
    let owner = procs.get(id)?.as_ref()?.term_owner;
    procs.get_mut(owner)?.as_mut().map(|p| f(owner, p))
}

/// `term.write` do processo atual: guarda e desenha na janela de terminal
/// (a do processo que o iniciou, se for filho de `proc.run`).
pub(crate) fn term_write(text: &str) -> Result<(), String> {
    with_current(|p| require(p, Capability::Term)).unwrap_or_else(|| Err("sem processo".into()))?;
    with_term(|owner, p| {
        let room = MAX_TERM_OUTPUT.saturating_sub(p.term_output.len());
        let mut cut = room.min(text.len());
        while !text.is_char_boundary(cut) {
            cut -= 1;
        }
        p.term_output.push_str(&text[..cut]);
        crate::gui::term_write(owner, &p.label, text);
    })
    .ok_or_else(|| String::from("terminal não existe mais"))
}

/// `term.read-line` do processo atual. Bloqueia (dormindo) até haver uma
/// linha; `Ok(None)` = fim da entrada. No teclado, consome as teclas da fila
/// do dono do terminal, com eco e Backspace.
pub(crate) fn term_read_line() -> Result<Option<String>, String> {
    with_current(|p| require(p, Capability::Term)).unwrap_or_else(|| Err("sem processo".into()))?;
    loop {
        let step = with_term(|owner, p| -> Option<Option<String>> {
            if p.scripted() {
                return Some(p.term_input.as_mut().and_then(VecDeque::pop_front));
            }
            // Garante a janela (para receber o foco e o teclado).
            if p.term_output.is_empty() {
                crate::gui::term_write(owner, &p.label, "");
            }
            while let Some(k) = p.keys_in.pop_front() {
                let mut buf = [0u8; 4];
                let echo: &str = match k.code {
                    KeyCode::Enter => {
                        crate::gui::term_write(owner, &p.label, "\n");
                        return Some(Some(core::mem::take(&mut p.term_line)));
                    }
                    KeyCode::Backspace if p.term_line.pop().is_some() => "\u{8}",
                    KeyCode::Char if !k.ctrl && p.term_line.len() < MAX_TERM_LINE => {
                        p.term_line.push(k.ch);
                        k.ch.encode_utf8(&mut buf)
                    }
                    _ => continue,
                };
                crate::gui::term_write(owner, &p.label, echo);
            }
            None
        })
        .ok_or_else(|| String::from("terminal não existe mais"))?;
        match step {
            Some(r) => return Ok(r),
            None => sched::sleep_ticks(1),
        }
    }
}

/// `term.read-key` do processo atual: próxima tecla da fila do dono do
/// terminal, sem eco (bloqueia dormindo); `Ok(None)` = fim da entrada.
pub(crate) fn term_read_key() -> Result<Option<Key>, String> {
    with_current(|p| require(p, Capability::Term)).unwrap_or_else(|| Err("sem processo".into()))?;
    loop {
        let step = with_term(|owner, p| -> Option<Option<Key>> {
            if p.scripted() {
                return Some(p.script_keys.as_mut().and_then(VecDeque::pop_front));
            }
            if p.term_output.is_empty() {
                crate::gui::term_write(owner, &p.label, "");
            }
            p.keys_in.pop_front().map(Some)
        })
        .ok_or_else(|| String::from("terminal não existe mais"))?;
        match step {
            Some(r) => return Ok(r),
            None => sched::sleep_ticks(1),
        }
    }
}

/// Tecla do teclado para o terminal do processo `id` (a janela em foco).
pub fn term_key(id: TaskId, key: Key) {
    without_interrupts(|| {
        let mut procs = PROCS.lock();
        if let Some(p) = procs.get_mut(id).and_then(Option::as_mut)
            && p.caps.contains(&Capability::Term)
            && !p.scripted()
            && p.keys_in.len() < MAX_KEYS
        {
            p.keys_in.push_back(key);
        }
    });
}

/// `proc.run` do processo atual: executa `/sys/apps/<name>` até o fim, no
/// mesmo terminal (bloqueia dormindo). Mensagens de `host_common::proc`.
pub(crate) fn proc_run(name: &str, args: Vec<String>) -> Result<(), String> {
    use sora_host_common::proc::{MAX_DEPTH, not_found, too_deep, valid_name};
    let (owner, depth) =
        with_current(|p| require(p, Capability::Proc).map(|()| (p.term_owner, p.depth)))
            .unwrap_or_else(|| Err("sem processo".into()))?;
    if depth + 1 >= MAX_DEPTH {
        return Err(too_deep());
    }
    if !valid_name(name) {
        return Err(not_found(name));
    }
    let (manifest, wasm) =
        crate::apps::load(&crate::apps::app_dir(name)).map_err(|_| not_found(name))?;
    let opts = crate::apps::Opts {
        args,
        term_owner: Some(owner),
        depth: depth + 1,
        cwd: with_current(|p| p.cwd.clone()).unwrap_or_default(),
        ..crate::apps::Opts::default()
    };
    let job = crate::apps::spawn_opts(manifest, wasm, sora_appvm::DEFAULT_FUEL, opts)
        .map_err(String::from)?;
    // Sem prazo: o filho pode ser interativo (o pai está esperando por ele).
    let done = crate::apps::wait(job, 1 << 40).ok_or_else(|| String::from("o app sumiu"))?;
    sora_appvm::proc_result(&done.result, name)
}

/// `proc.list-apps`: nomes em `/sys/apps` e `/data/apps` (pacotes, I4b), um por linha, na resposta pendente.
pub(crate) fn proc_list() -> Result<usize, String> {
    use sora_host_common::proc::valid_name;
    with_current(|p| require(p, Capability::Proc)).unwrap_or_else(|| Err("sem processo".into()))?;
    let mut names: Vec<String> = crate::fs::vfs::list("/sys/apps")
        .map_err(|e| alloc::format!("{e:?}"))?
        .into_iter()
        .chain(crate::fs::vfs::list(crate::apps::PKG_APPS).unwrap_or_default())
        .filter(|e| e.is_dir && valid_name(&e.name))
        .map(|e| e.name)
        .collect();
    names.sort();
    names.dedup();
    let reply = names.join("\n").into_bytes();
    let n = reply.len();
    with_current(|p| p.reply = reply);
    Ok(n)
}

/// `storage.disks`: lista codificada na resposta pendente.
pub(crate) fn storage_disks() -> Result<usize, String> {
    with_current(|p| require(p, Capability::Storage))
        .unwrap_or_else(|| Err("sem processo".into()))?;
    let reply = sora_host_common::storage::encode_disks(&crate::storage::disks());
    let n = reply.len();
    with_current(|p| p.reply = reply);
    Ok(n)
}

/// `storage.read` (roda sem `PROCS`: o disco dorme); setores na resposta pendente.
pub(crate) fn storage_read(disk: u32, lba: u64, count: u32) -> Result<usize, String> {
    with_current(|p| require(p, Capability::Storage))
        .unwrap_or_else(|| Err("sem processo".into()))?;
    let reply = crate::storage::read(disk, lba, count)?;
    let n = reply.len();
    with_current(|p| p.reply = reply);
    Ok(n)
}

/// `storage.write` (I5c; roda sem `PROCS`: o disco dorme). Exige `storage` e `disk-write`.
pub(crate) fn storage_write(disk: u32, lba: u64, data: &[u8]) -> Result<(), String> {
    with_current(|p| require(p, Capability::Storage).and_then(|()| require(p, Capability::DiskWrite)))
        .unwrap_or_else(|| Err("sem processo".into()))?;
    crate::storage::write(disk, lba, data)
}

/// `update.status` (C9b): estado do boot na resposta pendente.
pub(crate) fn update_status() -> Result<usize, String> {
    with_current(|p| require(p, Capability::Update))
        .unwrap_or_else(|| Err("sem processo".into()))?;
    let reply = sora_host_common::update::encode_status(&crate::update::status()?);
    let n = reply.len();
    with_current(|p| p.reply = reply);
    Ok(n)
}

/// `update.install` (roda sem `PROCS`: o download e o disco dormem).
pub(crate) fn update_install(url: &str) -> Result<usize, String> {
    with_current(|p| require(p, Capability::Update))
        .unwrap_or_else(|| Err("sem processo".into()))?;
    let reply = sora_host_common::update::encode_installed(&crate::update::install_url(url)?);
    let n = reply.len();
    with_current(|p| p.reply = reply);
    Ok(n)
}

/// `sora:app/net` (U4b): executa um pedido codificado (`host_common::net::wire`) e deixa a
/// resposta pendente. Exige a capability `net`; bloqueia (sem locks) até o prazo do pedido.
pub(crate) fn net_call(req: &[u8]) -> Result<usize, String> {
    with_current(|p| require(p, Capability::Net)).unwrap_or_else(|| Err("sem processo".into()))?;
    let reply = crate::net::sock::serve(sched::current(), req)?;
    let n = reply.len();
    with_current(|p| p.reply = reply);
    Ok(n)
}

/// Operações de `sora:app/fs` (números da syscall `fs`).
pub mod fs_op {
    pub const READ: u64 = 0;
    pub const WRITE: u64 = 1;
    pub const LIST: u64 = 2;
    pub const MKDIR: u64 = 3;
    pub const REMOVE: u64 = 4;
    /// `path` = origem; `data` = destino (UTF-8).
    pub const RENAME: u64 = 5;
}

/// `sora:app/fs` do processo atual. A operação roda **sem** `PROCS` (o
/// disco pode dormir); a resposta fica em `reply`. Devolve seu tamanho.
pub(crate) fn fs_call(op: u64, path: &str, data: &[u8]) -> Result<usize, String> {
    use sora_host_common::fs::{Fs, encode_list};
    with_current(|p| require(p, Capability::Fs)).unwrap_or_else(|| Err("sem processo".into()))?;
    let mut home = crate::fs::home::HomeFs;
    let reply = match op {
        fs_op::READ => home.read(path),
        fs_op::WRITE => home.write(path, data).map(|()| Vec::new()),
        fs_op::LIST => home.list(path).map(|e| encode_list(&e)),
        fs_op::MKDIR => home.mkdir(path).map(|()| Vec::new()),
        fs_op::REMOVE => home.remove(path).map(|()| Vec::new()),
        fs_op::RENAME => match core::str::from_utf8(data) {
            Ok(to) => home.rename(path, to).map(|()| Vec::new()),
            Err(_) => Err(sora_host_common::fs::FsError::InvalidPath("destino inválido".into())),
        },
        _ => return Err("operação de arquivo desconhecida".into()),
    }
    .map_err(|e| alloc::string::ToString::to_string(&e))?;
    let n = reply.len();
    with_current(|p| p.reply = reply);
    Ok(n)
}

/// Tira a resposta pendente de `fs_call`.
/// Deixa `reply` como a resposta pendente da syscall em curso.
pub(crate) fn set_reply(reply: Vec<u8>) {
    with_current(|p| p.reply = reply);
}

pub(crate) fn take_reply() -> Vec<u8> {
    with_current(|p| core::mem::take(&mut p.reply)).unwrap_or_default()
}

/// Entrega um evento a um processo (se ele tiver a capability `input`).
pub fn push_event(id: TaskId, ev: InputEvent) -> bool {
    without_interrupts(|| {
        let mut procs = PROCS.lock();
        match procs.get_mut(id).and_then(Option::as_mut) {
            Some(p) if p.caps.contains(&Capability::Input) && p.events.len() < MAX_EVENTS => {
                p.events.push_back(ev);
                true
            }
            _ => false,
        }
    })
}

/// Mapeia mais `bytes` (em páginas) no fim do heap do processo atual, no
/// espaço de endereçamento **ativo**. Retorna o início da região nova.
pub(crate) fn grow_heap(bytes: u64) -> Result<u64, &'static str> {
    let pages = bytes.div_ceil(4096).max(1);
    let start = with_current(|p| p.heap_end).ok_or("sem processo")?;
    let end = start + pages * 4096;
    if end > USER_HEAP_START + USER_HEAP_MAX {
        return Err("limite de heap do processo");
    }
    let (cr3, _) = x86_64::registers::control::Cr3::read();
    let p4 = mm::phys_to_virt(cr3.start_address().as_u64()).as_mut_ptr::<PageTable>();
    // SAFETY: P4 do processo atual (ativa); só a entrada de usuário, exclusiva
    // dele, é alterada. Toda a memória física está em `phys_to_virt(0)`.
    let mut mapper = unsafe { OffsetPageTable::new(&mut *p4, mm::phys_to_virt(0)) };
    let flags =
        PageTableFlags::PRESENT | PageTableFlags::WRITABLE | PageTableFlags::USER_ACCESSIBLE;
    let leaf = flags | PageTableFlags::NO_EXECUTE;
    for i in 0..pages {
        let frame = alloc_frame()?;
        let page = Page::<Size4KiB>::containing_address(VirtAddr::new(start + i * 4096));
        // SAFETY: página nova na região de heap do processo; frame exclusivo.
        unsafe {
            mapper
                .map_to_with_table_flags(page, frame, leaf, flags, &mut CountingFrames)
                .map_err(|_| "falha ao mapear heap")?
                .flush();
        }
        with_current(|p| p.heap_end += 4096);
    }
    Ok(start)
}

/// Prot de `mem_map`/`mem_protect`: bits de leitura, escrita e execução. W^X: `W` e `X` juntos são recusados.
pub const PROT_R: u64 = 1;
pub const PROT_W: u64 = 2;
pub const PROT_X: u64 = 4;

/// Bit de PTE (disponível ao sistema) que marca página de memória compartilhada: o frame não
/// pertence ao processo e não é liberado ao desmapear nem ao encerrá-lo.
const SHARED_PTE: PageTableFlags = PageTableFlags::BIT_9;

fn map_flags(prot: u64) -> Result<(PageTableFlags, PageTableFlags), &'static str> {
    if prot & !(PROT_R | PROT_W | PROT_X) != 0 {
        return Err("prot inválido");
    }
    if prot & PROT_W != 0 && prot & PROT_X != 0 {
        return Err("W^X: página gravável e executável");
    }
    let table = PageTableFlags::PRESENT | PageTableFlags::WRITABLE | PageTableFlags::USER_ACCESSIBLE;
    // Sem leitura nem escrita nem execução (PROT_NONE): fica somente leitura e sem execução
    // (a página continua mapeada; o que importa é que não dá para escrever nem executar).
    let mut leaf = PageTableFlags::PRESENT | PageTableFlags::USER_ACCESSIBLE;
    if prot & PROT_W != 0 {
        leaf |= PageTableFlags::WRITABLE;
    }
    if prot & PROT_X == 0 {
        leaf |= PageTableFlags::NO_EXECUTE;
    }
    Ok((table, leaf))
}

fn current_mapper() -> OffsetPageTable<'static> {
    let (cr3, _) = x86_64::registers::control::Cr3::read();
    let p4 = mm::phys_to_virt(cr3.start_address().as_u64()).as_mut_ptr::<PageTable>();
    // SAFETY: P4 do processo atual (ativa); só a entrada de usuário, exclusiva dele, é alterada.
    unsafe { OffsetPageTable::new(&mut *p4, mm::phys_to_virt(0)) }
}

/// `mem_map`: reserva `bytes` (em páginas) na região de `mem_map` do processo atual e devolve o
/// início. Com `prot == 0` só reserva endereços (reserva barata: o wasmtime reserva a memória
/// linear inteira e libera por `mem_protect` à medida que ela cresce); com `prot != 0` já entrega
/// páginas zeradas com essa proteção.
pub(crate) fn mem_map(bytes: u64, prot: u64) -> Result<u64, &'static str> {
    let pages = bytes.div_ceil(4096).max(1);
    let start = with_current(|p| p.map_end).ok_or("sem processo")?;
    let end = pages
        .checked_mul(4096)
        .and_then(|n| start.checked_add(n))
        .ok_or("tamanho inválido")?;
    if end > USER_MAP_START + USER_MAP_MAX {
        return Err("limite da região mem_map");
    }
    let (table, leaf) = map_flags(prot)?;
    // A reserva vale antes de mapear: se faltar memória no meio, as páginas já mapeadas ficam
    // dentro da região do processo e são devolvidas com o resto no fim dele.
    with_current(|p| p.map_end = end);
    if prot != 0 {
        let mut mapper = current_mapper();
        for i in 0..pages {
            let frame = alloc_frame()?;
            let page = Page::<Size4KiB>::containing_address(VirtAddr::new(start + i * 4096));
            // SAFETY: página nova na região de `mem_map` do processo; frame exclusivo.
            unsafe {
                mapper
                    .map_to_with_table_flags(page, frame, leaf, table, &mut CountingFrames)
                    .map_err(|_| "falha ao mapear")?
                    .flush();
            }
        }
    }
    Ok(start)
}

/// Confere que `addr..addr+len` está alinhado e dentro do que `mem_map` já entregou.
fn map_range(addr: u64, len: u64) -> Result<(Page<Size4KiB>, u64), &'static str> {
    if addr % 4096 != 0 || len == 0 {
        return Err("endereço/tamanho não alinhado");
    }
    let pages = len.div_ceil(4096);
    let end = pages
        .checked_mul(4096)
        .and_then(|n| addr.checked_add(n))
        .ok_or("tamanho inválido")?;
    let map_end = with_current(|p| p.map_end).ok_or("sem processo")?;
    if addr < USER_MAP_START || end > map_end {
        return Err("fora da região mem_map");
    }
    let shared = with_current(|p| {
        p.shared_maps
            .iter()
            .any(|&(s, n, _)| addr < s + n * 4096 && s < end)
    });
    if shared == Some(true) {
        return Err("região de memória compartilhada (use handle_unmap)");
    }
    if with_current(|p| p.fb_range.is_some_and(|(s, e)| addr < e && s < end)) == Some(true) {
        return Err("região do framebuffer");
    }
    Ok((Page::containing_address(VirtAddr::new(addr)), pages))
}

/// `mem_protect`: troca as permissões de páginas de `mem_map` (nunca W e X juntos). Páginas só
/// reservadas ganham um frame zerado quando recebem alguma permissão; `prot == 0` numa página
/// já mapeada a deixa somente leitura e sem execução.
pub(crate) fn mem_protect(addr: u64, len: u64, prot: u64) -> Result<(), &'static str> {
    let (table, leaf) = map_flags(prot)?;
    let (first, pages) = map_range(addr, len)?;
    let mut mapper = current_mapper();
    for page in Page::range(first, first + pages) {
        match mapper.translate_page(page) {
            Ok(_) => {
                // SAFETY: só muda as permissões de páginas de usuário que o próprio processo mapeou.
                unsafe {
                    mapper
                        .update_flags(page, leaf)
                        .map_err(|_| "página não mapeada")?
                        .flush();
                }
            }
            Err(_) if prot != 0 => {
                let frame = alloc_frame()?;
                // SAFETY: página da região de `mem_map` ainda sem frame; frame exclusivo.
                unsafe {
                    mapper
                        .map_to_with_table_flags(page, frame, leaf, table, &mut CountingFrames)
                        .map_err(|_| "falha ao mapear")?
                        .flush();
                }
            }
            Err(_) => {}
        }
    }
    mm::paging::bump_tlb_gen();
    Ok(())
}

/// `mem_unmap`: desmapeia páginas de `mem_map` e devolve os frames.
pub(crate) fn mem_unmap(addr: u64, len: u64) -> Result<(), &'static str> {
    let (first, pages) = map_range(addr, len)?;
    let mut mapper = current_mapper();
    for page in Page::range(first, first + pages) {
        if let Ok((frame, flush)) = mapper.unmap(page) {
            flush.flush();
            free_frame(frame.start_address().as_u64());
        }
    }
    mm::paging::bump_tlb_gen();
    Ok(())
}

/// `handle_map`: mapeia o objeto `Shared` de `h` no processo atual (somente leitura ou leitura e
/// escrita, conforme `prot` e os direitos do handle) e devolve o endereço. Os frames são do objeto.
pub(crate) fn handle_map(h: u64, prot: u64) -> Result<u64, crate::handle::Error> {
    use crate::handle::{Error, Object, READ, WRITE};
    if prot & !(PROT_R | PROT_W) != 0 || prot == 0 {
        return Err(Error::Invalid);
    }
    let need = if prot & PROT_W != 0 { READ | WRITE } else { READ };
    let (obj, _) = with_handles_get(h, need)?;
    let Object::Shared(mem) = &*obj else {
        return Err(Error::Invalid);
    };
    let pages = mem.pages() as u64;
    let start = with_current(|p| p.map_end).ok_or(Error::BadHandle)?;
    let end = pages
        .checked_mul(4096)
        .and_then(|n| start.checked_add(n))
        .ok_or(Error::Invalid)?;
    if end > USER_MAP_START + USER_MAP_MAX {
        return Err(Error::Full);
    }
    with_current(|p| p.map_end = end);
    let table =
        PageTableFlags::PRESENT | PageTableFlags::WRITABLE | PageTableFlags::USER_ACCESSIBLE;
    let mut leaf = PageTableFlags::PRESENT
        | PageTableFlags::USER_ACCESSIBLE
        | PageTableFlags::NO_EXECUTE
        | SHARED_PTE;
    if prot & PROT_W != 0 {
        leaf |= PageTableFlags::WRITABLE;
    }
    let mut mapper = current_mapper();
    for (i, &frame) in mem.frames().iter().enumerate() {
        let page = Page::<Size4KiB>::containing_address(VirtAddr::new(start + i as u64 * 4096));
        let frame = PhysFrame::containing_address(PhysAddr::new(frame));
        // SAFETY: página nova na região de `mem_map` do processo; o frame é do objeto `Shared`
        // (que fica vivo, pelo `Arc` guardado abaixo) e a PTE leva `SHARED_PTE`, então nunca é
        // liberado por este processo.
        let r = unsafe { mapper.map_to_with_table_flags(page, frame, leaf, table, &mut CountingFrames) };
        match r {
            Ok(f) => f.flush(),
            Err(_) => {
                unmap_shared(start, i as u64);
                return Err(Error::Full);
            }
        }
    }
    with_current(|p| p.shared_maps.push((start, pages, obj.clone())));
    Ok(start)
}

/// Desmapeia `pages` páginas a partir de `start` sem devolver os frames.
fn unmap_shared(start: u64, pages: u64) {
    let mut mapper = current_mapper();
    for i in 0..pages {
        let page = Page::<Size4KiB>::containing_address(VirtAddr::new(start + i * 4096));
        if let Ok((_, flush)) = mapper.unmap(page) {
            flush.flush();
        }
    }
    mm::paging::bump_tlb_gen();
}

/// `handle_unmap`: desfaz um `handle_map` (o endereço devolvido por ele).
pub(crate) fn handle_unmap(addr: u64) -> Result<(), crate::handle::Error> {
    let entry = with_current(|p| {
        let i = p.shared_maps.iter().position(|m| m.0 == addr)?;
        Some(p.shared_maps.remove(i))
    })
    .flatten()
    .ok_or(crate::handle::Error::Invalid)?;
    unmap_shared(entry.0, entry.1);
    Ok(()) // o `Arc` cai aqui; se era o último, os frames voltam ao sistema
}

fn with_handles_get(
    h: u64,
    need: u32,
) -> Result<(alloc::sync::Arc<crate::handle::Object>, u32), crate::handle::Error> {
    with_handles(|t| t.get(h, need))
}

/// Põe `obj` na tabela de handles de outro processo (testes e o futuro compositor).
pub(crate) fn insert_handle(
    id: TaskId,
    obj: alloc::sync::Arc<crate::handle::Object>,
    rights: u32,
) -> Result<u64, crate::handle::Error> {
    match PROCS.lock().get_mut(id) {
        Some(Some(p)) => p.handles.insert(obj, rights),
        _ => Err(crate::handle::Error::BadHandle),
    }
}

/// `fb_map`: mapeia o framebuffer (leitura e escrita) no processo de exibição. Devolve o endereço
/// e `[largura, altura, bytes por linha, bytes por pixel, formato]` (formato: 0 RGB, 1 BGR, 2 outro).
pub(crate) fn fb_map() -> Result<(u64, [u32; 5]), &'static str> {
    use bootloader_api::info::PixelFormat;
    if with_current(|p| p.display) != Some(true) {
        return Err("sem permissão de exibição");
    }
    if with_current(|p| p.fb_range.is_some()) == Some(true) {
        return Err("framebuffer já mapeado");
    }
    let (virt, len, info) = crate::drivers::fb::raw().ok_or("sem framebuffer")?;
    let pages = (len as u64).div_ceil(4096);
    let start = with_current(|p| p.map_end).ok_or("sem processo")?;
    let end = start + pages * 4096;
    if end > USER_MAP_START + USER_MAP_MAX {
        return Err("limite da região mem_map");
    }
    with_current(|p| {
        p.map_end = end;
        p.fb_range = Some((start, end));
    });
    let table =
        PageTableFlags::PRESENT | PageTableFlags::WRITABLE | PageTableFlags::USER_ACCESSIBLE;
    let leaf = table | PageTableFlags::NO_EXECUTE | PageTableFlags::WRITE_THROUGH | SHARED_PTE;
    let mut mapper = current_mapper();
    for i in 0..pages {
        let phys = mm::paging::translate(VirtAddr::new(virt + i * 4096)).ok_or("framebuffer sem mapeamento")?;
        let page = Page::<Size4KiB>::containing_address(VirtAddr::new(start + i * 4096));
        let frame = PhysFrame::containing_address(PhysAddr::new(phys));
        // SAFETY: página nova na região de `mem_map` do processo; o frame é do framebuffer (não é
        // da memória do sistema) e a PTE leva `SHARED_PTE`, então nunca é liberado.
        unsafe {
            mapper
                .map_to_with_table_flags(page, frame, leaf, table, &mut CountingFrames)
                .map_err(|_| "falha ao mapear o framebuffer")?
                .flush();
        }
    }
    let format = match info.pixel_format {
        PixelFormat::Rgb => 0,
        PixelFormat::Bgr => 1,
        _ => 2,
    };
    Ok((
        start,
        [
            info.width as u32,
            info.height as u32,
            (info.stride * info.bytes_per_pixel) as u32,
            info.bytes_per_pixel as u32,
            format,
        ],
    ))
}

/// O processo atual é de exibição?
pub(crate) fn is_display() -> bool {
    with_current(|p| p.display) == Some(true)
}

/// "Processo" do próprio kernel no hub de IPC (as pontas de canal que ele segura).
pub const KERNEL_PID: u64 = u64::MAX - 1;

/// Inicia o compositor de ring 3 (`elf`) como processo de exibição, com uma ponta de canal herdada;
/// devolve o processo e a ponta do kernel.
pub fn spawn_display(name: &'static str, elf: &[u8]) -> Result<(TaskId, u32), &'static str> {
    let image = elf::load(elf, 1024 * 1024)?;
    let (kernel_end, child_end) = without_interrupts(|| IPC.lock().channel(KERNEL_PID))
        .map_err(|_| "sem canal para o compositor")?;
    let moved = without_interrupts(|| IPC.lock().detach(KERNEL_PID, &[child_end]))
        .map_err(|_| "sem canal para o compositor")?;
    let opts = Spawn {
        caps: alloc::vec![Capability::Input, Capability::Ipc],
        label: name.into(),
        paused: true,
        display: true,
        ..Spawn::default()
    };
    let id = match spawn_image(name, &image, opts) {
        Ok(id) => id,
        Err(e) => {
            without_interrupts(|| {
                IPC.lock().discard(moved);
                IPC.lock().close(KERNEL_PID, kernel_end);
            });
            return Err(e);
        }
    };
    without_interrupts(|| IPC.lock().add_process(id as u64, moved));
    start(id);
    Ok((id, kernel_end))
}

/// O kernel manda uma mensagem de dados pela sua ponta.
pub fn kernel_send(end: u32, msg: &[u8]) -> Result<(), String> {
    without_interrupts(|| IPC.lock().send(KERNEL_PID, end, msg))
}

/// O kernel manda um objeto (com `rights`) pela sua ponta.
pub fn kernel_send_object(
    end: u32,
    obj: alloc::sync::Arc<crate::handle::Object>,
    rights: u32,
) -> Result<(), String> {
    let object: sora_host_common::ipc::Object = obj;
    without_interrupts(|| IPC.lock().send_object(KERNEL_PID, end, object, rights))
}

/// O kernel lê (sem esperar) uma mensagem de dados da sua ponta. `Err` = canal fechado.
pub fn kernel_recv(end: u32) -> Result<Option<Vec<u8>>, String> {
    without_interrupts(|| IPC.lock().try_recv(KERNEL_PID, end))
}

/// Fecha a ponta do kernel.
pub fn kernel_close(end: u32) {
    without_interrupts(|| IPC.lock().close(KERNEL_PID, end));
}

/// O processo `id` existe e ainda não terminou?
pub fn alive(id: TaskId) -> bool {
    without_interrupts(|| {
        matches!(PROCS.lock().get(id), Some(Some(p)) if p.exit == Exit::Running)
    })
}

/// `ipc.send-object`: passa o objeto de `handle` com direitos `handle & mask` (exige `TRANSFER`;
/// `TRANSFER` só segue se estiver em `mask`).
pub(crate) fn ipc_send_object(end: u32, handle: u64, mask: u32) -> Result<(), String> {
    let pid = ipc_require()?;
    let (obj, rights) = with_handles(|t| t.get(handle, crate::handle::TRANSFER))
        .map_err(|e| alloc::format!("handle: {e:?}"))?;
    let object: sora_host_common::ipc::Object = obj;
    without_interrupts(|| {
        IPC.lock()
            .send_object(pid, end, object, rights & mask & crate::handle::ALL)
    })
}

/// `ipc.recv-object`: espera até o prazo; devolve o handle novo, com os direitos que vieram.
pub(crate) fn ipc_recv_object(end: u32, timeout_ms: u32) -> Result<Option<u64>, String> {
    let pid = ipc_require()?;
    let deadline = crate::arch::apic::ticks() + ms_to_ticks(timeout_ms);
    loop {
        match without_interrupts(|| IPC.lock().try_recv_object(pid, end))? {
            Some((any, rights)) => {
                let obj = any
                    .downcast::<crate::handle::Object>()
                    .map_err(|_| String::from("objeto de outro tipo"))?;
                return with_handles(|t| t.insert(obj, rights))
                    .map(Some)
                    .map_err(|e| alloc::format!("handle: {e:?}"));
            }
            None if crate::arch::apic::ticks() < deadline => sched::sleep_ticks(1),
            None => return Ok(None),
        }
    }
}

pub fn live_frames() -> usize {
    LIVE_FRAMES.load(Ordering::Relaxed)
}

pub fn live_spaces() -> usize {
    LIVE_SPACES.load(Ordering::Relaxed)
}

// --- `proc.spawn`/`wait` e `sora:app/ipc` (A4a) ---------------------------------

/// Filhos de `spawn` não esperados, por processo.
const MAX_CHILDREN: usize = 16;

fn ms_to_ticks(ms: u32) -> u64 {
    (ms as u64).div_ceil(10)
}

/// `proc.spawn`: inicia `/sys/apps/<name>` sem esperar, com as pontas `ends`
/// passadas ao filho. O filho nasce parado e só começa depois que as pontas
/// já são dele (com várias CPUs, a syscall não é atômica).
pub(crate) fn proc_spawn(
    name: &str,
    args: Vec<String>,
    ends: &[u32],
    stdio: u8,
) -> Result<u32, String> {
    use sora_host_common::proc::{MAX_ARGS, not_found, valid_name};
    let id = sched::current();
    let (depth, children, cwd) = with_current(|p| {
        require(p, Capability::Proc)?;
        if !ends.is_empty() {
            require(p, Capability::Ipc)?;
        }
        Ok::<_, String>((p.depth, p.children.len(), p.cwd.clone()))
    })
    .unwrap_or_else(|| Err("sem processo".into()))?;
    if args.len() > MAX_ARGS {
        return Err(alloc::format!("argumentos demais (máximo {MAX_ARGS})"));
    }
    if children >= MAX_CHILDREN {
        return Err(alloc::format!(
            "filhos demais (máximo {MAX_CHILDREN}); use wait"
        ));
    }
    if !valid_name(name) {
        return Err(not_found(name));
    }
    let (manifest, wasm) =
        crate::apps::load(&crate::apps::app_dir(name)).map_err(|_| not_found(name))?;
    let moved = without_interrupts(|| IPC.lock().detach(id as u64, ends))?;
    let opts = crate::apps::Opts {
        args,
        depth,
        paused: true,
        cwd,
        ..crate::apps::Opts::default()
    };
    let job = match crate::apps::spawn_opts(manifest, wasm, sora_appvm::DEFAULT_FUEL, opts) {
        Ok(job) => job,
        Err(e) => {
            without_interrupts(|| IPC.lock().discard(moved));
            return Err(e.into());
        }
    };
    if let Some(task) = crate::apps::task_of(job) {
        without_interrupts(|| IPC.lock().add_process_io(task as u64, moved, stdio));
        start(task);
    }
    with_current(|p| p.children.push(job));
    Ok(job as u32)
}

/// Diretório de trabalho do processo atual, informado pelo runtime (`fs.chdir`).
pub(crate) fn set_cwd(cwd: String) {
    with_current(|p| p.cwd = cwd);
}

/// `proc.wait`: `Ok(None)` = ainda rodando.
pub(crate) fn proc_wait(job: u32, timeout_ms: u32) -> Result<Option<Result<(), String>>, String> {
    let mine = with_current(|p| {
        require(p, Capability::Proc)?;
        Ok::<_, String>(p.children.contains(&(job as usize)))
    })
    .unwrap_or_else(|| Err("sem processo".into()))?;
    if !mine {
        return Ok(Some(Err(sora_host_common::ipc::no_child(job))));
    }
    // Pelo menos um tique (o `wait` dos apps confere antes de cada espera).
    let Some(done) = crate::apps::wait(job as usize, ms_to_ticks(timeout_ms).max(1)) else {
        return Ok(None);
    };
    with_current(|p| p.children.retain(|&c| c != job as usize));
    Ok(Some(sora_appvm::proc_result(&done.result, &done.name)))
}

/// `proc.kill` (I0): encerra um filho do processo atual, pelo mesmo identificador de `proc_wait`.
pub(crate) fn proc_kill(job: u32) -> Result<(), String> {
    use sora_host_common::proc::no_process;
    let mine = with_current(|p| {
        require(p, Capability::Proc)?;
        Ok::<_, String>(p.children.contains(&(job as usize)))
    })
    .unwrap_or_else(|| Err("sem processo".into()))?;
    let task = crate::apps::task_of(job as usize).filter(|_| mine);
    let Some(task) = task else {
        return Err(no_process(job));
    };
    // Se o filho já terminou, `kill` é no-op: o resultado dele continua valendo em `wait`.
    kill(task);
    Ok(())
}

/// `power.off` (ADR-042): pede o desligamento; o laço de entrada o atende (`gui::take_power_off`).
/// Exige a capability `power`.
pub(crate) fn power_off() -> Result<(), String> {
    with_current(|p| require(p, Capability::Power)).unwrap_or_else(|| Err("sem processo".into()))?;
    crate::kprintln!("[power] desligamento pedido por um app");
    crate::gui::request_power_off();
    Ok(())
}

/// `proc.kill-pid` (I0): encerra qualquer **app** pelo pid de `sysinfo.procs` (id da tarefa).
/// Serviços (`compd`, `init`), tarefas do kernel e o próprio chamador são recusados.
pub(crate) fn proc_kill_pid(pid: u32) -> Result<(), String> {
    use sora_host_common::proc::{kill_refused, no_process};
    with_current(|p| require(p, Capability::ProcAdmin)).unwrap_or_else(|| Err("sem processo".into()))?;
    let task = pid as usize;
    if !sched::exists(task) {
        return Err(no_process(pid));
    }
    if task == sched::current() || crate::apps::job_of_task(task).is_none() {
        return Err(kill_refused(pid));
    }
    kill(task);
    Ok(())
}

/// `sora:app/update` em partes (I6): `op` 0 = check, 1 = begin, 2 = write, 3 = commit, 4 = files. Exige a
/// capability `update`. Roda sem `PROCS` (a gravação no disco dorme).
pub(crate) fn update_image_call(op: u64, name: &str, data: &[u8]) -> Result<Vec<u8>, String> {
    with_current(|p| require(p, Capability::Update)).unwrap_or_else(|| Err("sem processo".into()))?;
    match op {
        0 => crate::update::check(name, data).map(String::into_bytes),
        1 => {
            let size = name.parse::<u64>().map_err(|_| String::from("tamanho inválido"))?;
            crate::update::image_begin(size).map(|()| Vec::new())
        }
        2 => crate::update::image_write(data).map(|()| Vec::new()),
        3 => crate::update::image_commit().map(|i| sora_host_common::update::encode_installed(&i)),
        4 => crate::update::files(name, data).map(String::into_bytes),
        _ => Err("operação de atualização desconhecida".into()),
    }
}

/// `sora:app/pkg` (I4b): `op` 0 = index, 1 = install, 2 = list, 3 = remove. Devolve o texto da
/// resposta (vazio em `remove`). Exige a capability `pkg`.
pub(crate) fn pkg_call(op: u64, name: &str, data: &[u8]) -> Result<Vec<u8>, String> {
    with_current(|p| require(p, Capability::Pkg)).unwrap_or_else(|| Err("sem processo".into()))?;
    match op {
        0 => crate::pkg::index(data).map(String::into_bytes),
        1 => crate::pkg::install(name, data).map(String::into_bytes),
        2 => Ok(crate::pkg::list().into_bytes()),
        3 => crate::pkg::remove(name).map(|()| Vec::new()),
        _ => Err("operação de pacotes desconhecida".into()),
    }
}

fn ipc_require() -> Result<u64, String> {
    with_current(|p| require(p, Capability::Ipc)).unwrap_or_else(|| Err("sem processo".into()))?;
    Ok(sched::current() as u64)
}

pub(crate) fn ipc_channel() -> Result<(u32, u32), String> {
    let pid = ipc_require()?;
    without_interrupts(|| IPC.lock().channel(pid))
}

pub(crate) fn ipc_send(end: u32, msg: &[u8]) -> Result<(), String> {
    let pid = ipc_require()?;
    without_interrupts(|| IPC.lock().send(pid, end, msg))
}

/// `ipc.recv`: espera até o prazo (dormindo); a mensagem vai para a resposta
/// pendente (lida com `fs_reply`). `Ok(None)` = nada no prazo.
pub(crate) fn ipc_recv(end: u32, timeout_ms: u32) -> Result<Option<usize>, String> {
    let pid = ipc_require()?;
    let deadline = crate::arch::apic::ticks() + ms_to_ticks(timeout_ms);
    loop {
        match without_interrupts(|| IPC.lock().try_recv(pid, end))? {
            Some(msg) => {
                let n = msg.len();
                with_current(|p| p.reply = msg);
                return Ok(Some(n));
            }
            None if crate::arch::apic::ticks() < deadline => sched::sleep_ticks(1),
            None => return Ok(None),
        }
    }
}

/// `ipc.send-handle`: exige `ipc` e `fs` (o arquivo é da pasta pessoal).
pub(crate) fn ipc_send_grant(
    end: u32,
    grant: sora_host_common::ipc::Grant,
) -> Result<(), String> {
    let pid = ipc_fs_require()?;
    without_interrupts(|| IPC.lock().send_grant(pid, end, grant))
}

/// `ipc.recv-handle`: como `ipc_recv`; a resposta é `direitos (u32 LE) + caminho`.
pub(crate) fn ipc_recv_grant(end: u32, timeout_ms: u32) -> Result<Option<usize>, String> {
    let pid = ipc_fs_require()?;
    let deadline = crate::arch::apic::ticks() + ms_to_ticks(timeout_ms);
    loop {
        match without_interrupts(|| IPC.lock().try_recv_grant(pid, end))? {
            Some(g) => {
                let mut reply = g.rights.to_le_bytes().to_vec();
                reply.extend_from_slice(g.path.as_bytes());
                let n = reply.len();
                with_current(|p| p.reply = reply);
                return Ok(Some(n));
            }
            None if crate::arch::apic::ticks() < deadline => sched::sleep_ticks(1),
            None => return Ok(None),
        }
    }
}

fn ipc_fs_require() -> Result<u64, String> {
    with_current(|p| require(p, Capability::Fs)).unwrap_or_else(|| Err("sem processo".into()))?;
    ipc_require()
}

pub(crate) fn ipc_close(end: u32) -> Result<(), String> {
    let pid = ipc_require()?;
    without_interrupts(|| IPC.lock().close(pid, end));
    Ok(())
}

/// `stdio_write`: `Ok(false)` = o fluxo não está ligado a um pipe. Exige `term`. Com fila
/// cheia espera o leitor (até ~30 s); leitor fechado descarta.
pub(crate) fn stdio_write(fd: usize, data: &[u8]) -> Result<bool, String> {
    with_current(|p| require(p, Capability::Term)).unwrap_or_else(|| Err("sem processo".into()))?;
    let pid = sched::current() as u64;
    let Some(end) = without_interrupts(|| IPC.lock().stdio_end(pid, fd)) else {
        return Ok(false);
    };
    let deadline = crate::arch::apic::ticks() + 3000;
    for chunk in data.chunks(sora_host_common::ipc::MAX_MSG) {
        loop {
            match without_interrupts(|| IPC.lock().send(pid, end, chunk)) {
                Ok(()) => break,
                Err(e)
                    if e == sora_host_common::ipc::queue_full()
                        && crate::arch::apic::ticks() < deadline =>
                {
                    sched::sleep_ticks(1);
                }
                Err(_) => return Ok(true),
            }
        }
    }
    Ok(true)
}

/// `stdio_read`: `Ok(None)` = a entrada não está ligada a um pipe; `Ok(Some(None))` = fim;
/// `Ok(Some(Some(bytes)))` = dados (vazio = nada agora, só sem `block`).
pub(crate) fn stdio_read(block: bool) -> Result<Option<Option<Vec<u8>>>, String> {
    with_current(|p| require(p, Capability::Term)).unwrap_or_else(|| Err("sem processo".into()))?;
    let pid = sched::current() as u64;
    let Some(end) = without_interrupts(|| IPC.lock().stdio_end(pid, 0)) else {
        return Ok(None);
    };
    loop {
        match without_interrupts(|| IPC.lock().try_recv(pid, end)) {
            Ok(Some(b)) => return Ok(Some(Some(b))),
            Ok(None) if block => sched::sleep_ticks(1),
            Ok(None) => return Ok(Some(Some(Vec::new()))),
            Err(_) => return Ok(Some(None)),
        }
    }
}

pub(crate) fn ipc_inherited() -> Result<usize, String> {
    let pid = ipc_require()?;
    let ends = without_interrupts(|| IPC.lock().inherited(pid));
    let reply: Vec<u8> = ends.iter().flat_map(|e| e.to_le_bytes()).collect();
    let n = reply.len();
    with_current(|p| p.reply = reply);
    Ok(n)
}

// --- `sora:app/wm` (A4b) ------------------------------------------------------

fn wm_require() -> Result<(), String> {
    with_current(|p| require(p, Capability::Wm)).unwrap_or_else(|| Err("sem processo".into()))
}

/// `wm.windows`: a lista codificada vai para a resposta pendente.
pub(crate) fn wm_windows() -> Result<usize, String> {
    wm_require()?;
    let reply = sora_host_common::wm::encode_windows(&crate::gui::wm_list());
    let n = reply.len();
    with_current(|p| p.reply = reply);
    Ok(n)
}

pub(crate) fn wm_focus(wid: u32) -> Result<(), String> {
    wm_require()?;
    crate::gui::wm_focus(wid)
}

pub(crate) fn wm_screen() -> Result<(u32, u32), String> {
    wm_require()?;
    Ok(crate::gui::screen_size())
}

/// `wm.desktop`: superfície do tamanho da tela que vira a área de trabalho.
pub(crate) fn wm_desktop() -> Result<u32, String> {
    wm_require()?;
    let owner = sched::current();
    let (w, h) = crate::gui::screen_size();
    with_current(|p| {
        let id = p.surfaces.create("desktop".into(), w, h)?;
        if let Err(e) = crate::gui::wm_desktop(owner, id, &p.label, w, h) {
            p.surfaces.destroy(id);
            return Err(e);
        }
        Ok(id)
    })
    .unwrap_or_else(|| Err("sem processo".into()))
}
