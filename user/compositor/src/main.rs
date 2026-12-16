//! `compd` — o compositor do SORAOS Core como **processo de ring 3** (G1, degrau 3c).
//!
//! Recebe do kernel, por um canal de IPC herdado, janelas de apps (pixels num objeto de memória
//! compartilhada, avisos de `Commit`), assume a entrada bruta (`input_grab`) e desenha direto no
//! framebuffer mapeado (`fb_map`). Devolve ao kernel os eventos para os apps, os pedidos do
//! lançador e o de desligar. Um bug aqui derruba só este processo: o kernel recupera a tela e a
//! entrada.

#![no_std]
#![no_main]

extern crate alloc;

mod heap;
mod sys;

use alloc::collections::BTreeMap;
use alloc::string::String;
use alloc::vec::Vec;

use sora_compositor::bridge::{FromComp, ToComp, WinGeom};
use sora_compositor::{
    AppEntry, Button, ClientId, Compositor, Config, Event, HostAction, evdev_from_hid, launcher_entry,
};

/// Tipos de evento de entrada (`EventKind` do kernel).
const KEY_DOWN: u32 = 0;
const KEY_UP: u32 = 1;
const POINTER_MOVE: u32 = 2;
const POINTER_DOWN: u32 = 3;
const POINTER_UP: u32 = 4;
const CLOSE: u8 = 5;
/// Rolagem da roda (`EventKind::Scroll`): `x` horizontal, `y` vertical, em pixels.
const SCROLL: u32 = 7;

#[unsafe(no_mangle)]
pub extern "C" fn _start() -> ! {
    main()
}

fn now_ms() -> u64 {
    sys::ticks() * 10 // 100 Hz
}

/// Uma janela de app: um objeto compartilhado mapeado (somente leitura) por buffer.
struct Win {
    /// `(handle, endereço)` de cada buffer.
    bufs: Vec<(u64, u64)>,
    w: u32,
    h: u32,
    /// Buffers escritos direto pelo app (BGRA), em vez de copiados pelo kernel.
    #[allow(dead_code)]
    mapped: bool,
    /// Último tamanho que o compositor já pediu ao app (evita repetir o aviso de `Resize`).
    asked: (u32, u32),
}

struct Screen {
    fb: *mut u8,
    w: usize,
    h: usize,
    stride: usize,
    bpp: usize,
    bgr: bool,
}

impl Screen {
    /// Copia o retângulo da imagem `0xAARRGGBB` para o framebuffer.
    fn blit(&self, back: &[u32], x: usize, y: usize, w: usize, h: usize) {
        let bpp = self.bpp;
        if bpp != 3 && bpp != 4 {
            return;
        }
        let w = w.min(self.w.saturating_sub(x));
        for yy in y..(y + h).min(self.h) {
            let Some(row) = back.get(yy * self.w + x..yy * self.w + x + w) else { break };
            // SAFETY: a linha `yy`, colunas `x..x+w`, está dentro do framebuffer mapeado.
            let dst = unsafe { self.fb.add(yy * self.stride + x * bpp) };
            for (i, &p) in row.iter().enumerate() {
                let [b, g, r, _] = p.to_le_bytes();
                let px = if self.bgr { [b, g, r, 0] } else { [r, g, b, 0] };
                // SAFETY: dentro do framebuffer (ver acima); memória de vídeo: escrita volátil,
                // byte a byte para não passar do fim da linha com 3 bytes por pixel.
                for (k, v) in px.iter().take(bpp).enumerate() {
                    unsafe { core::ptr::write_volatile(dst.add(i * bpp + k), *v) };
                }
            }
        }
    }
}

impl Screen {
    /// Lê o pixel `(x, y)` do framebuffer como `[r, g, b]`.
    fn read(&self, x: usize, y: usize) -> Option<[u8; 3]> {
        if self.bpp != 3 && self.bpp != 4 || x >= self.w || y >= self.h {
            return None;
        }
        // SAFETY: `(x, y)` está dentro do framebuffer mapeado; memória de vídeo: leitura volátil.
        let p = unsafe { self.fb.add(y * self.stride + x * self.bpp) };
        let (a, b, c) = unsafe {
            (core::ptr::read_volatile(p), core::ptr::read_volatile(p.add(1)), core::ptr::read_volatile(p.add(2)))
        };
        Some(if self.bgr { [c, b, a] } else { [a, b, c] })
    }
}

