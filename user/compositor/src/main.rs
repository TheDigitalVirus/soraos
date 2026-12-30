//! compositor: the vibeOS desktop. A thin, single-threaded glue around [`sora_wm::Engine`]
//! (window management, decorations, shell, compositing — all pure library code): it owns the
//! display, the input queue and the client connections, and feeds the engine events and time.
//!
//! # Event loop
//! One `wait_many` over: the input queue, the `"compositor"` service listener, one timer,
//! `PRESENT_DONE` while a present is in flight, and every client channel (`READABLE` while
//! the client is under its budgets, `WRITABLE` while its outbox is non-empty, `PEER_CLOSED`).
//! Each iteration drains input, reads a bounded number of messages per client, accepts new
//! clients, advances the engine's timers, renders + presents a frame if one is due and none is
//! in flight, then flushes client events, host actions and cursor changes. Idle = blocked in
//! `wait_many` with the timer at the engine's next deadline (the clock's next minute) or, while
//! the panel is visible, the next status sample (every [`STATUS_PERIOD_MS`]).
//!
//! # Frames
//! Damage-only: the engine returns the region it composited; exactly those rectangles are
//! presented. Nothing is drawn while a present is in flight (the host may still be reading
//! the framebuffer). Frames are paced by the engine (`frame_interval_ms`), and the timer is
//! armed early by the measured host timer lateness (macOS coalesces QEMU timers), so frames
//! land on the 60 Hz grid instead of drifting to ~40 fps.
//!
//! # Boot options and rights
//! See [`options::Options`]; init passes the kernel command line as arguments. Startup
//! handles (from init): the display, the input queue and — for power off / reboot from the
//! shell menu — a duplicate of the root resource.

#![no_std]
#![no_main]

extern crate alloc;

mod clients;
mod gate;
mod input;
mod intro;
mod net;
mod options;
mod prefs;
mod sound;
mod wallload;

use alloc::boxed::Box;
use alloc::vec::Vec;

use sora_gfx::{Canvas, Font, Size};
use sora_proto::Request;
use sora_rt::abi::{WaitItem, limits, obj, signals};
use sora_rt::display::{self, Display, Framebuffer};
use sora_rt::handle::{wait_item, wait_many};
use sora_rt::input::{InputEvent, InputQueue};
use sora_rt::process::{self, Command};
use sora_rt::service::{self, Listener};
use sora_rt::sysinfo::{self, Timer};
use sora_rt::time::{Duration, Instant};
use sora_rt::{Error, Handle, println};
use sora_wm::{Config, Engine, HostAction, Status};

use clients::{Buffer, Client, Memory};
use options::Options;

sora_rt::entry!(main);

/// Status (CPU, memory) sampling period while the panel is visible.
const STATUS_PERIOD_MS: u64 = 2000;
/// Fixed wait items before the client channels: input, listener, timer, display.
const FIXED_ITEMS: usize = 4;
/// Clients the glue serves: one wait slot each, within the kernel's `wait_many` limit (the last
/// four are the threads of the wallpaper and of the sound, the net watch, and what a password
/// screen is waiting for).
const MAX_CLIENTS: usize = limits::WAIT_MANY_MAX - FIXED_ITEMS - 4;
/// The settings app, as `apps.conf` names it (its grants go by this).
const SETTINGS: &str = "/bin/settings";
/// How long the first frame waits for a wallpaper that is not ready (the boot animation, or its
/// last frame, is on the screen meanwhile); after that it starts on a plain colour and the
/// wallpaper fades in.
const WALLPAPER_WAIT_MS: u64 = 250;

fn ms(ns: u64) -> u64 {
    ns / 1_000_000
}

fn load_font(path: &str) -> Option<&'static Font<'static>> {
    let bytes = sora_rt::fs::map_static(path).ok()?;
    sora_ui::leak_font(bytes)
}

/// CPU load from the kernel's per-CPU idle counters.
#[derive(Default)]
struct Sampler {
    idle_ns: u64,
    at_ns: u64,
    /// `perfpanel`: this sample is offset.
    flip: bool,
}

impl Sampler {
    fn sample(&mut self) -> Option<Status> {
        let s = sysinfo::system().ok()?;
        let n = (s.cpu_count as usize).clamp(1, s.idle_ns.len());
        let idle: u64 = s.idle_ns[..n].iter().sum();
        let (di, dt) = (
            idle.saturating_sub(self.idle_ns),
            s.uptime_ns.saturating_sub(self.at_ns),
        );
        self.idle_ns = idle;
        self.at_ns = s.uptime_ns;
        let total = dt.saturating_mul(n as u64).max(1);
        let cpu = 100u64.saturating_sub(di.min(total) * 100 / total) as u8;
        Some(Status {
            cpu,
            mem_used: s.total_ram.saturating_sub(s.free_ram) / 1024,
            mem_total: s.total_ram / 1024,
        })
    }
}

/// Frame-time and latency statistics (logged with the `perf` option).
#[derive(Default)]
struct Perf {
    frames: u32,
    render_ns: u64,
    render_max: u64,
    present_ns: u64,
    pixels: u64,
    window_start: u64,
    /// Kernel time of a key press whose effect has not been presented yet, and the engine's
    /// commit count then.
    key_pending: Option<(u64, u64)>,
    key_lat: Vec<u64>,
}

