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

use alloc::sync::Arc;
use alloc::vec::Vec;

use sora_compositor::bridge::{FromComp, ToComp};
use spin::Mutex;
use x86_64::instructions::interrupts::without_interrupts;

use crate::handle::{self, Object};
use crate::process;
use crate::sched::TaskId;

struct Bridge {
    task: TaskId,
    end: u32,
    wins: Vec<((u32, u32), Arc<Object>)>,
    ready: Option<(u32, u32)>,
    out: Vec<FromComp>,
}

/// Algo que o kernel vai mandar ao compositor.
enum Out {
    Msg(Vec<u8>),
    Obj(Arc<Object>),
}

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
    Out::Msg(m.encode())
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

pub fn connect(key: u32, app: &str) {
    push([msg(ToComp::Connect { key, app: app.into() })]);
}

fn as_bytes(px: &[u32]) -> &[u8] {
    // SAFETY: `u32` não tem preenchimento; a visão em bytes cobre exatamente `px`.
    unsafe { core::slice::from_raw_parts(px.as_ptr() as *const u8, px.len() * 4) }
}

/// Cria a janela `window` do cliente `key` com o conteúdo inicial `pixels` (`w*h`).
pub fn create_window(key: u32, window: u32, w: u32, h: u32, title: &str, pixels: &[u32]) -> bool {
    let Ok(obj) = Object::shared(w as usize * h as usize * 4) else { return false };
    if obj.write(0, as_bytes(pixels)).is_err() {
        return false;
    }
    let registered = with(|b| b.wins.push(((key, window), obj.clone()))).is_some();
    if registered {
        push([
            Out::Obj(obj),
            msg(ToComp::Create { key, window, width: w, height: h, title: title.into() }),
        ]);
    }
    registered
}

/// Novo conteúdo da janela (`pixels` do tamanho da janela). `samples`: pixels a conferir na tela
/// (`x | y << 16`).
pub fn commit(key: u32, window: u32, pixels: &[u32], samples: Vec<u32>) -> bool {
    let Some(Some(obj)) = with(|b| b.wins.iter().find(|(k, _)| *k == (key, window)).map(|(_, o)| o.clone()))
    else {
        return false;
    };
    if obj.write(0, as_bytes(pixels)).is_err() {
        return false;
    }
    push([msg(ToComp::Commit { key, window, samples })]);
    true
}

pub fn destroy_window(key: u32, window: u32) {
    with(|b| b.wins.retain(|(k, _)| *k != (key, window)));
    push([msg(ToComp::Destroy { key, window })]);
}

pub fn disconnect(key: u32) {
    with(|b| b.wins.retain(|((k, _), _)| *k != key));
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
