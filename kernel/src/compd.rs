//! Ponte do kernel com o compositor de ring 3 (`compd`, G1 degrau 3c/3d).
//!
//! O kernel segura a ponta de um canal de IPC; do outro lado está o `compd`. Para cada janela, o
//! kernel cria um objeto `Shared` com os pixels (`0xAARRGGBB` opacos), envia o objeto e a mensagem
//! `Create`, e a cada quadro grava os pixels novos e manda `Commit`. Os eventos para os apps e os
//! pedidos do shell voltam como [`FromComp`].
//!
//! **Travas.** As chamadas de janela (`create_window`, `commit`…) vêm de dentro de syscalls, com
//! `PROCS` travado; por isso só enfileiram numa caixa de saída (`OUTBOX`, trava-folha) e nunca
//! tocam o IPC. Quem esvazia a caixa e lê as respostas (`flush`, `poll`) roda sem travas (`inputd`,
//! gates) e jamais segura `BRIDGE`/`OUTBOX` enquanto usa o IPC.

use alloc::collections::VecDeque;
use alloc::sync::Arc;
use alloc::vec::Vec;

use sora_compositor::bridge::{FromComp, ToComp};
use spin::Mutex;
use x86_64::instructions::interrupts::without_interrupts;

use crate::handle::{self, Object};
use crate::process;
use crate::sched::TaskId;

/// Buffers de uma janela. Cada buffer é `Livre` (do kernel/app) ou `busy` (do compositor, entre o
/// `Commit` e o `Released`). Janela de caminho legado: o kernel copia o quadro do app para um
/// buffer livre; sem buffer livre, guarda só o quadro mais recente (`latest`) e manda quando
/// chegar um release.
struct WinBufs {
    key: u32,
    window: u32,
    bufs: Vec<Arc<Object>>,
    busy: Vec<bool>,
    /// Quadro mais novo à espera de buffer livre, e as amostras de conferência dele.
    latest: Option<(Vec<u32>, Vec<u32>)>,
    /// Swapchain mapeado: o app escreve direto nos buffers e o kernel só repassa `Commit`/`Released`.
    mapped: bool,
    /// Buffers antigos (de antes do `Rebuffer`) que o compositor ainda não devolveu: seus
    /// `Released` chegam antes dos novos e são ignorados.
    stale: usize,
    /// Buffers (do swapchain mapeado) que o compositor terminou de ler, ainda não vistos pelo app.
    released: VecDeque<u8>,
}

struct Bridge {
    task: TaskId,
    end: u32,
    wins: Vec<WinBufs>,
    ready: Option<(u32, u32)>,
    out: Vec<FromComp>,
}

/// Algo que o kernel vai mandar ao compositor.
enum Out {
    Msg(Vec<u8>),
    Obj(Arc<Object>),
}

/// Operações de janela (`Create`/`Commit`/`Destroy`/`Disconnect`) já enfileiradas para o compositor.
static OPS: core::sync::atomic::AtomicU32 = core::sync::atomic::AtomicU32::new(0);

static BRIDGE: Mutex<Option<Bridge>> = Mutex::new(None);
static OUTBOX: Mutex<Vec<Out>> = Mutex::new(Vec::new());

/// Inicia o compositor de ring 3. `apps`: índices de `LAUNCHER` instalados. Lê o ELF do VFS
/// (não chamar com interrupções desligadas nem com `PROCS` travado).
pub fn start(apps: &[u8]) -> Result<(), &'static str> {
    let elf = crate::fs::vfs::read("/sys/bin/compd").map_err(|_| "compositor /sys/bin/compd ausente")?;
    let (task, end) = process::spawn_display("compd", &elf)?;
    process::kernel_send(end, &ToComp::Init { apps: apps.to_vec() }.encode())
        .map_err(|_| "canal do compositor fechado")?;
    without_interrupts(|| {
        OUTBOX.lock().clear();
        *BRIDGE.lock() = Some(Bridge { task, end, wins: Vec::new(), ready: None, out: Vec::new() });
    });
    Ok(())
}