struct State {
    comp: Compositor,
    ch: u32,
    clients: BTreeMap<u32, ClientId>,
    wins: BTreeMap<(u32, u32), Win>,
    /// Objeto recebido que espera a mensagem `Create` correspondente.
    /// Objetos recebidos que esperam a mensagem `Create` correspondente.
    pending: Vec<(u64, u64)>,
    /// Cópia com alfa forçado do buffer sendo lido.
    scratch: Vec<u32>,
    quit: bool,
    /// Operações de janela já tratadas (o kernel confere o que está na tela por esta conta).
    ops: u32,
    /// Houve operação desde o último `Frame`.
    ops_dirty: bool,
    /// Conferências pedidas pelo kernel, por janela (só vale a do `Commit` mais recente).
    /// Posição `x | y << 16` e cor `0x00RRGGBB` esperada (lida do objeto no `Commit`).
    verify: BTreeMap<(u32, u32), Vec<(u32, u32)>>,
    /// Desenhar já (um `Commit` com conferência): as mensagens seguintes esperam o quadro.
    force: bool,
}

impl State {
    fn key_of(&self, c: ClientId) -> Option<u32> {
        self.clients.iter().find(|(_, v)| **v == c).map(|(k, _)| *k)
    }

    fn send(&self, m: FromComp) {
        sys::ipc_send(self.ch, &m.encode());
    }

    fn close_win(&mut self, key: u32, window: u32) {
        if let Some(w) = self.wins.remove(&(key, window)) {
            for (handle, addr) in w.bufs {
                sys::handle_unmap(addr);
                sys::handle_close(handle);
            }
        }
    }

    fn handle(&mut self, m: ToComp) {
        let now = now_ms();
        if matches!(
            m,
            ToComp::Create { .. } | ToComp::Commit { .. } | ToComp::Destroy { .. } | ToComp::Disconnect { .. }
        ) {
            self.ops = self.ops.wrapping_add(1);
            self.ops_dirty = true;
        }
        match m {
            ToComp::Init { .. } => {}
            ToComp::Connect { key, app } => {
                if let Some(c) = self.comp.connect(now, &app) {
                    self.clients.insert(key, c);
                }
            }
            ToComp::Create { key, window, width, height, title, count, resizable } => {
                let n = count as usize;
                if self.pending.len() < n || n == 0 {
                    self.pending.clear();
                    return;
                }
                let bufs: Vec<(u64, u64)> = self.pending.drain(..n).collect();
                let Some(&c) = self.clients.get(&key) else {
                    for (handle, addr) in bufs {
                        sys::handle_unmap(addr);
                        sys::handle_close(handle);
                    }
                    return;
                };
                self.wins.insert((key, window), Win { bufs, w: width, h: height, mapped: false, asked: (width, height) });
                self.comp.create_window_with(now, c, window, &title, width, height, resizable);
            }
            ToComp::Rebuffer { key, window, count } => {
                let n = count as usize;
                if self.pending.len() < n || n == 0 {
                    self.pending.clear();
                    return;
                }
                let bufs: Vec<(u64, u64)> = self.pending.drain(..n).collect();
                match self.wins.get_mut(&(key, window)) {
                    Some(w) => {
                        w.mapped = true;
                        for (handle, addr) in core::mem::replace(&mut w.bufs, bufs) {
                            sys::handle_unmap(addr);
                            sys::handle_close(handle);
                        }
                    }
                    None => {
                        for (handle, addr) in bufs {
                            sys::handle_unmap(addr);
                            sys::handle_close(handle);
                        }
                    }
                }
            }
            ToComp::Resize { key, window, width, height, count } => {
                let n = count as usize;
                if self.pending.len() < n || n == 0 {
                    self.pending.clear();
                    return;
                }
                let bufs: Vec<(u64, u64)> = self.pending.drain(..n).collect();
                match self.wins.get_mut(&(key, window)) {
                    Some(w) => {
                        w.w = width;
                        w.h = height;
                        w.asked = (width, height);
                        for (handle, addr) in core::mem::replace(&mut w.bufs, bufs) {
                            sys::handle_unmap(addr);
                            sys::handle_close(handle);
                        }
                    }
                    None => {
                        for (handle, addr) in bufs {
                            sys::handle_unmap(addr);
                            sys::handle_close(handle);
                        }
                    }
                }
            }
            ToComp::Commit { key, window, buffer, samples } => {
                self.verify.remove(&(key, window));
                let (Some(&c), Some(w)) = (self.clients.get(&key), self.wins.get(&(key, window)))
                else {
                    return;
                };
                let Some(&(_, addr)) = w.bufs.get(buffer as usize) else { return };
                let len = (w.w * w.h) as usize;
                // SAFETY: o objeto compartilhado tem `w*h` palavras e está mapeado enquanto a
                // janela existir; o kernel (ou o app) não escreve no buffer entre o `Commit` e o
                // `Released`, que só mandamos depois de ler.
                let src = unsafe { core::slice::from_raw_parts(addr as *const u32, len) };
                self.scratch.clear();
                // Os bytes do app são BGRA: o `u32` little-endian já é `0xAARRGGBB`; só força o alfa.
                self.scratch.extend(src.iter().map(|p| p | 0xFF00_0000));
                self.comp.commit(now, c, window, w.w, w.h, &self.scratch);
                // Cores esperadas, lidas já (o buffer volta ao kernel logo abaixo).
                let expect: Vec<(u32, u32)> = samples
                    .iter()
                    .filter_map(|&pos| {
                        let (lx, ly) = (pos & 0xFFFF, pos >> 16);
                        (lx < w.w && ly < w.h).then(|| (pos, self.scratch[(ly * w.w + lx) as usize]))
                    })
                    .collect();
                // Release: o motor já tem a própria cópia.
                self.send(FromComp::Released { key, window, buffer });
                if !expect.is_empty() {
                    self.verify.insert((key, window), expect);
                    self.force = true;
                }
            }
            ToComp::Destroy { key, window } => {
                if let Some(&c) = self.clients.get(&key) {
                    self.comp.destroy_window(now, c, window);
                }
                self.close_win(key, window);
            }
            ToComp::Disconnect { key } => {
                if let Some(c) = self.clients.remove(&key) {
                    self.comp.engine.client_disconnected(now, c);
                }
                let gone: Vec<u32> = self.wins.keys().filter(|k| k.0 == key).map(|k| k.1).collect();
                for w in gone {
                    self.close_win(key, w);
                }
            }
            ToComp::Settings { dark, tz_minutes, clock_24h } => {
                self.comp.engine.set_dark(dark);
                self.comp.engine.set_timezone(tz_minutes);
                self.comp.engine.set_clock_24h(clock_24h);
            }
            ToComp::Quit => self.quit = true,
        }
    }