/// `perf`: a theme switch requested by a client, timed until every window has been
/// repainted by its client and that frame is on screen.
struct ThemeProbe {
    t0: u64,
    windows: usize,
    /// Clients with a window that have not committed since the switch.
    waiting: Vec<sora_wm::ClientId>,
    /// The frame showing the last repaint is being presented.
    presenting: bool,
}

struct Compositor {
    opts: Options,
    eng: Engine,
    store: prefs::Store,
    theme_probe: Option<ThemeProbe>,
    display: Display,
    input: InputQueue,
    fb: Framebuffer,
    listener: Listener,
    timer: Timer,
    root: Option<Handle>,
    /// init's service control, as a launcher holds it (handed on to `services` apps).
    services: Option<Handle>,
    /// Capabilities `apps.conf` grants to launched commands.
    grants: Vec<options::Grant>,
    clients: Vec<Client>,
    decoder: input::Decoder,
    wall: wallload::Loader,
    /// Its place in `items` while a wallpaper is being made.
    wall_item: Option<usize>,
    sound: sound::Sound,
    sound_item: Option<usize>,
    net: net::Network,
    net_item: Option<usize>,
    gate: gate::Gatekeeper,
    gate_item: Option<usize>,
    /// The session or the greeter is over: what `main` returns.
    exit: Option<i32>,
    /// Present in flight: (start ns, includes a commit made after a key press).
    in_flight: Option<(u64, bool)>,
    late_ema: u64,
    sampler: Sampler,
    next_status: u64,
    next_clock_sync: u64,
    perf: Perf,
    // Reused buffers (no per-frame allocation).
    rects: Vec<display::Rect>,
    items: Vec<WaitItem>,
    evs: Box<[InputEvent; 256]>,
    msg: Vec<u8>,
    hs: Vec<Handle>,
    raw: Vec<u32>,
    enc: Vec<u8>,
    enc_h: Vec<u32>,
    cursor: Box<[u32; 64 * 64]>,
    first_frame: bool,
    start_ns: u64,
    /// Last logged window list and launcher / switcher state (`wmlog`).
    wm_seen: (Vec<sora_wm::WindowInfo>, bool, bool),
}