fn with<T>(f: impl FnOnce(&mut Bridge) -> T) -> Option<T> {
    // Interrupções desligadas: quem segura a trava não pode ser preemptado por quem a quer.
    without_interrupts(|| BRIDGE.lock().as_mut().map(f))
}

fn push(items: impl IntoIterator<Item = Out>) {
    without_interrupts(|| OUTBOX.lock().extend(items));
}

fn msg(m: ToComp) -> Out {
    if matches!(
        m,
        ToComp::Create { .. } | ToComp::Commit { .. } | ToComp::Destroy { .. } | ToComp::Disconnect { .. }
    ) {
        OPS.fetch_add(1, core::sync::atomic::Ordering::SeqCst);
    }
    Out::Msg(m.encode())
}

/// Quantas operações de janela já foram enfileiradas (o `Frame` do compositor traz quantas ele
/// tratou).
pub fn ops_sent() -> u32 {
    OPS.load(core::sync::atomic::Ordering::SeqCst)
}

/// Quantos buffers da janela estão com o compositor (diagnóstico dos gates).
pub fn in_flight(key: u32, window: u32) -> Option<usize> {
    with(|b| {
        b.wins.iter().find(|w| (w.key, w.window) == (key, window)).map(|w| w.busy.iter().filter(|x| **x).count())
    })
    .flatten()
}

/// Não há quadro esperando buffer livre.
pub fn quiescent() -> bool {
    with(|b| b.wins.iter().all(|w| w.latest.is_none())).unwrap_or(true)
}

/// O compositor foi iniciado (e a ponte existe)?
pub fn active() -> bool {
    with(|_| ()).is_some()
}

pub fn running() -> bool {
    // `alive` toma `PROCS`: não pode ser chamado com `BRIDGE` travada.
    task().is_some_and(process::alive)
}

/// O processo do compositor.
pub fn task() -> Option<TaskId> {
    with(|b| b.task)
}

/// Manda ao compositor o que está na caixa de saída. Sem travas do chamador.
pub fn flush() {
    let Some(end) = with(|b| b.end) else { return };
    let items = without_interrupts(|| core::mem::take(&mut *OUTBOX.lock()));
    for it in items {
        let _ = match it {
            Out::Msg(m) => process::kernel_send(end, &m),
            Out::Obj(o) => process::kernel_send_object(end, o, handle::READ),
        };
    }
}

/// Lê o que o compositor mandou (guarda `Ready`); o resto vai para a fila de [`poll`].
fn drain() {
    let Some(end) = with(|b| b.end) else { return };
    let mut got = Vec::new();
    while let Ok(Some(raw)) = process::kernel_recv(end) {
        got.push(raw);
    }
    with(|b| {
        for raw in got {
            match FromComp::decode(&raw) {
                Some(FromComp::Ready { width, height }) => b.ready = Some((width, height)),
                Some(FromComp::Released { key, window, buffer }) => released(b, key, window, buffer),
                Some(m) => b.out.push(m),
                None => {}
            }
        }
    });
}

/// Tamanho da tela informado pelo compositor quando ficou pronto.
pub fn ready() -> Option<(u32, u32)> {
    flush();
    drain();
    with(|b| b.ready).flatten()
}

/// Manda as preferências ao compositor (tema, fuso, relógio). Sem compositor, não faz nada.
pub fn send_settings(dark: bool, tz_minutes: i32, clock_24h: bool) {
    if with(|_| ()).is_some() {
        push([msg(ToComp::Settings { dark, tz_minutes, clock_24h })]);
    }
}

pub fn connect(key: u32, app: &str) {
    push([msg(ToComp::Connect { key, app: app.into() })]);
}

fn as_bytes(px: &[u32]) -> &[u8] {
    // SAFETY: `u32` não tem preenchimento; a visão em bytes cobre exatamente `px`.
    unsafe { core::slice::from_raw_parts(px.as_ptr() as *const u8, px.len() * 4) }
}

/// Quantos buffers tem uma janela do caminho legado.
const LEGACY_BUFFERS: usize = 2;

