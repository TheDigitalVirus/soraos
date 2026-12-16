//! Entrada do Core (C6): teclado PS/2 e virtio-input → eventos `sora:app/input`.
//!
//! - Códigos de tecla são **usos HID** (página de teclado), iguais nas duas
//!   edições. PS/2 vem em scancode set 1; virtio-input em códigos evdev (que,
//!   para as teclas comuns, coincidem com o set 1).
//! - A tarefa `inputd` drena as duas fontes a cada tick e entrega o evento ao
//!   processo dono da janela em foco (`gui::focused`).
//! - Se a janela em foco é um **terminal** (A2a), as teclas viram caracteres
//!   (layout US, com shift) e vão para a linha em edição do processo.
//! - Ponteiro (C6b): `virtio-tablet` (posição absoluta `EV_ABS`, botões
//!   `BTN_LEFT/RIGHT/MIDDLE`), escalado para a tela e entregue pelo compositor
//!   (`gui::pointer_move`/`pointer_button`) à janela sob o cursor.
//! - Teclado USB (C11b): relatórios do boot protocol (`xhci::poll_keyboard`)
//!   viram teclas apertadas/soltas (`keys::hid_boot_diff`); como teclados USB
//!   não repetem sozinhos, o `inputd` repete a última tecla segurada (500 ms,
//!   depois a cada 50 ms).

use core::sync::atomic::{AtomicBool, Ordering};

use sora_host_common::gfx::{EventKind, InputEvent};
use sora_host_common::keys;

use sora_host_common::keys::Key;

use crate::drivers::{ps2, virtio, xhci};
use crate::{gui, process, sched};

/// Repetição do teclado USB: espera antes de repetir e intervalo (tiques de 10 ms).
const REPEAT_DELAY_TICKS: u64 = 50;
const REPEAT_RATE_TICKS: u64 = 5;

const EV_SYN: u16 = 0;
const EV_KEY: u16 = 1;
const EV_REL: u16 = 2;
const EV_ABS: u16 = 3;
/// Roda do mouse: eixo relativo (mouse) ou, no tablet do QEMU, os "botões" de marcha.
const REL_HWHEEL: u16 = 6;
const REL_WHEEL: u16 = 8;
const BTN_GEAR_DOWN: u16 = 0x150;
const BTN_GEAR_UP: u16 = 0x151;
/// Pixels de rolagem por clique da roda (o mesmo que o motor espera: ~48 px).
const SCROLL_STEP: i32 = 48;
const ABS_X: u16 = 0;
const ABS_Y: u16 = 1;
const BTN_LEFT: u16 = 0x110;
const BTN_RIGHT: u16 = 0x111;
const BTN_MIDDLE: u16 = 0x112;

/// Botão do evdev → código do evento da ABI (1 esquerdo, 2 direito, 3 meio).
fn button_code(code: u16) -> Option<u32> {
    match code {
        BTN_LEFT => Some(1),
        BTN_RIGHT => Some(2),
        BTN_MIDDLE => Some(3),
        _ => None,
    }
}

/// Valor absoluto do eixo (min..=max) → pixel (0..size).
pub fn scale(value: u32, min: u32, max: u32, size: usize) -> usize {
    if max <= min || size == 0 {
        return 0;
    }
    let v = value.clamp(min, max) - min;
    (v as u64 * (size as u64 - 1) / (max - min) as u64) as usize
}

/// Processo de exibição que assumiu a entrada (`input_grab`): recebe toda tecla e todo movimento
/// do ponteiro como evento bruto (`surface` 0; ponteiro em coordenadas da tela) e o compositor do
/// kernel (`gui`) deixa de ver a entrada. Se o processo morre, a entrada volta ao `gui`.
static SINK: core::sync::atomic::AtomicUsize = core::sync::atomic::AtomicUsize::new(usize::MAX);

/// Faz de `pid` o destino da entrada bruta.
pub fn grab(pid: crate::sched::TaskId) {
    SINK.store(pid, Ordering::SeqCst);
}

/// Devolve a entrada ao compositor do kernel.
pub fn release() {
    SINK.store(DEFAULT_SINK.load(Ordering::SeqCst), Ordering::SeqCst);
}

