// Cola entre `sora-appkit` e o SDK dos apps. Incluída com `include!` em cada app
// (`apps/<nome>/src/lib.rs`), que precisa ter `sora-sdk` e `sora-appkit` como dependências e as
// capabilities `log`, `gfx` e `input` (mais `fs`, `wm`, `proc`, `settings` conforme o app).
//
// Não é um crate para o app não depender de um terceiro crate que importe a ABI.

use std::cell::RefCell;

use sora_appkit::host::{DirEntry, WinInfo};
use sora_appkit::input::Layout;
use sora_appkit::{Canvas, Flow, Fonts, Host, Input, InputState, Theme, Window};
use sora_sdk::gfx::Surface;
use sora_sdk::input::{self, EventKind};

/// Capabilities que o app declarou: evita chamar interfaces que ele não importa (chamar sem ter a
/// capability é trap).
#[derive(Clone, Copy, Default)]
struct Caps {
    fs: bool,
    wm: bool,
    proc: bool,
    ipc: bool,
    settings: bool,
    sysinfo: bool,
}

/// Preferências lidas de `sora:app/settings`.
#[derive(Clone)]
struct Prefs {
    dark: bool,
    layout: String,
    utc_offset_min: i32,
    clock_24h: bool,
    language: String,
}

impl Default for Prefs {
    fn default() -> Self {
        Self { dark: true, layout: "us".into(), utc_offset_min: 0, clock_24h: true, language: "pt-BR".into() }
    }
}

fn read_prefs() -> Prefs {
    Prefs {
        dark: sora_sdk::settings::get("theme") != "light",
        layout: sora_sdk::settings::get("layout"),
        utc_offset_min: sora_sdk::settings::get("utc-offset").parse().unwrap_or(0),
        clock_24h: sora_sdk::settings::get("clock-24h") != "false",
        language: sora_sdk::settings::get("language"),
    }
}

/// Programa ligado por pipes ao terminal (`Host::pty_*`).
struct Pty {
    stdin: Option<u32>,
    out: Option<u32>,
    err: Option<u32>,
}

struct SdkHost {
    caps: Caps,
    prefs: RefCell<Prefs>,
    pty: Option<Pty>,
}

impl SdkHost {
    fn refresh_prefs(&self) {
        if self.caps.settings {
            *self.prefs.borrow_mut() = read_prefs();
        }
    }
}