/// Cria a janela `window` do cliente `key` (`w`×`h`, preta). Os buffers são do kernel.
pub fn create_window(key: u32, window: u32, w: u32, h: u32, title: &str, resizable: bool) -> bool {
    let len = w as usize * h as usize * 4;
    let black = alloc::vec![0xFF00_0000u32; w as usize * h as usize];
    let mut bufs = Vec::new();
    for _ in 0..LEGACY_BUFFERS {
        let Ok(obj) = Object::shared(len) else { return false };
        if obj.write(0, as_bytes(&black)).is_err() {
            return false;
        }
        bufs.push(obj);
    }
    with(|b| {
        let mut out: Vec<Out> = bufs.iter().cloned().map(Out::Obj).collect();
        out.push(msg(ToComp::Create {
            key,
            window,
            width: w,
            height: h,
            title: title.into(),
            count: bufs.len() as u8,
            resizable,
        }));
        b.wins.push(WinBufs {
            key,
            window,
            busy: alloc::vec![false; bufs.len()],
            bufs,
            latest: None,
            mapped: false,
            stale: 0,
            released: VecDeque::new(),
        });
        push(out);
    })
    .is_some()
}

/// A janela passou a ter `w`×`h` (o app respondeu ao `Resize` do compositor): troca os buffers por
/// outros desse tamanho (pretos) e avisa o compositor. Os buffers antigos que ele ainda segura têm
/// o `Released` ignorado (`stale`), e o quadro que esperava buffer livre se perde (era do tamanho
/// velho).
pub fn resize_window(key: u32, window: u32, w: u32, h: u32) -> bool {
    let len = w as usize * h as usize * 4;
    let black = alloc::vec![0xFF00_0000u32; w as usize * h as usize];
    let mut bufs = Vec::new();
    for _ in 0..LEGACY_BUFFERS {
        let Ok(obj) = Object::shared(len) else { return false };
        if obj.write(0, as_bytes(&black)).is_err() {
            return false;
        }
        bufs.push(obj);
    }
    with(|b| {
        let Some(wb) = b.wins.iter_mut().find(|x| (x.key, x.window) == (key, window)) else {
            return false;
        };
        let mut out: Vec<Out> = bufs.iter().cloned().map(Out::Obj).collect();
        out.push(msg(ToComp::Resize { key, window, width: w, height: h, count: bufs.len() as u8 }));
        wb.stale += wb.busy.iter().filter(|x| **x).count();
        wb.busy = alloc::vec![false; bufs.len()];
        wb.bufs = bufs;
        wb.latest = None;
        wb.released.clear();
        push(out);
        true
    })
    .unwrap_or(false)
}

/// Escreve `pixels` no buffer `i` da janela `wb` e manda o `Commit`.
fn send_frame(wb: &mut WinBufs, i: usize, pixels: &[u32], samples: Vec<u32>) -> bool {
    if wb.bufs[i].write(0, as_bytes(pixels)).is_err() {
        return false;
    }
    wb.busy[i] = true;
    push([msg(ToComp::Commit { key: wb.key, window: wb.window, buffer: i as u8, samples })]);
    true
}

/// Novo conteúdo da janela (`pixels` do tamanho da janela). `samples`: pixels a conferir na tela
/// (`x | y << 16`). Sem buffer livre, o quadro espera (só o mais recente fica).
pub fn commit(key: u32, window: u32, pixels: &[u32], samples: Vec<u32>) -> bool {
    with(|b| {
        let Some(wb) = b.wins.iter_mut().find(|w| (w.key, w.window) == (key, window)) else {
            return false;
        };
        if wb.mapped {
            return false; // o app escreve direto nos buffers: use `commit_mapped`
        }
        match wb.busy.iter().position(|busy| !busy) {
            Some(i) => {
                wb.latest = None;
                send_frame(wb, i, pixels, samples)
            }
            None => {
                wb.latest = Some((pixels.to_vec(), samples));
                true
            }
        }
    })
    .unwrap_or(false)
}