    /// Esvazia o canal do kernel.
    fn drain_ipc(&mut self) {
        loop {
            match sys::ipc_recv(self.ch, 0) {
                sys::Recv::Data(b) => {
                    match ToComp::decode(&b) {
                        Some(m) => self.handle(m),
                        None => sys::log(b"compd: mensagem malformada"),
                    }
                    if self.force {
                        break; // desenha e confere antes de tratar o resto (pode ser o `Destroy`)
                    }
                }
                sys::Recv::ObjectNext => {
                    let Some(h) = sys::ipc_recv_object(self.ch, 0) else { break };
                    match sys::handle_map_ro(h) {
                        Some(addr) => {
                            if self.pending.len() < 8 {
                                self.pending.push((h, addr));
                            } else {
                                sys::handle_unmap(addr);
                                sys::handle_close(h);
                            }
                        }
                        None => sys::handle_close(h),
                    }
                }
                sys::Recv::Nothing => break,
                sys::Recv::Closed => {
                    self.quit = true; // o kernel fechou o canal
                    break;
                }
            }
        }
    }

    fn input(&mut self, ev: sys::RawEvent) {
        let now = now_ms();
        let (kind, _surface, code, x, y) = ev;
        match kind {
            POINTER_MOVE => self.comp.engine.pointer_motion(now, x, y),
            POINTER_DOWN | POINTER_UP => {
                let b = match code {
                    1 => Button::Left,
                    2 => Button::Right,
                    3 => Button::Middle,
                    _ => return,
                };
                self.comp.engine.pointer_button(now, b, kind == POINTER_DOWN);
            }
            SCROLL => self.comp.engine.pointer_scroll(now, x, y),
            KEY_DOWN | KEY_UP => {
                let down = kind == KEY_DOWN;
                let Some(evdev) = evdev_from_hid(code) else { return };
                let overlay = |c: &Compositor| {
                    c.engine.launcher_open() || c.engine.switcher_open() || c.engine.menu_open()
                };
                let before = overlay(&self.comp);
                self.comp.engine.key(now, evdev, down);
                let consumed = before || overlay(&self.comp);
                if !consumed
                    && let Some((client, w)) = self.comp.engine.focused()
                    && let Some(key) = self.key_of(client)
                {
                    self.send(FromComp::Deliver {
                        key,
                        window: w,
                        kind: kind as u8,
                        code,
                        x: 0,
                        y: 0,
                    });
                }
            }
            _ => {}
        }
    }