/// Dono padrão da entrada bruta (o compositor de ring 3): para onde ela volta quando outro
/// processo de exibição, de teste, devolve ou morre.
static DEFAULT_SINK: core::sync::atomic::AtomicUsize = core::sync::atomic::AtomicUsize::new(usize::MAX);

pub fn set_default_sink(pid: crate::sched::TaskId) {
    DEFAULT_SINK.store(pid, Ordering::SeqCst);
    SINK.store(pid, Ordering::SeqCst);
}

pub fn clear_default_sink() {
    DEFAULT_SINK.store(usize::MAX, Ordering::SeqCst);
}

/// O processo que tem a entrada, se ainda estiver vivo (senão a entrada volta ao `gui`).
pub fn sink() -> Option<crate::sched::TaskId> {
    let pid = SINK.load(Ordering::SeqCst);
    if pid == usize::MAX {
        return None;
    }
    if process::alive(pid) {
        Some(pid)
    } else {
        release();
        None
    }
}

fn raw(pid: crate::sched::TaskId, kind: EventKind, code: u32, x: i32, y: i32) -> bool {
    process::push_event(
        pid,
        InputEvent {
            kind,
            surface: 0,
            code,
            x,
            y,
        },
    )
}

/// Entrega eventos de ponteiro do compositor aos processos.
fn deliver(evs: gui::Deliveries) {
    for (owner, ev) in evs {
        deliver_event(owner, ev);
    }
}

/// Simula o ponteiro indo para (x, y) da tela (autotestes).
pub fn inject_move(x: usize, y: usize) {
    if let Some(pid) = sink() {
        raw(pid, EventKind::PointerMove, 0, x as i32, y as i32);
        return;
    }
    deliver(gui::pointer_move(x, y));
}

/// Rolagem da roda, em pixels (positivo = para o fim do conteúdo).
pub fn inject_scroll(dx: i32, dy: i32) {
    if let Some(pid) = sink() {
        raw(pid, EventKind::Scroll, 0, dx, dy);
        return;
    }
    deliver(gui::pointer_scroll(dx, dy));
}

/// Simula um botão do ponteiro (autotestes).
pub fn inject_button(button: u32, down: bool) {
    if let Some(pid) = sink() {
        let kind = if down { EventKind::PointerDown } else { EventKind::PointerUp };
        raw(pid, kind, button, 0, 0);
        return;
    }
    deliver(gui::pointer_button(button, down));
}

/// Scancode set 1 / evdev (teclas sem prefixo) → uso HID.
fn hid_from_set1(code: u8) -> Option<u32> {
    const LETTERS: [(u8, u32); 26] = [
        (0x1E, 0x04),
        (0x30, 0x05),
        (0x2E, 0x06),
        (0x20, 0x07),
        (0x12, 0x08),
        (0x21, 0x09),
        (0x22, 0x0A),
        (0x23, 0x0B),
        (0x17, 0x0C),
        (0x24, 0x0D),
        (0x25, 0x0E),
        (0x26, 0x0F),
        (0x32, 0x10),
        (0x31, 0x11),
        (0x18, 0x12),
        (0x19, 0x13),
        (0x10, 0x14),
        (0x13, 0x15),
        (0x1F, 0x16),
        (0x14, 0x17),
        (0x16, 0x18),
        (0x2F, 0x19),
        (0x11, 0x1A),
        (0x2D, 0x1B),
        (0x15, 0x1C),
        (0x2C, 0x1D),
    ];
    Some(match code {
        0x02..=0x0A => 0x1E + (code - 0x02) as u32, // 1..9
        0x0B => 0x27,                               // 0
        0x1C => 0x28,                               // Enter
        0x01 => 0x29,                               // Esc
        0x0E => 0x2A,                               // Backspace
        0x0F => 0x2B,                               // Tab
        0x39 => 0x2C,                               // Espaço
        0x2A => keys::LEFT_SHIFT,
        0x1D => keys::LEFT_CTRL,
        0x36 => keys::RIGHT_SHIFT,
        0x38 => 0xE2, // Alt esquerdo
        0x3B..=0x44 => 0x3A + (code - 0x3B) as u32, // F1..F10
        0x57 => 0x44, // F11
        0x58 => 0x45, // F12
        0x0C => 0x2D, // - _
        0x0D => 0x2E, // = +
        0x1A => 0x2F, // [ {
        0x1B => 0x30, // ] }
        0x2B => 0x31, // \ |
        0x27 => 0x33, // ; :
        0x28 => 0x34, // ' "
        0x29 => 0x35, // ` ~
        0x33 => 0x36, // , <
        0x34 => 0x37, // . >
        0x35 => 0x38, // / ?
        _ => return LETTERS.iter().find(|(s, _)| *s == code).map(|(_, h)| *h),
    })
}