fn main() -> i32 {
    let start_ns = Instant::now().as_nanos();
    let mut opts = Options::parse(process::args().skip(1));
    let (Some(display), Some(input)) = (Display::take_startup(), InputQueue::take_startup()) else {
        println!("compositor: needs the display and input handles");
        return 1;
    };
    let root = process::take_startup_handle_of_type(obj::RESOURCE);
    if let Some(i) = root.as_ref().and_then(|r| r.info().ok()) {
        println!("compositor: resource rights {:#x}", i.rights);
    }
    // init's service control (`sora_rt::initctl`), handed on to `services` apps only.
    let services = sora_rt::initctl::take_startup_for_launcher();
    let info = match display.info() {
        Ok(i) => i,
        Err(e) => {
            println!("compositor: display info: {:?}", e);
            return 1;
        }
    };
    // A plain framebuffer has no hardware cursor (draw it) and may have a fixed mode.
    opts.sw_cursor |= info.flags & sora_rt::abi::display::FLAG_NO_HW_CURSOR != 0;
    let fixed = info.flags & sora_rt::abi::display::FLAG_FIXED_MODE != 0;
    let fonts = match (
        load_font("/fonts/Lato-Regular.ttf"),
        load_font("/fonts/Lato-Light.ttf"),
        load_font("/fonts/SourceCodePro-Regular.ttf"),
    ) {
        (Some(ui), Some(light), Some(mono)) => sora_ui::Fonts { ui, light, mono },
        _ => {
            println!("compositor: cannot load the fonts in /fonts");
            return 1;
        }
    };
    let t_setup = Instant::now().as_nanos();
    let (apps, grants) = options::load_apps();
    let (settings, store) = prefs::load(process::args().skip(1));
    // A persisted (or `res=`) mode other than the boot mode: switch before the first frame.
    let boot = sora_proto::Resolution::new(info.width as u16, info.height as u16);
    let mut screen = Size::new(info.width as i32, info.height as i32);
    let want = settings.resolution;
    if want.width > 0 && want != boot {
        if fixed {
            println!(
                "compositor: resolution {} not offered (fixed mode), keeping {}",
                want, boot
            );
        } else if sora_proto::resolution_allowed(want, boot, boot) {
            match display.set_mode(want.width as u32, want.height as u32) {
                Ok(()) => screen = Size::new(want.width as i32, want.height as i32),
                Err(e) => println!(
                    "compositor: cannot switch to {}: {:?}, keeping {}",
                    want, e, boot
                ),
            }
        } else {
            println!(
                "compositor: resolution {} not offered, keeping {}",
                want, boot
            );
        }
    }
    // A greeter takes no programs, and is not where they look for a desktop.
    let service = match sora_rt::env::var("GREETER") {
        Some(_) => "greeter",
        None => "compositor",
    };
    let listener = match service::register(service) {
        Ok(l) => l,
        Err(e) => {
            println!("compositor: cannot register the service: {:?}", e);
            return 1;
        }
    };
    let Ok(timer) = Timer::create() else {
        println!("compositor: no timer");
        return 1;
    };
    let cfg = Config {
        screen,
        scale: settings.scale,
        boot_screen: Some(Size::new(info.width as i32, info.height as i32)),
        fixed_resolution: fixed,
        dark: settings.dark,
        layout: sora_wm::Layout::from_code(&settings.layout).unwrap_or_default(),
        reduce_motion: settings.reduce_motion,
        software_cursor: opts.sw_cursor,
        tz_minutes: settings.tz_minutes,
        clock_24h: settings.clock_24h,
        wallpaper: settings.wallpaper.clone(),
        wallpaper_minutes: settings.wallpaper_minutes,
        volume: settings.volume,
        muted: settings.muted,
        apps,
        ..Config::default()
    };
    let napps = cfg.apps.len();
    let mut eng = Engine::new(cfg, fonts);
    let gate = gate::Gatekeeper::start(&mut eng);
    // The wallpaper is made while the rest starts.
    let mut wall = wallload::Loader::default();
    let mut made = None;
    while let Some(a) = eng.next_action() {
        if let HostAction::LoadWallpaper { name, size, dark } = a {
            made = wall.request(name, size, dark);
        }
    }
    let t_engine = Instant::now().as_nanos();
    println!(
        "compositor: {}x{}, {} apps, layout {}, {} theme, tz {:+} min, scale {} %{}{}{} (setup {} us, engine {} us)",
        screen.w,
        screen.h,
        napps,
        eng.layout().short_name(),
        if settings.dark { "dark" } else { "light" },
        settings.tz_minutes,
        eng.scale().percent(),
        if opts.sw_cursor {
            ", software cursor"
        } else {
            ""
        },
        if fixed { ", fixed mode" } else { "" },
        if root.is_some() {
            ""
        } else {
            ", no power control"
        },
        (t_setup - start_ns) / 1000,
        (t_engine - t_setup) / 1000,
    );
    let animate = !opts.no_splash && !settings.reduce_motion;
    let mut wallpaper = || {
        if wall.wait(Duration::from_millis(WALLPAPER_WAIT_MS)) {
            made = wall.take_done()[0].take();
        }
    };
    if !animate {
        wallpaper();
    }
    // Mapped last: the kernel's part of the boot animation plays until someone takes the screen.
    let mut fb = match display.map_framebuffer() {
        Ok(f) => f,
        Err(e) => {
            println!("compositor: cannot map the framebuffer: {:?}", e);
            return 1;
        }
    };
    if animate {
        // The wallpaper's thread works meanwhile.
        intro::play(&display, &input, &mut fb, &fonts);
        wallpaper();
    }
    let mut c = Compositor {
        opts,
        eng,
        store,
        theme_probe: None,
        display,
        input,
        fb,
        listener,
        timer,
        root,
        services,
        grants,
        clients: Vec::new(),
        decoder: input::Decoder::default(),
        wall,
        wall_item: None,
        sound: sound::Sound::look(),
        sound_item: None,
        net: net::Network::watch(),
        net_item: None,
        gate,
        gate_item: None,
        exit: None,
        in_flight: None,
        late_ema: 0,
        sampler: Sampler::default(),
        next_status: 0,
        next_clock_sync: 0,
        perf: Perf::default(),
        rects: Vec::with_capacity(32),
        items: Vec::with_capacity(limits::WAIT_MANY_MAX),
        evs: Box::new([InputEvent::default(); 256]),
        msg: Vec::with_capacity(512),
        hs: Vec::with_capacity(4),
        raw: Vec::with_capacity(4),
        enc: Vec::with_capacity(256),
        enc_h: Vec::new(),
        cursor: Box::new([0; 64 * 64]),
        first_frame: true,
        start_ns,
        wm_seen: (Vec::new(), false, false),
    };
    if let Some(d) = made {
        c.wallpaper_made(d, 0);
    }
    c.set_volume();
    c.read_network();
    c.setup_cursor();
    c.run()
}

impl Compositor {
    /// Tells the panel how the network is.
    fn read_network(&mut self) {
        if let Some(s) = self.net.read() {
            self.eng.set_network(s);
        }
    }

    fn setup_cursor(&mut self) {
        // Start where the pointer really is (after a restart it is not the screen centre).
        if let Ok(i) = self.display.info()
            && (0..i.width as i32).contains(&i.cursor_x)
            && (0..i.height as i32).contains(&i.cursor_y)
            && (i.cursor_x, i.cursor_y) != (0, 0)
        {
            self.eng.pointer_motion(0, i.cursor_x, i.cursor_y);
        }
        let p = self.eng.pointer();
        let _ = self.display.move_cursor(p.x, p.y);
        if self.opts.sw_cursor {
            let _ = self.display.hide_cursor();
            let _ = self.display.track_cursor(false);
            let _ = self.eng.take_cursor();
        } else {
            let _ = self.display.track_cursor(true);
        }
    }

    fn run(&mut self) -> i32 {
        loop {
            let (now_ns, now) = self.now();
            self.periodic(now);
            self.eng.tick(now);
            self.frame(now);
            self.flush_outputs(now);
            if let Some(code) = self.exit {
                return code;
            }
            let requested = self.arm_timer(now_ns);
            if let Err(e) = self.wait() {
                println!("compositor: wait failed: {:?}", e);
                return 1;
            }
            if self.items[2].observed & signals::SIGNALED != 0
                && let Some(req) = requested
            {
                let late = Instant::now().as_nanos().saturating_sub(req);
                self.late_ema = ((self.late_ema * 7 + late.min(8_000_000)) / 8).min(8_000_000);
            }
            self.dispatch();
        }
    }