    /// Confere no framebuffer os pixels pedidos (depois de desenhar) e avisa o kernel.
    fn verify_all(&mut self, screen: &Screen) {
        let todo = core::mem::take(&mut self.verify);
        if todo.is_empty() {
            return;
        }
        let infos = self.comp.engine.windows();
        let ptr = self.comp.engine.pointer();
        let Some(top) = infos.iter().rev().find(|i| i.mapped && !i.minimized) else { return };
        for ((key, window), samples) in todo {
            let Some(&client) = self.clients.get(&key) else { continue };
            if top.client != client || top.id != window {
                continue; // coberta ou minimizada: não dá para conferir
            }
            let c = top.content;
            let (mut ok, mut bad) = (0u32, 0u32);
            for (pos, rgb) in samples {
                let (lx, ly) = ((pos & 0xFFFF) as i32, (pos >> 16) as i32);
                let (x, y) = (c.x + lx, c.y + ly);
                // Cantos de baixo arredondados e borda suavizada; cursor (até 64 px) por cima.
                if x < 0 || y < 0 || x as usize >= screen.w || y as usize >= screen.h {
                    continue;
                }
                if c.w >= 40 && c.h >= 40 && (lx < 12 || lx + 12 > c.w) && (ly < 12 || ly + 12 > c.h) {
                    continue;
                }
                if x >= ptr.x - 4 && x < ptr.x + 68 && y >= ptr.y - 4 && y < ptr.y + 68 {
                    continue;
                }
                let Some([r, g, b]) = screen.read(x as usize, y as usize) else { continue };
                let (wr, wg, wb) = ((rgb >> 16) as u8, (rgb >> 8) as u8, rgb as u8);
                let near = |a: u8, b: u8| a.abs_diff(b) <= 16;
                if near(r, wr) && near(g, wg) && near(b, wb) {
                    ok += 1;
                } else {
                    bad += 1;
                }
            }
            if ok + bad > 0 {
                self.send(FromComp::Verified { key, window, ok, bad });
            }
        }
    }

    /// Estado das janelas de apps e do ponteiro, para o kernel.
    fn send_frame(&mut self, ops: u32) {
        let p = self.comp.engine.pointer();
        let wins = self
            .comp
            .engine
            .windows()
            .into_iter()
            .filter_map(|i| {
                let key = self.key_of(i.client)?;
                Some(WinGeom {
                    key,
                    window: i.id,
                    mapped: i.mapped,
                    minimized: i.minimized,
                    focused: i.focused,
                    frame: [i.frame.x, i.frame.y, i.frame.w, i.frame.h],
                    content: [i.content.x, i.content.y, i.content.w, i.content.h],
                    title: i.title,
                })
            })
            .collect();
        self.send(FromComp::Frame { ops, px: p.x, py: p.y, wins });
        self.ops_dirty = self.ops != ops;
    }

    /// Eventos do motor para os apps e pedidos do shell para o kernel.
    fn flush_events(&mut self) {
        for (client, e) in self.comp.drain_events() {
            let Some(key) = self.key_of(client) else { continue };
            let (window, kind, code, x, y) = match e {
                Event::PointerMotion { window, x, y } => (window, POINTER_MOVE as u8, 0, x, y),
                Event::PointerButton { window, x, y, button, pressed, .. } => {
                    let code = match button {
                        Button::Left => 1,
                        Button::Right => 2,
                        Button::Middle => 3,
                        _ => continue,
                    };
                    (window, if pressed { POINTER_DOWN } else { POINTER_UP } as u8, code, x, y)
                }
                Event::CloseRequested { window } => (window, CLOSE, 0, 0, 0),
                Event::Scroll { window, dx, dy, .. } => (window, SCROLL as u8, 0, dx, dy),
                Event::Configure { window, width, height, .. } => {
                    // Tamanho novo do conteúdo (maximizar, restaurar, arrastar a borda): o app
                    // responde com `surface.resize` e um quadro desse tamanho.
                    if let Some(w) = self.wins.get_mut(&(key, window))
                        && width > 0
                        && height > 0
                        && (width, height) != (w.w, w.h)
                        && (width, height) != w.asked
                    {
                        w.asked = (width, height);
                        self.send(FromComp::Resize { key, window, width, height });
                    }
                    continue;
                }
                _ => continue,
            };
            self.send(FromComp::Deliver { key, window, kind, code, x, y });
        }
        while let Some(a) = self.comp.engine.next_action() {
            match a {
                HostAction::Launch { command } => self.send(FromComp::Launch { name: command }),
                HostAction::PowerOff | HostAction::Reboot => self.send(FromComp::PowerOff),
                _ => {}
            }
        }
    }
}