/// Teclas com prefixo 0xE0 no set 1.
fn hid_from_set1_extended(code: u8) -> Option<u32> {
    Some(match code {
        0x48 => keys::UP,
        0x50 => keys::DOWN,
        0x4B => keys::LEFT,
        0x4D => keys::RIGHT,
        0x47 => keys::HOME,
        0x4F => keys::END,
        0x49 => keys::PAGE_UP,
        0x51 => keys::PAGE_DOWN,
        0x53 => keys::DELETE,
        0x1D => keys::RIGHT_CTRL,
        0x38 => 0xE6, // Alt direito (AltGr)
        0x5B => 0xE3, // Logo esquerdo
        0x5C => 0xE7, // Logo direito
        0x1C => keys::ENTER, // Enter do teclado numérico
        _ => return None,
    })
}

/// Código evdev (virtio-input) → uso HID.
pub fn hid_from_evdev(code: u16) -> Option<u32> {
    match code {
        103 => Some(keys::UP),
        108 => Some(keys::DOWN),
        105 => Some(keys::LEFT),
        106 => Some(keys::RIGHT),
        102 => Some(keys::HOME),
        107 => Some(keys::END),
        104 => Some(keys::PAGE_UP),
        109 => Some(keys::PAGE_DOWN),
        111 => Some(keys::DELETE),
        97 => Some(keys::RIGHT_CTRL),
        96 => Some(keys::ENTER),
        100 => Some(0xE6),
        125 => Some(0xE3),
        126 => Some(0xE7),
        c if c < 0x80 => hid_from_set1(c as u8),
        _ => None,
    }
}

/// Decodificador do scancode set 1 (guarda o prefixo 0xE0 entre bytes).
#[derive(Default)]
pub struct Set1 {
    extended: bool,
}

impl Set1 {
    pub fn feed(&mut self, byte: u8) -> Option<(EventKind, u32)> {
        if byte == 0xE0 {
            self.extended = true;
            return None;
        }
        let extended = core::mem::take(&mut self.extended);
        let kind = if byte & 0x80 != 0 {
            EventKind::KeyUp
        } else {
            EventKind::KeyDown
        };
        let code = byte & 0x7F;
        let hid = if extended {
            hid_from_set1_extended(code)
        } else {
            hid_from_set1(code)
        }?;
        Some((kind, hid))
    }
}

/// Shift / Ctrl pressionados (qualquer lado).
static SHIFT: AtomicBool = AtomicBool::new(false);
static CTRL: AtomicBool = AtomicBool::new(false);
/// Alt direito (AltGr), usado só pela camada AltGr do ABNT2.
static ALTGR: AtomicBool = AtomicBool::new(false);

/// Layout do teclado em uso (preferência `layout`) e teclas mortas pendentes.
static LAYOUT: spin::Mutex<(keys::Layout, keys::Composer)> = spin::Mutex::new((keys::Layout::Us, keys::Composer::new()));

/// Troca o layout do teclado (descarta acento pendente).
pub fn set_layout(layout: keys::Layout) {
    *LAYOUT.lock() = (layout, keys::Composer::new());
}

pub fn layout() -> keys::Layout {
    LAYOUT.lock().0
}

/// Teclas de terminal correspondentes (só em `key-down`): normalmente uma; uma tecla morta
/// (acento) não dá nenhuma, e um acento que não combinou dá duas (o acento e a letra).
pub fn term_keys(hid: u32, shift: bool, ctrl: bool, altgr: bool) -> [Option<Key>; 2] {
    let mut l = LAYOUT.lock();
    let layout = l.0;
    keys::keys_from_hid(hid, shift, ctrl, altgr, layout, &mut l.1)
}