    /// The time in ns, and the engine's time in ms. The latter runs ahead by the measured
    /// host timer lateness: the timer is armed that much early, and a wake-up that early must
    /// count as on time (or the loop would spin until the deadline really passes).
    fn now(&self) -> (u64, u64) {
        let ns = Instant::now().as_nanos();
        (ns, ms(ns + self.late_ema) + 1)
    }

    /// Wall clock re-sync (minute granularity) and status samples.
    fn periodic(&mut self, now: u64) {
        if now >= self.next_clock_sync {
            let local = sora_rt::time::wall_clock_ns()
                .ok()
                .map(|ns| (ns / 1_000_000) as i64 + self.eng.timezone() as i64 * 60_000);
            self.eng.set_wall_clock(now, local);
            self.next_clock_sync = now + 60_000;
        }
        if now >= self.next_status && self.eng.panel_visible() {
            if let Some(mut s) = self.sampler.sample() {
                if self.opts.perf_panel {
                    self.sampler.flip = !self.sampler.flip;
                    if self.sampler.flip {
                        s.cpu = (s.cpu + 37) % 100;
                    }
                }
                self.eng.set_status(s);
            }
            self.next_status = now + STATUS_PERIOD_MS;
        }
        self.store.tick(now);
    }

    /// Renders and presents a frame if one is due and the previous one has completed.
    fn frame(&mut self, now: u64) {
        if self.in_flight.is_some() || !self.eng.frame_due(now) {
            return;
        }
        // Does this frame show a client's answer to the pending key press?
        let key = self
            .perf
            .key_pending
            .is_some_and(|(_, c)| self.eng.stats().commits > c);
        let t0 = Instant::now().as_nanos();
        let (w, h, stride) = (
            self.fb.width() as i32,
            self.fb.height() as i32,
            self.fb.stride(),
        );
        let Some(mut canvas) = Canvas::new(self.fb.pixels(), w, h, stride) else {
            return;
        };
        let damage = self.eng.render(now, &mut canvas);
        let t1 = Instant::now().as_nanos();
        for c in &mut self.clients {
            c.commits = 0;
        }
        self.rects.clear();
        for r in damage.iter() {
            let r = r.intersect(&sora_gfx::Rect::new(0, 0, w, h));
            if !r.is_empty() {
                self.rects.push(display::Rect::new(
                    r.x as u32, r.y as u32, r.w as u32, r.h as u32,
                ));
            }
        }
        if self.rects.is_empty() {
            return;
        }
        if let Some(p) = &mut self.theme_probe
            && p.waiting.is_empty()
        {
            p.presenting = true;
        }
        match self.display.present(&self.rects) {
            Ok(_) => self.in_flight = Some((t1, key)),
            Err(e) => println!("compositor: present failed: {:?}", e),
        }
        // Only settled states (no animation in progress).
        if self.opts.wmlog && !self.eng.wants_frame() {
            self.log_windows();
        }
        if self.opts.perf {
            let p = &mut self.perf;
            p.frames += 1;
            p.render_ns += t1 - t0;
            p.render_max = p.render_max.max(t1 - t0);
            p.pixels += damage.area();
        }
    }

    /// Arms the timer for the earliest deadline; returns it (ns) if any.
    fn arm_timer(&mut self, now_ns: u64) -> Option<u64> {
        let mut deadline = self
            .eng
            .next_deadline()
            .map(|t| t.saturating_mul(1_000_000));
        if self.eng.panel_visible() {
            let s = self.next_status * 1_000_000;
            deadline = Some(deadline.map_or(s, |d| d.min(s)));
        }
        if let Some(t) = self.store.deadline() {
            let s = t.saturating_mul(1_000_000);
            deadline = Some(deadline.map_or(s, |d| d.min(s)));
        }
        if self.opts.perf && self.perf.frames > 0 {
            let s = self.perf.window_start + 2_000_000_000;
            deadline = Some(deadline.map_or(s, |d| d.min(s)));
        }
        if let Some(s) = self.gate.deadline() {
            deadline = Some(deadline.map_or(s, |d| d.min(s)));
        }
        let d = deadline.map(|d| d.saturating_sub(self.late_ema).max(now_ns));
        let _ = self.timer.set(d.map(Instant::from_nanos));
        d
    }