/// O compositor liberou o buffer: volta a ser do kernel; se havia quadro esperando, vai agora.
fn released(b: &mut Bridge, key: u32, window: u32, buffer: u8) {
    let Some(wb) = b.wins.iter_mut().find(|w| (w.key, w.window) == (key, window)) else { return };
    let i = buffer as usize;
    if i >= wb.busy.len() {
        return;
    }
    if wb.stale > 0 {
        wb.stale -= 1;
        return;
    }
    wb.busy[i] = false;
    if wb.mapped {
        wb.released.push_back(buffer);
        return;
    }
    if let Some((pixels, samples)) = wb.latest.take() {
        send_frame(wb, i, &pixels, samples);
    }
}

/// Passa a janela para buffers que o app escreve direto (`objs`, um por buffer do swapchain).
/// Vale a partir daqui: o caminho legado (`commit`) é recusado.
pub fn rebuffer(key: u32, window: u32, objs: Vec<Arc<Object>>) -> bool {
    with(|b| {
        let Some(wb) = b.wins.iter_mut().find(|w| (w.key, w.window) == (key, window)) else {
            return false;
        };
        let count = objs.len() as u8;
        wb.stale = wb.busy.iter().filter(|x| **x).count();
        wb.busy = alloc::vec![false; objs.len()];
        wb.bufs = objs.clone();
        wb.latest = None;
        wb.mapped = true;
        wb.released.clear();
        let mut out: Vec<Out> = objs.into_iter().map(Out::Obj).collect();
        out.push(msg(ToComp::Rebuffer { key, window, count }));
        push(out);
        true
    })
    .unwrap_or(false)
}

/// Entrega ao compositor o buffer `buffer` (já escrito pelo app). `false`: janela sem swapchain
/// mapeado, buffer inexistente ou ainda com o compositor.
pub fn commit_mapped(key: u32, window: u32, buffer: u8, samples: Vec<u32>) -> bool {
    with(|b| {
        let Some(wb) = b.wins.iter_mut().find(|w| (w.key, w.window) == (key, window) && w.mapped) else {
            return false;
        };
        let i = buffer as usize;
        if i >= wb.busy.len() || wb.busy[i] {
            return false;
        }
        wb.busy[i] = true;
        push([msg(ToComp::Commit { key, window, buffer, samples })]);
        true
    })
    .unwrap_or(false)
}

/// Próximo buffer que o compositor terminou de ler (swapchain mapeado).
/// Esvazia a caixa de saída e lê as respostas (`Released`...). Sem travas do chamador: as
/// syscalls de swapchain chamam antes de tomar qualquer trava, para o app não depender do `inputd`.
pub fn pump() {
    if active() {
        flush();
        drain();
    }
}

/// Só olha a fila: quem lê o IPC (`drain`) é o `inputd`, sem travas.
pub fn take_released(key: u32, window: u32) -> Option<u8> {
    with(|b| b.wins.iter_mut().find(|w| (w.key, w.window) == (key, window)).and_then(|w| w.released.pop_front()))
        .flatten()
}

pub fn destroy_window(key: u32, window: u32) {
    with(|b| b.wins.retain(|w| (w.key, w.window) != (key, window)));
    push([msg(ToComp::Destroy { key, window })]);
}

pub fn disconnect(key: u32) {
    with(|b| b.wins.retain(|w| w.key != key));
    push([msg(ToComp::Disconnect { key })]);
}

/// Esvazia a caixa de saída e devolve as mensagens do compositor. Sem travas do chamador.
pub fn poll() -> Vec<FromComp> {
    flush();
    drain();
    with(|b| core::mem::take(&mut b.out)).unwrap_or_default()
}

/// Encerra o compositor: manda `Quit`, espera sair e devolve a entrada ao kernel. `true` = saiu.
pub fn stop() -> bool {
    let Some(b) = without_interrupts(|| BRIDGE.lock().take()) else { return true };
    without_interrupts(|| OUTBOX.lock().clear());
    let _ = process::kernel_send(b.end, &ToComp::Quit.encode());
    let mut exited = false;
    for _ in 0..300 {
        if !process::alive(b.task) {
            exited = true;
            break;
        }
        crate::sched::sleep_ticks(1);
    }
    process::kernel_close(b.end);
    crate::input::clear_default_sink();
    crate::input::release();
    exited
}