impl Host for SdkHost {
    fn wall_secs(&self) -> u64 {
        sora_sdk::time::wall().0
    }
    fn monotonic_ms(&self) -> u64 {
        sora_sdk::time::monotonic_ns() / 1_000_000
    }
    fn args(&self) -> Vec<String> {
        sora_sdk::env::args().into_iter().skip(1).collect()
    }
    fn utc_offset_min(&self) -> i32 {
        self.prefs.borrow().utc_offset_min
    }
    fn clock_24h(&self) -> bool {
        self.prefs.borrow().clock_24h
    }
    fn dark(&self) -> bool {
        self.prefs.borrow().dark
    }
    fn layout(&self) -> String {
        self.prefs.borrow().layout.clone()
    }
    fn language(&self) -> sora_appkit::host::Language {
        sora_appkit::host::Language::parse(&self.prefs.borrow().language).unwrap_or_default()
    }
    fn set_pref(&mut self, key: &str, value: &str) -> Result<(), String> {
        if !self.caps.settings {
            return Err("sem capability settings".into());
        }
        sora_sdk::settings::set(key, value)?;
        self.refresh_prefs();
        Ok(())
    }
    fn log(&self, msg: &str) {
        sora_sdk::log::info(msg)
    }
    fn read(&self, path: &str) -> Result<Vec<u8>, String> {
        if !self.caps.fs {
            return Err("sem capability fs".into());
        }
        sora_sdk::fs::read(path)
    }
    fn write(&mut self, path: &str, data: &[u8]) -> Result<(), String> {
        if !self.caps.fs {
            return Err("sem capability fs".into());
        }
        sora_sdk::fs::write(path, data)
    }
    fn list(&self, path: &str) -> Result<Vec<DirEntry>, String> {
        if !self.caps.fs {
            return Err("sem capability fs".into());
        }
        Ok(sora_sdk::fs::list(path)?
            .into_iter()
            .map(|e| DirEntry { name: e.name, is_dir: e.is_dir, size: e.size })
            .collect())
    }
    fn mkdir(&mut self, path: &str) -> Result<(), String> {
        if !self.caps.fs {
            return Err("sem capability fs".into());
        }
        sora_sdk::fs::mkdir(path)
    }
    fn remove(&mut self, path: &str) -> Result<(), String> {
        if !self.caps.fs {
            return Err("sem capability fs".into());
        }
        sora_sdk::fs::remove(path)
    }
    fn vfs_list(&self, path: &str) -> Result<Vec<sora_appkit::host::VEntry>, String> {
        if !self.caps.sysinfo {
            return Err("sem capability sysinfo".into());
        }
        sora_sdk::sysinfo::list(path).map(|v| {
            v.into_iter()
                .map(|e| sora_appkit::host::VEntry { name: e.name, is_dir: e.is_dir, size: e.size, mtime: e.mtime })
                .collect()
        })
    }
    fn vfs_volume(&self, path: &str) -> Result<sora_appkit::host::Volume, String> {
        if !self.caps.sysinfo {
            return Err("sem capability sysinfo".into());
        }
        sora_sdk::sysinfo::volume(path)
            .map(|v| sora_appkit::host::Volume { total: v.total, free: v.free, read_only: v.read_only })
    }
    fn vfs_rename(&mut self, from: &str, to: &str) -> Result<(), String> {
        if !self.caps.sysinfo {
            return Err("sem capability sysinfo".into());
        }
        sora_sdk::sysinfo::rename(from, to)
    }
    fn sys_stats(&self) -> sora_appkit::host::Stats {
        if !self.caps.sysinfo {
            return Default::default();
        }
        let s = sora_sdk::sysinfo::stats();
        sora_appkit::host::Stats {
            uptime_ms: s.uptime_ms,
            mem_total: s.mem_total,
            mem_apps: s.mem_apps,
            mem_kernel: s.mem_kernel,
            mem_free: s.mem_free,
            net_rx: s.net_rx,
            net_tx: s.net_tx,
            switches: s.switches,
            cpus: s.cpus,
            cpu_permille: s.cpu_permille,
        }
    }
    fn sys_procs(&self) -> Vec<sora_appkit::host::ProcInfo> {
        if !self.caps.sysinfo {
            return Vec::new();
        }
        sora_sdk::sysinfo::procs()
            .into_iter()
            .map(|p| sora_appkit::host::ProcInfo {
                pid: p.pid,
                name: p.name,
                state: p.state,
                threads: p.threads,
                cpu_permille: p.cpu_permille,
                memory: p.memory,
            })
            .collect()
    }
    fn windows(&self) -> Vec<WinInfo> {
        if !self.caps.wm {
            return Vec::new();
        }
        sora_sdk::wm::windows()
            .into_iter()
            .map(|w| WinInfo { id: w.id, app: w.app, title: w.title, focused: w.focused })
            .collect()
    }
    fn focus(&mut self, id: u32) -> Result<(), String> {
        if !self.caps.wm {
            return Err("sem capability wm".into());
        }
        sora_sdk::wm::focus(id)
    }
    fn system(&self) -> Vec<(String, String)> {
        let i = sora_sdk::host::info();
        let edition = match i.edition {
            sora_sdk::host::Edition::Core => "Core",
            sora_sdk::host::Edition::Linux => "Linux",
        };
        vec![("Edição".into(), edition.into()), ("ABI".into(), i.abi_version)]
    }
    fn apps(&self) -> Vec<String> {
        if !self.caps.proc {
            return Vec::new();
        }
        sora_sdk::proc::list()
    }
    fn spawn(&mut self, app: &str, args: &[String]) -> Result<(), String> {
        if !self.caps.proc {
            return Err("sem capability proc".into());
        }
        let a: Vec<&str> = args.iter().map(String::as_str).collect();
        sora_sdk::proc::spawn(app, &a, &[]).map(|_| ())
    }
    fn pty_open(&mut self, app: &str, args: &[String]) -> Result<(), String> {
        use sora_sdk::{ipc, proc};
        if !self.caps.proc || !self.caps.ipc {
            return Err("sem capability proc/ipc".into());
        }
        // Um programa que já terminou (saídas fechadas) não impede abrir o próximo.
        if self.pty.as_ref().is_some_and(|p| p.out.is_some() || p.err.is_some()) {
            return Err("já há um programa aberto".into());
        }
        if let Some(h) = self.pty.take().and_then(|p| p.stdin) {
            ipc::close(h);
        }
        let (in_a, in_b) = ipc::channel()?;
        let (out_a, out_b) = ipc::channel()?;
        let (err_a, err_b) = ipc::channel()?;
        let a: Vec<&str> = args.iter().map(String::as_str).collect();
        if let Err(e) = proc::spawn_io(app, &a, &[], Some(in_b), Some(out_b), Some(err_b)) {
            for h in [in_a, out_a, err_a] {
                ipc::close(h);
            }
            return Err(e);
        }
        self.pty = Some(Pty { stdin: Some(in_a), out: Some(out_a), err: Some(err_a) });
        Ok(())
    }
    fn pty_write(&mut self, data: &[u8]) -> Result<(), String> {
        let Some(h) = self.pty.as_ref().and_then(|p| p.stdin) else {
            return Err("entrada fechada".into());
        };
        for part in data.chunks(4096) {
            sora_sdk::ipc::send(h, part)?;
        }
        Ok(())
    }
    fn pty_read(&mut self) -> Vec<u8> {
        let mut all = Vec::new();
        let Some(p) = self.pty.as_mut() else { return all };
        for slot in [&mut p.out, &mut p.err] {
            let Some(h) = *slot else { continue };
            loop {
                match sora_sdk::ipc::recv(h, 0) {
                    Ok(Some(d)) => all.extend_from_slice(&d),
                    Ok(None) => break,
                    Err(_) => {
                        sora_sdk::ipc::close(h);
                        *slot = None;
                        break;
                    }
                }
            }
        }
        all
    }
    fn pty_alive(&mut self) -> bool {
        self.pty.as_ref().is_some_and(|p| p.out.is_some() || p.err.is_some())
    }
    fn pty_close_input(&mut self) {
        if let Some(h) = self.pty.as_mut().and_then(|p| p.stdin.take()) {
            sora_sdk::ipc::close(h);
        }
    }
}