    fn wait(&mut self) -> Result<usize, Error> {
        self.items.clear();
        self.items.push(wait_item(&self.input, signals::READABLE));
        self.items
            .push(wait_item(&self.listener, signals::READABLE));
        self.items.push(wait_item(&self.timer, signals::SIGNALED));
        // PRESENT_DONE is level-triggered (asserted while idle): wait for it only in flight.
        let ds = if self.in_flight.is_some() {
            signals::PRESENT_DONE
        } else {
            0
        };
        self.items.push(wait_item(&self.display, ds));
        for c in &self.clients {
            let mut s = signals::PEER_CLOSED;
            if c.readable() {
                s |= signals::READABLE;
            }
            if !c.outbox.is_empty() {
                s |= signals::WRITABLE;
            }
            self.items.push(wait_item(&c.ch, s));
        }
        self.wall_item = self.wall.handle().map(|h| {
            self.items.push(wait_item(h, signals::TERMINATED));
            self.items.len() - 1
        });
        self.sound_item = self.sound.handle().map(|h| {
            self.items.push(wait_item(h, signals::TERMINATED));
            self.items.len() - 1
        });
        self.net_item = self.net.handle().map(|h| {
            self.items.push(wait_item(h, sora_rt::net::Watch::SIGNAL));
            self.items.len() - 1
        });
        self.gate_item = self.gate.waiting().map(|(h, s)| {
            self.items.push(wait_item(h, s));
            self.items.len() - 1
        });
        wait_many(&mut self.items, None)
    }

    /// Handles everything the wait reported.
    fn dispatch(&mut self) {
        let (_, now) = self.now();
        if self.items[3].observed & signals::PRESENT_DONE != 0
            && let Some((t, key)) = self.in_flight.take()
        {
            let done = Instant::now().as_nanos();
            self.perf.present_ns += done - t;
            if key && let Some((k, _)) = self.perf.key_pending.take() {
                self.perf.key_lat.push(done.saturating_sub(k));
            }
            if let Some(p) = self.theme_probe.take_if(|p| p.presenting) {
                println!(
                    "compositor: perf theme switch: {} clients repainted, on screen in {} us",
                    p.windows,
                    (done - p.t0) / 1000
                );
            }
            if self.first_frame {
                self.first_frame = false;
                println!(
                    "compositor: ready, first frame on screen at {} ms uptime ({} ms after start)",
                    done / 1_000_000,
                    (done - self.start_ns) / 1_000_000
                );
            }
        }
        if self.items[0].observed & signals::READABLE != 0 {
            // Bounded: at most 4 batches per iteration, the rest waits for the next one.
            for _ in 0..4 {
                match self.input.read(&mut self.evs[..]) {
                    Ok(0) | Err(_) => break,
                    Ok(n) => {
                        self.decoder.feed(&mut self.eng, now, &self.evs[..n]);
                    }
                }
            }
            if self.decoder.debug_chord && self.opts.debug_keys {
                println!("compositor: debug chord, crashing on purpose");
                panic!("debug chord");
            }
            self.decoder.debug_chord = false;
            if self.decoder.last_key_ns != 0 {
                self.perf.key_pending = Some((self.decoder.last_key_ns, self.eng.stats().commits));
                self.decoder.last_key_ns = 0;
            }
        }
        for k in 0..self.clients.len() {
            let obs = self.items.get(FIXED_ITEMS + k).map_or(0, |i| i.observed);
            if obs & signals::WRITABLE != 0 {
                self.clients[k].flush();
            }
            if obs & signals::READABLE != 0 {
                self.read_client(k, now);
            } else if obs & signals::PEER_CLOSED != 0 {
                self.clients[k].dead = true;
            }
        }
        if self
            .wall_item
            .is_some_and(|i| self.items[i].observed & signals::TERMINATED != 0)
        {
            for d in self.wall.take_done().into_iter().flatten() {
                self.wallpaper_made(d, now);
            }
        }
        if self
            .sound_item
            .is_some_and(|i| self.items[i].observed & signals::TERMINATED != 0)
        {
            let found = self.sound.found();
            self.eng.set_sound(found);
        }
        if self
            .net_item
            .is_some_and(|i| self.items[i].observed & sora_rt::net::Watch::SIGNAL != 0)
        {
            self.read_network();
        }
        // `observed` has every signal the object shows, asked for or not.
        if self
            .gate_item
            .is_some_and(|i| self.items[i].observed & self.items[i].signals != 0)
            && self.gate.ready(&mut self.eng)
        {
            self.store.flush_now();
            self.exit = Some(0);
        }
        // As early as the timer is armed.
        let late = Instant::now().as_nanos() + self.late_ema;
        self.gate.give_up(&mut self.eng, late);
        if self.items[1].observed & signals::READABLE != 0 {
            self.accept();
        }
        self.reap(now);
    }