fn main() -> ! {
    let Some(&ch) = sys::ipc_inherited().first() else {
        sys::log(b"compd: sem canal com o kernel");
        sys::exit(1)
    };
    let Some((fb, info)) = sys::fb_map() else {
        sys::log(b"compd: sem framebuffer");
        sys::exit(2)
    };
    let screen = Screen {
        fb: fb as *mut u8,
        w: info[0] as usize,
        h: info[1] as usize,
        stride: info[2] as usize,
        bpp: info[3] as usize,
        bgr: info[4] == 1,
    };
    if !sys::input_grab() {
        sys::log(b"compd: sem permissao de entrada");
        sys::exit(3)
    }

    // O kernel começa com a lista de apps instalados.
    let mut apps = Vec::new();
    for _ in 0..500 {
        match sys::ipc_recv(ch, 10) {
            sys::Recv::Data(b) => {
                if let Some(ToComp::Init { apps: idx }) = ToComp::decode(&b) {
                    apps = idx
                        .iter()
                        .filter_map(|&i| launcher_entry(i as usize))
                        .collect();
                    break;
                }
            }
            sys::Recv::Nothing => {}
            _ => break,
        }
    }
    let cfg = Config {
        dark: true,
        reduce_motion: true,
        software_cursor: true,
        apps,
        ..Config::default()
    };
    let Some(mut comp) = Compositor::new(cfg, screen.w as i32, screen.h as i32) else {
        sys::log(b"compd: nao criou o compositor");
        sys::exit(4)
    };
    let (secs, ns) = sys::clock_wall();
    if secs != 0 {
        comp.engine
            .set_wall_clock(now_ms(), Some((secs * 1000 + ns as u64 / 1_000_000) as i64));
    }
    // O cursor começa no canto, longe das janelas.
    comp.engine.pointer_motion(now_ms(), screen.w as i32 - 1, screen.h as i32 - 1);
    comp.engine.damage_all();

    let mut st = State {
        comp,
        ch,
        clients: BTreeMap::new(),
        wins: BTreeMap::new(),
        pending: Vec::new(),
        scratch: Vec::new(),
        quit: false,
        ops: 0,
        ops_dirty: false,
        verify: BTreeMap::new(),
        force: false,
    };
    let mut back: Vec<u32> = alloc::vec![0; screen.w * screen.h];
    st.send(FromComp::Ready { width: screen.w as u32, height: screen.h as u32 });

    let mut first = true;
    while !st.quit {
        st.drain_ipc();
        while let Some(ev) = sys::input_poll() {
            st.input(ev);
        }
        let now = now_ms();
        st.comp.engine.tick(now);
        let forced = core::mem::take(&mut st.force);
        let due = first || forced || st.comp.engine.frame_due(now);
        if due {
            first = false;
            let ops = st.ops;
            let rects = st.comp.render(now, &mut back, screen.w as i32, screen.h as i32);
            for r in &rects {
                screen.blit(&back, r.x.max(0) as usize, r.y.max(0) as usize, r.w.max(0) as usize, r.h.max(0) as usize);
            }
            st.verify_all(&screen);
            st.send_frame(ops);
        } else if st.ops_dirty && !st.comp.engine.wants_frame() {
            // Nada a desenhar: o que o kernel mandou já está na tela.
            let ops = st.ops;
            st.send_frame(ops);
        }
        st.flush_events();
        // Dorme até a próxima entrada (no máximo um tique) para não ocupar a CPU.
        if forced {
            continue; // pode haver mais mensagens esperando
        }
        if let Some(ev) = sys::input_wait(10) {
            st.input(ev);
        }
    }
    sys::exit(0)
}

#[panic_handler]
fn panic(info: &core::panic::PanicInfo) -> ! {
    let mut msg = String::new();
    let _ = core::fmt::write(&mut msg, format_args!("compd: panico: {info}"));
    sys::log(msg.as_bytes());
    sys::exit(-1)
}