/// Entrega um evento de tecla ao processo em foco. Retorna se havia foco.
pub fn route_key(kind: EventKind, hid: u32) -> bool {
    if hid == keys::LEFT_SHIFT || hid == keys::RIGHT_SHIFT {
        SHIFT.store(kind == EventKind::KeyDown, Ordering::Relaxed);
    }
    if hid == keys::LEFT_CTRL || hid == keys::RIGHT_CTRL {
        CTRL.store(kind == EventKind::KeyDown, Ordering::Relaxed);
    }
    if hid == 0xE6 {
        ALTGR.store(kind == EventKind::KeyDown, Ordering::Relaxed);
    }
    // Com um compositor em ring 3 (`input_grab`), a tecla bruta vai para ele.
    if let Some(pid) = sink() {
        return raw(pid, kind, hid, 0, 0);
    }
    // O shell (atalhos, lançador, menu, Alt-Tab) vê toda tecla; se ele a usou, o app não recebe.
    let (consumed, evs) = gui::key(hid, kind == EventKind::KeyDown);
    deliver(evs);
    if consumed {
        return true;
    }
    let Some((owner, surface)) = gui::focused() else {
        return false;
    };
    deliver_event(
        owner,
        InputEvent {
            kind,
            surface,
            code: hid,
            x: 0,
            y: 0,
        },
    )
}

/// Entrega um evento a um app: tecla para a janela de terminal vira tecla de terminal; o resto vai
/// para a fila de eventos do processo.
pub fn deliver_event(owner: crate::sched::TaskId, ev: InputEvent) -> bool {
    // O × da janela de terminal faz o mesmo que `sair`: a sessão (o shell) termina.
    if ev.kind == EventKind::Close && ev.surface == gui::TERM_ID {
        return process::kill(owner);
    }
    if matches!(ev.kind, EventKind::KeyDown | EventKind::KeyUp) && ev.surface == gui::TERM_ID {
        if ev.kind == EventKind::KeyDown {
            let shift = SHIFT.load(Ordering::Relaxed);
            let ctrl = CTRL.load(Ordering::Relaxed);
            let altgr = ALTGR.load(Ordering::Relaxed);
            for k in term_keys(ev.code, shift, ctrl, altgr).into_iter().flatten() {
                process::term_key(owner, k);
            }
        }
        return true;
    }
    process::push_event(owner, ev)
}