    fn read_client(&mut self, k: usize, now: u64) {
        for _ in 0..clients::READ_BUDGET {
            if !self.clients[k].readable() {
                return;
            }
            match self.clients[k].ch.read(&mut self.msg, &mut self.hs) {
                Ok(()) => {}
                Err(Error::SHOULD_WAIT) => return,
                Err(_) => {
                    // PEER_CLOSED (and drained) or a broken channel.
                    self.clients[k].dead = true;
                    return;
                }
            }
            let id = self.clients[k].id;
            self.raw.clear();
            self.raw.extend(self.hs.iter().map(|h| h.raw()));
            match Request::decode(&self.msg, &self.raw) {
                Ok(Request::AttachBuffer {
                    window,
                    buffer,
                    width,
                    height,
                    stride,
                }) => {
                    let (b, ok) = Buffer::attach(self.hs.remove(0), width, height, stride);
                    self.clients[k].buffers.push(b);
                    // An unusable buffer (not a VMO, smaller than declared) is made invalid so
                    // the engine rejects it (BadValue, then ReleaseBuffer closes our handle).
                    let (width, height, stride) = if ok {
                        (width, height, stride)
                    } else {
                        (0, 0, 0)
                    };
                    let req = Request::AttachBuffer {
                        window,
                        buffer,
                        width,
                        height,
                        stride,
                    };
                    let mem = Memory(&self.clients);
                    self.eng.client_request(now, id, req, &mem);
                }
                Ok(req) => {
                    if matches!(req, Request::Commit { .. }) {
                        self.clients[k].commits += 1;
                        if let Some(p) = &mut self.theme_probe {
                            p.waiting.retain(|c| *c != id);
                        }
                    }
                    if self.opts.perf
                        && let Request::SetSetting {
                            setting: sora_proto::Setting::Dark(_),
                        } = req
                    {
                        let mut waiting = Vec::new();
                        for w in self.eng.windows() {
                            if !waiting.contains(&w.client) {
                                waiting.push(w.client);
                            }
                        }
                        self.theme_probe = Some(ThemeProbe {
                            t0: Instant::now().as_nanos(),
                            windows: waiting.len(),
                            waiting,
                            presenting: false,
                        });
                    }
                    let mem = Memory(&self.clients);
                    self.eng.client_request(now, id, req, &mem);
                }
                Err(_) => {
                    // Malformed: our handles close here; the engine reports and counts it.
                    self.hs.clear();
                    self.eng
                        .client_message(now, id, &[], &[], &sora_wm::NoMemory);
                }
            }
            self.hs.clear();
        }
    }

    fn accept(&mut self) {
        for _ in 0..8 {
            let (ch, peer) = match self.listener.try_accept_peer() {
                Ok(x) => x,
                Err(_) => return,
            };
            let pid = peer.pid;
            if self.gate.is_greeter() {
                continue;
            }
            // What one person types and copies is not for another's programs, root's included.
            if process::whoami().is_ok_and(|me| me.uid != peer.uid) {
                println!("compositor: refused a client of another user (pid {pid})");
                continue;
            }
            if self.clients.len() >= MAX_CLIENTS {
                println!("compositor: too many clients, refusing pid {}", pid);
                continue;
            }
            match self.eng.client_connected() {
                Some(id) => self.clients.push(Client::new(id, ch, pid)),
                None => println!("compositor: engine refused pid {}", pid),
            }
        }
    }

    /// Drops dead clients (their windows close with the engine's animation).
    fn reap(&mut self, now: u64) {
        let mut k = 0;
        while k < self.clients.len() {
            if self.clients[k].dead {
                let c = self.clients.remove(k);
                self.eng.client_disconnected(now, c.id);
            } else {
                k += 1;
            }
        }
    }

    /// The volume as it was chosen.
    fn set_volume(&mut self) {
        let s = self.eng.settings();
        self.sound.set(self.root.as_ref(), s.volume, s.muted);
    }

    /// Gives a finished wallpaper to the engine. A picture of the slideshow that cannot be read
    /// is passed over.
    fn wallpaper_made(&mut self, d: wallload::Done, now: u64) {
        let name = sora_proto::wallpaper_picture(&d.name).unwrap_or(&d.name);
        match d.made {
            Ok(s) => {
                let used = self
                    .eng
                    .wallpaper_loaded(now, &d.name, d.size, d.dark, Some(s));
                println!(
                    "compositor: wallpaper {} {}x{}{}{} in {} ms{}",
                    name,
                    d.size.w,
                    d.size.h,
                    if d.dark { " dark" } else { "" },
                    match d.bytes {
                        0 => alloc::string::String::new(),
                        n => alloc::format!(" ({} KiB)", n.div_ceil(1024)),
                    },
                    d.ms,
                    if used { "" } else { ", no longer wanted" }
                );
            }
            Err(e) => {
                println!("compositor: warning: wallpaper {}: {}", name, e);
                if self
                    .eng
                    .wallpaper_loaded(now, &d.name, d.size, d.dark, None)
                    && self.eng.settings().wallpaper_minutes > 0
                    && let Some(next) = self.wall.next_after(&d.name)
                {
                    self.eng.rotate_wallpaper(&next);
                }
            }
        }
    }