fn theme_for(dark: bool) -> Theme {
    if dark { Theme::dark() } else { Theme::light() }
}

fn layout_for(code: &str) -> Layout {
    if code == "br-abnt2" { Layout::BrAbnt2 } else { Layout::Us }
}

/// Laço de eventos de um app de janela: cria a superfície, desenha, traduz eventos, segue o tema e
/// o layout de teclado das Configurações.
fn run_window<W: Window>(mut win: W, caps: Caps) -> Result<(), String> {
    let (mut w, mut h) = win.size();
    let mut surface = Surface::new(&win.title(), w, h)?;
    let mut host = SdkHost { caps, prefs: RefCell::new(Prefs::default()), pty: None };
    host.refresh_prefs();
    let mut fonts = Fonts::new();
    let mut state = InputState::default();
    state.set_layout(layout_for(&host.layout()));
    let mut px = surface.buffer();
    // `redraw` recebe o estado do quadro (superfície, pixels e tamanho) para o `resize` poder trocá-lo.
    let redraw = |win: &mut W, host: &SdkHost, fonts: &mut Fonts, surface: &Surface, px: &mut Vec<u8>, w: u32, h: u32| -> Result<(), String> {
        let theme = theme_for(host.dark());
        let mut cv = Canvas::new(px, w, h);
        win.draw(&mut cv, fonts, &theme, host);
        surface.present(px, &[])
    };
    win.start(&mut host);
    redraw(&mut win, &host, &mut fonts, &surface, &mut px, w, h)?;
    let mut last_tick = host.monotonic_ms();
    let mut last_prefs = last_tick;
    loop {
        let timeout = win.tick_ms().map_or(1000, |t| t.clamp(10, 1000));
        let ev = input::wait(timeout);
        let mut flow = Flow::Idle;
        if let Some(ev) = ev {
            let mapped: Vec<Input> = match ev.kind {
                // A janela mudou de tamanho: a superfície acompanha e o app refaz o layout.
                EventKind::Resize => {
                    let (nw, nh) = (ev.x.max(1) as u32, ev.y.max(1) as u32);
                    if (nw, nh) != (w, h)
                        && let Ok(buf) = surface.resize(nw, nh)
                    {
                        px = buf;
                        w = nw;
                        h = nh;
                        win.resize(w, h);
                        flow = Flow::Redraw;
                    }
                    Vec::new()
                }
                EventKind::Scroll => vec![Input::Scroll { dx: ev.x, dy: ev.y }],
                EventKind::KeyDown => state.key(ev.code, true),
                EventKind::KeyUp => state.key(ev.code, false),
                EventKind::PointerMove => vec![Input::PointerMove { x: ev.x, y: ev.y }],
                EventKind::PointerDown => vec![Input::PointerDown { x: ev.x, y: ev.y, button: ev.code }],
                EventKind::PointerUp => vec![Input::PointerUp { x: ev.x, y: ev.y, button: ev.code }],
                EventKind::Close => vec![Input::Close],
            };
            for i in mapped {
                match win.event(i, &mut host) {
                    Flow::Quit => return Ok(()),
                    Flow::Redraw => flow = Flow::Redraw,
                    Flow::Idle => {}
                }
            }
        }
        // Mudou o layout (por exemplo nas Configurações desta mesma janela): vale já.
        if layout_for(&host.layout()) != state.layout() {
            state.set_layout(layout_for(&host.layout()));
        }
        let now = host.monotonic_ms();
        // Preferências mudam em outro app: confere de segundo em segundo.
        if caps.settings && now.saturating_sub(last_prefs) >= 1000 {
            last_prefs = now;
            let before = host.prefs.borrow().clone();
            host.refresh_prefs();
            let after = host.prefs.borrow().clone();
            if before.layout != after.layout {
                state.set_layout(layout_for(&after.layout));
            }
            if before.dark != after.dark || before.utc_offset_min != after.utc_offset_min || before.clock_24h != after.clock_24h || before.language != after.language {
                flow = Flow::Redraw;
            }
        }
        if let Some(t) = win.tick_ms()
            && now.wrapping_sub(last_tick) >= u64::from(t)
        {
            last_tick = now;
            if flow == Flow::Idle {
                flow = win.tick(&mut host);
            }
        }
        match flow {
            Flow::Quit => return Ok(()),
            Flow::Redraw => redraw(&mut win, &host, &mut fonts, &surface, &mut px, w, h)?,
            Flow::Idle => {}
        }
    }
}