fn inputd() {
    let mut set1 = Set1::default();
    // Faixa dos eixos absolutos de cada dispositivo virtio-input (o tablet do
    // QEMU usa 0..=32767); teclados não têm eixos.
    let ranges: alloc::vec::Vec<((u32, u32), (u32, u32))> = virtio::INPUT
        .lock()
        .iter_mut()
        .map(|d| {
            let axis = |d: &mut virtio::Input, a: u8| {
                d.abs_info(a)
                    .ok()
                    .filter(|i| i.max > i.min)
                    .map_or((0, 32767), |i| (i.min, i.max))
            };
            (axis(d, ABS_X as u8), axis(d, ABS_Y as u8))
        })
        .collect();
    let screen = crate::drivers::fb::with_canvas(|c| (c.width(), c.height())).unwrap_or((1, 1));
    let (mut px, mut py) = (screen.0 / 2, screen.1 / 2);
    let mut moved = false;
    // Teclado USB: último relatório e a tecla que está sendo segurada
    // (código HID, tique em que repete de novo).
    let mut usb_prev = [0u8; 8];
    let mut held: Option<(u32, u64)> = None;
    loop {
        while let Some(byte) = ps2::read_scancode() {
            if let Some((kind, hid)) = set1.feed(byte) {
                route_key(kind, hid);
            }
        }
        // virtio-input em polling (a IRQ só desarma a linha compartilhada).
        let mut pending = alloc::vec::Vec::new();
        for (i, dev) in virtio::INPUT.lock().iter_mut().enumerate() {
            while let Some(ev) = dev.pop_pending_event() {
                pending.push((i, ev));
            }
        }
        for (dev, ev) in pending {
            let ((x0, x1), (y0, y1)) = ranges.get(dev).copied().unwrap_or(((0, 32767), (0, 32767)));
            if ev.event_type == EV_ABS && ev.code == ABS_X {
                px = scale(ev.value, x0, x1, screen.0);
                moved = true;
            } else if ev.event_type == EV_ABS && ev.code == ABS_Y {
                py = scale(ev.value, y0, y1, screen.1);
                moved = true;
            } else if ev.event_type == EV_KEY
                && let Some(b) = button_code(ev.code)
            {
                // A posição vem antes do botão.
                if core::mem::take(&mut moved) {
                    inject_move(px, py);
                }
                inject_button(b, ev.value != 0);
            } else if ev.event_type == EV_REL && ev.code == REL_WHEEL {
                // Positivo = roda para cima (para o começo): rolagem negativa.
                if core::mem::take(&mut moved) {
                    inject_move(px, py);
                }
                inject_scroll(0, -(ev.value as i32) * SCROLL_STEP);
            } else if ev.event_type == EV_REL && ev.code == REL_HWHEEL {
                if core::mem::take(&mut moved) {
                    inject_move(px, py);
                }
                inject_scroll(ev.value as i32 * SCROLL_STEP, 0);
            } else if ev.event_type == EV_KEY && ev.value == 1 && ev.code == BTN_GEAR_UP {
                if core::mem::take(&mut moved) {
                    inject_move(px, py);
                }
                inject_scroll(0, -SCROLL_STEP);
            } else if ev.event_type == EV_KEY && ev.value == 1 && ev.code == BTN_GEAR_DOWN {
                if core::mem::take(&mut moved) {
                    inject_move(px, py);
                }
                inject_scroll(0, SCROLL_STEP);
            } else if ev.event_type == EV_SYN {
                // Fim de um pacote: aplica o movimento acumulado abaixo.
            } else if ev.event_type == EV_KEY
                && let Some(hid) = hid_from_evdev(ev.code)
            {
                let kind = if ev.value == 0 {
                    EventKind::KeyUp
                } else {
                    EventKind::KeyDown
                };
                route_key(kind, hid);
            }
        }
        // Teclado USB.
        let now = crate::arch::apic::ticks();
        for r in xhci::poll_keyboard() {
            for (down, hid) in keys::hid_boot_diff(&usb_prev, &r) {
                let kind = if down {
                    EventKind::KeyDown
                } else {
                    EventKind::KeyUp
                };
                route_key(kind, hid);
                if down && !(0xE0..=0xE7).contains(&hid) {
                    held = Some((hid, now + REPEAT_DELAY_TICKS));
                } else if !down && held.is_some_and(|(h, _)| h == hid) {
                    held = None;
                }
            }
            if !r[2..].contains(&1) {
                usb_prev = r;
            }
        }
        if let Some((hid, at)) = held
            && now >= at
        {
            route_key(EventKind::KeyDown, hid);
            held = Some((hid, now + REPEAT_RATE_TICKS));
        }
        // Um redesenho por volta, no máximo: junta os movimentos do tick.
        if core::mem::take(&mut moved) {
            inject_move(px, py);
        }
        // Relógio e animações do compositor; apps pedidos pelo lançador; desligar.
        deliver(gui::tick());
        for app in gui::take_launches() {
            launch(&app);
        }
        reap_launched();
        if gui::take_power_off() {
            crate::qemu::exit(crate::qemu::ExitCode::Success);
        }
        sched::sleep_ticks(1);
    }
}

/// Jobs iniciados pelo lançador (colhidos aqui quando terminam).
static LAUNCHED: spin::Mutex<alloc::vec::Vec<crate::apps::JobId>> = spin::Mutex::new(alloc::vec::Vec::new());

/// Inicia o app `name` (do lançador do shell) com o teclado e sem esperar por ele.
fn launch(name: &str) {
    let started = crate::apps::load(&alloc::format!("/sys/apps/{name}")).and_then(|(m, w)| {
        let opts = crate::apps::Opts { term_input: None, ..crate::apps::Opts::default() };
        crate::apps::spawn_opts(m, w, u64::MAX / 4, opts)
    });
    match started {
        Ok(job) => LAUNCHED.lock().push(job),
        Err(e) => crate::kprintln!("[launcher] {name}: não abriu: {e}"),
    }
}

/// Colhe os apps do lançador que já terminaram.
fn reap_launched() {
    let jobs: alloc::vec::Vec<_> = LAUNCHED.lock().clone();
    let done: alloc::vec::Vec<_> =
        jobs.into_iter().filter(|j| crate::apps::wait(*j, 0).is_some()).collect();
    if !done.is_empty() {
        LAUNCHED.lock().retain(|j| !done.contains(j));
    }
}

pub fn init() -> Result<(), &'static str> {
    sched::spawn("inputd", inputd).map(|_| ())
}