    /// Client events, host actions, cursor.
    fn flush_outputs(&mut self, now: u64) {
        while let Some((id, ev)) = self.eng.next_event() {
            if ev.encode(&mut self.enc, &mut self.enc_h).is_err() {
                continue;
            }
            if let Some(c) = self.clients.iter_mut().find(|c| c.id == id) {
                c.send(&self.enc);
            }
        }
        while let Some(a) = self.eng.next_action() {
            match a {
                HostAction::ReleaseBuffer { client, buffer } => {
                    if let Some(c) = self.clients.iter_mut().find(|c| c.id == client) {
                        c.release(buffer);
                    }
                }
                HostAction::Disconnect { client } => {
                    if let Some(c) = self.clients.iter_mut().find(|c| c.id == client) {
                        println!(
                            "compositor: disconnecting misbehaving client {} (pid {})",
                            client.0, c.pid
                        );
                        c.dead = true;
                    }
                }
                HostAction::Launch { command } => {
                    let hs = self.grant(&command);
                    launch(&command, hs)
                }
                HostAction::CheckPassword { name, password } => {
                    self.gate.check(&mut self.eng, name, password)
                }
                HostAction::CreateAccount { name, password } => {
                    self.gate.create(&mut self.eng, name, password)
                }
                HostAction::SignOut => {
                    self.store.flush_now();
                    println!("compositor: sign out");
                    self.exit = Some(0);
                }
                HostAction::ScanWifi => self.net.scan(),
                HostAction::NetworkSettings => {
                    let hs = self.grant(SETTINGS);
                    // Its "Network" section.
                    launch("/bin/settings --page 3", hs)
                }
                HostAction::SettingChanged { setting } => {
                    match setting {
                        sora_proto::Setting::Scale(_) => self.log_display(),
                        sora_proto::Setting::Volume(_) | sora_proto::Setting::Muted(_) => {
                            self.set_volume()
                        }
                        _ => {}
                    }
                    self.store.changed(&setting, now)
                }
                HostAction::SetResolution { width, height } => {
                    self.switch_mode(width, height, now);
                }
                HostAction::LoadWallpaper { name, size, dark } => {
                    if let Some(d) = self.wall.request(name, size, dark) {
                        self.wallpaper_made(d, now);
                    }
                }
                HostAction::NextWallpaper { current } => {
                    if let Some(next) = self.wall.next_after(&current) {
                        self.eng.rotate_wallpaper(&next);
                    }
                }
                HostAction::PowerOff | HostAction::Reboot => {
                    let reboot = matches!(a, HostAction::Reboot);
                    self.store.flush_now();
                    println!(
                        "compositor: {}",
                        if reboot { "reboot" } else { "power off" }
                    );
                    match &self.root {
                        Some(r) => {
                            let _ = sysinfo::poweroff(r, reboot);
                        }
                        None => println!("compositor: no root resource, cannot power off"),
                    }
                }
            }
        }
        // Clients that died while being written to.
        if self.clients.iter().any(|c| c.dead) {
            self.reap(now);
        }
        self.gate.say(&self.eng);
        if let Some(c) = self.eng.take_cursor() {
            self.upload_cursor(c);
        }
        if self.opts.perf {
            self.perf_log();
        }
    }

    /// Logs the display mode and UI scale (startup line style; tests read it).
    fn log_display(&self) {
        let s = self.eng.screen_size();
        println!(
            "compositor: display {}x{} scale {} %",
            s.w,
            s.h,
            self.eng.scale().percent()
        );
    }

    /// Switches the display to `w × h` (asked for by the user through the settings): waits
    /// for an in-flight present, sets the mode, maps the new framebuffer (dropping the old
    /// mapping) and re-lays out the desktop; the pointer keeps its relative position. If the
    /// switch fails the desktop stays in its mode and clients are told so.
    fn switch_mode(&mut self, w: u32, h: u32, now: u64) {
        let old = self.eng.screen_size();
        if self.in_flight.take().is_some() {
            // The host may still be reading the old framebuffer.
            let _ = self
                .display
                .wait_present_done(Some(Instant::after(Duration::from_millis(500))));
        }
        let t0 = Instant::now().as_nanos();
        let r = self
            .display
            .set_mode(w, h)
            .and_then(|_| self.display.map_framebuffer());
        match r {
            Ok(fb) => {
                // The old mapping is unmapped here.
                self.fb = fb;
                let size = Size::new(self.fb.width() as i32, self.fb.height() as i32);
                let p = self.eng.pointer();
                self.eng.resolution_changed(size);
                let (x, y) = (
                    (p.x as i64 * size.w as i64 / old.w.max(1) as i64) as i32,
                    (p.y as i64 * size.h as i64 / old.h.max(1) as i64) as i32,
                );
                self.eng.pointer_motion(now, x, y);
                let p = self.eng.pointer();
                let _ = self.display.move_cursor(p.x, p.y);
                println!(
                    "compositor: mode {}x{} in {} us",
                    size.w,
                    size.h,
                    (Instant::now().as_nanos() - t0) / 1000
                );
                self.log_display();
            }
            Err(e) => {
                println!(
                    "compositor: cannot switch to {}x{}: {:?}, staying at {}x{}",
                    w, h, e, old.w, old.h
                );
                if self.fb.mode_serial() != self.display.info().map_or(0, |i| i.mode_serial) {
                    // The mode changed but mapping failed: there is no way back; stay up
                    // with the old mapping (not shown) rather than crash.
                    println!("compositor: framebuffer lost after a mode switch");
                }
                self.eng.resolution_changed(old);
            }
        }
    }

    /// `wmlog`: prints the window list when it changed (after animations settle).
    fn log_windows(&mut self) {
        let (l, s) = (self.eng.launcher_open(), self.eng.switcher_open());
        let wins = self.eng.windows();
        if wins == self.wm_seen.0 && (l, s) == (self.wm_seen.1, self.wm_seen.2) {
            return;
        }
        println!(
            "compositor: windows {} launcher {} switcher {}",
            wins.len(),
            l as u8,
            s as u8
        );
        for w in &wins {
            let (f, c) = (w.frame, w.content);
            println!(
                "compositor: window c{}w{} {:?} frame {},{} {}x{} content {},{} {}x{} {:?}{}{}{}",
                w.client.0,
                w.id,
                w.title,
                f.x,
                f.y,
                f.w,
                f.h,
                c.x,
                c.y,
                c.w,
                c.h,
                w.mode,
                if w.minimized { " minimized" } else { "" },
                if w.focused { " focused" } else { "" },
                if w.mapped { "" } else { " unmapped" },
            );
        }
        self.wm_seen = (wins, l, s);
    }

    fn upload_cursor(&mut self, kind: Option<sora_wm::CursorKind>) {
        if self.opts.sw_cursor {
            return;
        }
        let Some(kind) = kind else {
            let _ = self.display.hide_cursor();
            return;
        };
        let img = self.eng.cursor_image(kind);
        let n = display::CURSOR_SIZE as usize;
        self.cursor.fill(0);
        let (w, h) = (
            img.width.clamp(0, n as i32) as usize,
            img.height.clamp(0, n as i32) as usize,
        );
        for y in 0..h {
            let src = &img.pixels[y * img.width as usize..][..w];
            self.cursor[y * n..y * n + w].copy_from_slice(src);
        }
        let hx = img.hotspot.x.clamp(0, n as i32 - 1) as u32;
        let hy = img.hotspot.y.clamp(0, n as i32 - 1) as u32;
        if let Err(e) = self.display.set_cursor(&self.cursor[..], hx, hy) {
            println!("compositor: set_cursor: {:?}", e);
        }
    }

    fn perf_log(&mut self) {
        let now = Instant::now().as_nanos();
        let p = &mut self.perf;
        if p.frames == 0 {
            p.window_start = now;
            return;
        }
        let dt = now.saturating_sub(p.window_start);
        if dt < 2_000_000_000 {
            return;
        }
        let f = p.frames as u64;
        let (lat_avg, lat_max) = if p.key_lat.is_empty() {
            (0, 0)
        } else {
            (
                p.key_lat.iter().sum::<u64>() / p.key_lat.len() as u64,
                p.key_lat.iter().copied().max().unwrap_or(0),
            )
        };
        println!(
            "compositor: perf {} frames in {} ms ({} fps), render avg {} us max {} us, present {} us, {} KPix/frame, key-to-photon {} x avg {} us max {} us",
            f,
            dt / 1_000_000,
            f * 1_000_000_000 / dt,
            p.render_ns / f / 1000,
            p.render_max / 1000,
            p.present_ns / f / 1000,
            p.pixels / f / 1000,
            p.key_lat.len(),
            lat_avg / 1000,
            lat_max / 1000
        );
        *p = Perf {
            window_start: now,
            ..Perf::default()
        };
    }
}

// The `process`/`network` grants (BASIC plus these rights) never carry the secret store's.
const _: () = {
    use sora_rt::abi::rights;
    assert!((rights::BASIC | rights::OPEN_PROCESS | rights::NET_ADMIN) & rights::SECRETS == 0);
};

impl Compositor {
    /// The startup handles `apps.conf` grants `command`: a duplicate of the root resource
    /// reduced to what `process`/`network` need (never power off), for `secrets` a separate
    /// duplicate with exactly `BASIC | SECRETS` (so no other right travels with it into the
    /// terminal and the program it runs), and for `services` a write-only duplicate of
    /// init's service-control channel. None for other commands.
    fn grant(&self, command: &str) -> Vec<Handle> {
        use sora_rt::abi::rights;
        let mut out = Vec::new();
        let Some(g) = self.grants.iter().find(|g| g.command == command) else {
            return out;
        };
        // Only what the session itself was given: a person's has no say over the network.
        let have = self
            .root
            .as_ref()
            .and_then(|root| root.info().ok())
            .map_or(0, |i| i.rights);
        let mut r = 0;
        if g.caps & options::caps::PROCESS != 0 {
            r |= rights::OPEN_PROCESS;
        }
        if g.caps & options::caps::NETWORK != 0 {
            r |= rights::NET_ADMIN;
        }
        r &= have;
        if r != 0
            && let Some(h) = self
                .root
                .as_ref()
                .and_then(|root| root.duplicate(rights::BASIC | r).ok())
        {
            out.push(h);
        }
        if g.caps & options::caps::SECRETS != 0
            && let Some(h) = self
                .root
                .as_ref()
                .and_then(|root| root.duplicate(sora_rt::secret::LAUNCH_RIGHTS).ok())
        {
            out.push(h);
        }
        if g.caps & options::caps::SERVICES != 0
            && let Some(h) = self
                .services
                .as_ref()
                .and_then(|s| sora_rt::initctl::duplicate_for_app(s).ok())
        {
            out.push(h);
        }
        out
    }
}

/// Starts an app: `command` is a path followed by whitespace-separated arguments; `caps` are
/// passed as startup handles.
fn launch(command: &str, caps: Vec<Handle>) {
    let mut it = command.split_whitespace();
    let Some(path) = it.next() else { return };
    let t = Instant::now().as_nanos();
    let mut cmd = Command::new(path).args(it);
    for h in caps {
        cmd = cmd.handle(h);
    }
    match cmd.spawn() {
        // The child runs on its own; dropping our handle does not stop it.
        Ok(p) => println!(
            "compositor: launched {} (pid {}) at {} ms",
            command,
            p.pid(),
            t / 1_000_000
        ),
        Err(e) => println!("compositor: cannot launch {}: {:?}", command, e),
    }
}
