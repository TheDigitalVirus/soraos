//! player: plays videos and sound files in a window.
//!
//! `/bin/player [FILE]`; without a file it asks for one. The pictures are decoded by a thread of
//! their own and the sound is given to the device a few seconds ahead (`sora_media`), so this
//! window only shows what is due: it is woken once for each picture, and twice a second for the
//! time. Minimized, only the sound goes on.
//!
//! A click on the picture plays and pauses, a double click fills the screen: then the controls lie
//! over the picture, and go away with the pointer when it has not moved for a while. Keys: Space
//! plays and pauses, Left and Right go 5 seconds (with Shift a minute), Up and Down change the
//! volume, M is mute, F fills the screen, Ctrl+O opens another file.

#![no_std]
#![no_main]

extern crate alloc;

use alloc::format;
use alloc::string::{String, ToString};
use alloc::sync::Arc;

use sora_app::dialogs::{DialogMsg, Dialogs, FileDialog, MessageBox};
use sora_app::{Context, SourceId, WindowOptions};
use sora_gfx::{Color, Point, Rect, Size, YuvImage, YuvPainter};
use sora_media::{Picture, Player};
use sora_rt::abi::signals;
use sora_rt::audio::UNITY;
use sora_rt::println;
use sora_rt::time::Duration;
use sora_ui::*;

sora_rt::entry!(main);

/// The files it is made for.
const FILES: [&str; 8] = ["mp4", "m4v", "mov", "m4a", "mp3", "flac", "wav", "aac"];

/// While the window fills the screen, the controls go away so long after the pointer last moved.
const HIDE_MS: u64 = 3000;
/// Two clicks are one double click within this time.
const DOUBLE_MS: u64 = 400;

#[derive(Clone)]
enum Msg {
    /// There is another picture to be seen; and now is the moment to draw it.
    Due,
    Frame,
    /// The sound can take more.
    Sound,
    Tick,
    Toggle,
    Seek(f32),
    /// Seconds from here.
    Step(i32),
    Volume(f32),
    Louder(i32),
    Mute,
    Fill,
    Leave,
    Canvas(CanvasEvent),
    /// The pointer has not moved since it was asked for the `n`th time.
    Hide(u32),
    Open,
    Chosen(Option<String>),
    Told,
    Dialog(DialogMsg),
}

impl From<DialogMsg> for Msg {
    fn from(m: DialogMsg) -> Msg {
        Msg::Dialog(m)
    }
}

#[derive(Clone, Copy, Default)]
struct Ids {
    screen: WidgetId,
    /// All that lies over the screen, at the bottom.
    controls: WidgetId,
    /// What is wrong, while there is something to say.
    note: WidgetId,
    /// Play and pause: one of them is shown. The same for the sound.
    play: [WidgetId; 2],
    sound: [WidgetId; 2],
    at: WidgetId,
    place: WidgetId,
    length: WidgetId,
    volume: WidgetId,
}

/// The file that is played.
struct Playing {
    player: Player,
    name: String,
    /// What wakes the window for its pictures, and for its sound until all of it was given.
    due: Option<SourceId>,
    sound: Option<SourceId>,
    /// What is missing of it, as it was told.
    note: Option<String>,
}

struct App {
    cx: Context<Msg>,
    ids: Ids,
    dialogs: Dialogs<Msg>,
    playing: Option<Playing>,
    painter: YuvPainter,
    picture: Option<Arc<Picture>>,
    /// Where it was drawn last.
    place: Option<Rect>,
    /// Pictures shown since the file was opened, until its end was told.
    seen: Option<u32>,
    /// In hundredths.
    volume: u32,
    muted: bool,
    /// The time shown, in seconds, and what wakes the window for it while it goes on.
    shown: Option<u64>,
    tick: Option<SourceId>,
    /// How often the controls were asked for, for [`Msg::Hide`], and when they last were.
    moves: u32,
    moved: u64,
    /// When the picture was last clicked.
    clicked: Option<u64>,
}

fn main() -> i32 {
    let path = sora_rt::process::args().nth(1).map(String::from);
    sora_app::run(
        WindowOptions::new("Player", 640, 420)
            .min_size(500, 200)
            .app("Player", Icon::Play),
        move |ui, cx| App::new(ui, cx, path),
    )
}

/// Seconds as people write them: `4:05`, `1:02:03`.
fn clock(seconds: u64) -> String {
    let (h, m, s) = (seconds / 3600, seconds / 60 % 60, seconds % 60);
    match h {
        0 => format!("{m}:{s:02}"),
        h => format!("{h}:{m:02}:{s:02}"),
    }
}

/// What a file is, in a few words.
fn about(p: &Player) -> String {
    let video = p.video().map(|v| v.size());
    let picture = video.map_or("no picture".into(), |[w, h]| format!("{w} x {h}"));
    let length = p.length().map_or(0.0, |l| l.as_secs_f32());
    let sound = if p.sound().is_some() {
        "with"
    } else {
        "without"
    };
    format!("{picture}, {length:.1} s, {sound} sound")
}

/// The largest place in `room` for something of `size`, with its shape.
fn fit(size: Size, room: Size) -> Rect {
    let (w, h) = (size.w.max(1) as i64, size.h.max(1) as i64);
    let (rw, rh) = (room.w.max(0) as i64, room.h.max(0) as i64);
    let (fw, fh) = match rw * h <= rh * w {
        true => (rw, (rw * h + w / 2) / w),
        false => ((rh * w + h / 2) / h, rh),
    };
    let (x, y) = ((rw - fw) / 2, (rh - fh) / 2);
    Rect::new(x as i32, y as i32, fw as i32, fh as i32)
}

fn image(p: &Picture, turned: u8) -> YuvImage<'_> {
    let planes: [_; 3] = core::array::from_fn(|i| p.plane(i));
    let [w, h] = p.shown.map(|n| n as i32);
    YuvImage {
        planes: planes.map(|(data, ..)| data),
        strides: planes.map(|(_, stride, _)| stride),
        size: Size::new(w, h),
        bt709: p.colours.bt709,
        full: p.colours.full,
        turned,
    }
}

/// What a key does.
fn shortcut(key: Key, m: Modifiers) -> Option<Msg> {
    Some(match key {
        Key::Char('o' | 'O') if m.ctrl => Msg::Open,
        _ if m.ctrl || m.alt => return None,
        Key::Char(' ') => Msg::Toggle,
        Key::Left => Msg::Step(if m.shift { -60 } else { -5 }),
        Key::Right => Msg::Step(if m.shift { 60 } else { 5 }),
        Key::Up => Msg::Louder(5),
        Key::Down => Msg::Louder(-5),
        Key::Char('m' | 'M') => Msg::Mute,
        Key::Char('f' | 'F') => Msg::Fill,
        Key::Escape => Msg::Leave,
        _ => return None,
    })
}

impl App {
    fn new(ui: &mut Ui<Msg>, cx: &Context<Msg>, path: Option<String>) -> App {
        let mut ids = Ids::default();
        ui.build(|b| {
            b.stack().fill().children(|b| build(b, &mut ids));
        });
        ui.on_key(|key, m, _| shortcut(key, m));
        ui.focus(ids.screen);
        let mut app = App {
            cx: cx.clone(),
            ids,
            dialogs: Dialogs::new(),
            playing: None,
            painter: YuvPainter::new(),
            picture: None,
            place: None,
            seen: None,
            volume: 100,
            muted: false,
            shown: None,
            tick: None,
            moves: 0,
            moved: 0,
            clicked: None,
        };
        app.controls(ui);
        match path {
            Some(path) => app.open(ui, &path),
            None => app.ask(ui),
        }
        app
    }

    /// Asks for a file.
    fn ask(&mut self, ui: &mut Ui<Msg>) {
        let d = FileDialog::open().filter("Video and sound", &FILES);
        self.dialogs.file(ui, d, Msg::Chosen);
    }

    fn open(&mut self, ui: &mut Ui<Msg>, path: &str) {
        self.close();
        let name = path.rsplit('/').next().unwrap_or(path);
        let player = match Player::open(path) {
            Ok(p) => p,
            Err(why) => {
                println!("player: {path}: {why}");
                self.controls(ui);
                self.paint(ui, true);
                let text = format!("{name}: {why}.");
                let m = MessageBox::new("This cannot be played", &text).icon(Icon::Warning);
                return self.dialogs.message(ui, m.button("OK"), |_| Msg::Told);
            }
        };
        let cx = &self.cx;
        let due = player.video().and_then(|v| {
            let id = cx.watch(v, signals::SIGNALED, |_| Msg::Due);
            id.ok()
        });
        if let Some(v) = player.video() {
            self.cx.request_size(self.window_for(ui, v.size()));
        }
        ui.set_title(&format!("{name} \u{2014} Player"));
        println!("player: {path}: {}", about(&player));
        self.seen = Some(0);
        self.playing = Some(Playing {
            player,
            name: name.to_string(),
            due,
            sound: None,
            note: None,
        });
        self.loudness();
        self.feed(ui);
        self.controls(ui);
        self.paint(ui, true);
        self.frame(ui);
    }

    /// Leaves the file.
    fn close(&mut self) {
        if let Some(p) = self.playing.take() {
            [p.due, p.sound]
                .into_iter()
                .flatten()
                .for_each(|id| self.cx.cancel(id));
        }
        (self.picture, self.shown) = (None, None);
    }

    /// The size of a window that shows a video as it is, or as large as fits the desktop well.
    fn window_for(&self, ui: &mut Ui<Msg>, video: [usize; 2]) -> Size {
        let screen = self.cx.screen_size();
        let controls = ui.rect(self.ids.controls).h;
        let room = Size::new(screen.w * 4 / 5, screen.h * 3 / 4 - controls);
        let video = Size::new(video[0] as i32, video[1] as i32);
        let size = if video.w <= room.w && video.h <= room.h {
            video
        } else {
            fit(video, room).size()
        };
        Size::new(size.w, size.h + controls)
    }

    /// Gives the sound what it needs, and asks to be woken for more until it has all.
    fn feed(&mut self, ui: &mut Ui<Msg>) {
        let Some(p) = &mut self.playing else { return };
        let more = p.player.pump().unwrap_or(false);
        match (more, p.sound, p.player.sound()) {
            (true, None, Some(track)) => {
                p.sound = self.cx.watch(track, signals::WRITABLE, |_| Msg::Sound).ok();
            }
            (false, Some(id), _) => {
                self.cx.cancel(id);
                p.sound = None;
            }
            _ => {}
        }
        self.note(ui);
    }

    /// Says what cannot be heard or seen, if it is something else than before.
    fn note(&mut self, ui: &mut Ui<Msg>) {
        let note = self.playing.as_ref().and_then(|p| {
            let (sound, video) = (p.player.sound(), p.player.video());
            if let Some(why) = video.and_then(|v| v.failed()) {
                return Some(format!("The picture stopped: {why}."));
            }
            p.player.missing().map(|why| match (sound, video) {
                (_, Some(_)) => format!("Without sound: {why}."),
                (Some(_), None) => format!("Without a picture: {why}."),
                (None, None) => format!("It stopped: {why}."),
            })
        });
        ui.set_visible(self.ids.note, note.is_some());
        if let Some(p) = self.playing.as_mut().filter(|p| p.note != note) {
            let text = note.as_deref().unwrap_or("");
            println!("player: {}: {text}", p.name);
            ui.set_text(self.ids.note, text);
            p.note = note;
        }
    }

    /// Shows the picture that is due, and asks to be told of the next.
    fn frame(&mut self, ui: &mut Ui<Msg>) {
        let Some(p) = &mut self.playing else { return };
        let new = p.player.picture();
        p.player.wait();
        if new.is_some() {
            self.seen = self.seen.map(|n| n + 1);
            self.picture = new;
            self.paint(ui, false);
        }
    }

    /// Where the picture may be: above the controls, or behind them if it fills the screen.
    fn room(&self, ui: &mut Ui<Msg>) -> Size {
        let all = ui.rect(self.ids.screen).size();
        let controls = match self.cx.fullscreen() {
            true => 0,
            false => ui.rect(self.ids.controls).h,
        };
        Size::new(all.w, (all.h - controls).max(0))
    }

    /// Says, the first time a file was played to its end, how that went.
    fn tell_end(&mut self) {
        let video = self.playing.as_ref().and_then(|p| p.player.video());
        if let (Some(seen), Some(v)) = (self.seen.take(), video) {
            let out = v.left_out();
            println!("player: the end: {seen} pictures shown, {out} left out");
        }
    }

    /// Draws the canvas: `all` of it, or only what a new picture changes.
    fn paint(&mut self, ui: &mut Ui<Msg>, all: bool) {
        let room = self.room(ui);
        let (painter, picture) = (&mut self.painter, &self.picture);
        let playing = self.playing.as_ref();
        let video = playing.and_then(|p| p.player.video());
        let (size, turned) = (video.map(|v| v.size()), video.map_or(0, |v| v.turned()));
        let place = size.map(|[w, h]| fit(Size::new(w as i32, h as i32), room));
        let all = all || place != self.place;
        self.place = place;
        let draw = |d: &mut CanvasDraw<'_>| {
            if all {
                d.canvas.clear(Color::BLACK);
            }
            if let (Some(place), Some(p)) = (place, picture) {
                return painter.paint(&mut d.canvas, &image(p, turned), place);
            }
            if !all || video.is_some() {
                return;
            }
            // Only sound, or nothing yet.
            let (icon, text) = match playing {
                Some(p) => (Icon::Volume, p.name.as_str()),
                None => (Icon::Play, "Open a video or a sound file"),
            };
            let (white, dim) = (Color::rgb(0xe6, 0xea, 0xf2), Color::rgb(0x5d, 0x68, 0x80));
            let middle = room.h / 2;
            let around = Rect::new(0, 0, room.w, middle + d.px(24));
            d.icons
                .draw_centered(&mut d.canvas, icon, around, d.theme.px(64), dim);
            let style = TextRole::Heading.style(d.theme, white);
            let most = room.w as f32 - d.pxf(32.0);
            let width = sora_gfx::measure(&style, text).min(most);
            let at = Point::new(((room.w as f32 - width) / 2.0) as i32, middle + d.px(72));
            sora_gfx::draw_text_elided(&mut d.canvas, d.glyphs, &style, at, text, most);
        };
        match place.filter(|_| !all) {
            Some(place) => ui.draw_canvas_in(self.ids.screen, place, draw),
            None => ui.draw_canvas(self.ids.screen, draw),
        }
    }

    /// Shows the controls as things are.
    fn controls(&mut self, ui: &mut Ui<Msg>) {
        let ids = &self.ids;
        let playing = self.playing.as_mut();
        let there = playing.is_some();
        let (runs, seekable) = match playing {
            Some(p) => {
                let runs = !p.player.paused() && !p.player.finished();
                (runs, p.player.length().is_some())
            }
            None => (false, false),
        };
        match self.tick {
            None if runs => self.tick = Some(self.cx.every_visible(500, Msg::Tick)),
            Some(id) if !runs => {
                self.cx.cancel(id);
                self.tick = None;
            }
            _ => {}
        }
        ui.set_visible(ids.play[0], !runs);
        ui.set_visible(ids.play[1], runs);
        ui.set_enabled(ids.play[0], there);
        ui.set_enabled(ids.place, seekable);
        ui.set_visible(ids.sound[0], !self.muted);
        ui.set_visible(ids.sound[1], self.muted);
        ui.set_value(ids.volume, self.volume as f32);
        self.shown = None;
        self.time(ui);
    }

    /// Shows the time, if it is another second than before.
    fn time(&mut self, ui: &mut Ui<Msg>) {
        let (at, length) = match &mut self.playing {
            Some(p) => (p.player.position(), p.player.length()),
            None => (Duration::ZERO, None),
        };
        let part = length.map_or(0.0, |l| at.as_secs_f32() / l.as_secs_f32().max(0.001));
        ui.set_value(self.ids.place, part);
        if self.shown != Some(at.as_secs()) {
            self.shown = Some(at.as_secs());
            ui.set_text(self.ids.at, &clock(at.as_secs()));
            let length = length.map_or(String::new(), |l| clock(l.as_secs()));
            ui.set_text(self.ids.length, &length);
        }
    }

    fn loudness(&self) {
        if let Some(p) = &self.playing {
            // Ears hear the double as a little more only: the steps look alike as squares.
            let v = if self.muted { 0 } else { self.volume };
            let _ = p.player.set_volume(v * v * UNITY / 10_000);
        }
    }

    fn seek(&mut self, ui: &mut Ui<Msg>, to: Duration) {
        if let Some(p) = &mut self.playing {
            let _ = p.player.seek(to);
            self.feed(ui);
            self.frame(ui);
            self.controls(ui);
        }
    }

    fn toggle(&mut self, ui: &mut Ui<Msg>) {
        let Some(p) = &mut self.playing else { return };
        if p.player.finished() {
            let _ = p.player.pause(false);
            return self.seek(ui, Duration::ZERO);
        }
        let on = !p.player.paused();
        let _ = p.player.pause(on);
        self.frame(ui);
        self.controls(ui);
    }

    /// The controls are asked for: they are there, and go away later if the picture fills the
    /// screen.
    fn stir(&mut self, ui: &mut Ui<Msg>) {
        ui.set_visible(self.ids.controls, true);
        ui.set_cursor(self.ids.screen, CursorShape::Default);
        self.moves = self.moves.wrapping_add(1);
        self.moved = self.cx.now_ms();
        if self.cx.fullscreen() {
            ui.after(HIDE_MS, Msg::Hide(self.moves));
        }
    }

    /// The controls were not asked for again since the `n`th time.
    fn hide(&mut self, ui: &mut Ui<Msg>, n: u32) {
        let runs = self.playing.as_ref().is_some_and(|p| !p.player.paused());
        if n != self.moves || !self.cx.fullscreen() || !runs {
            return;
        }
        let controls = ui.rect(self.ids.controls);
        if ui.pointer().is_some_and(|p| controls.contains(p)) {
            return ui.after(HIDE_MS, Msg::Hide(n));
        }
        ui.set_visible(self.ids.controls, false);
        ui.set_cursor(self.ids.screen, CursorShape::Hidden);
    }

    /// A click on the picture, or a double one: the first of the two is undone.
    fn click(&mut self, ui: &mut Ui<Msg>) {
        let now = self.cx.now_ms();
        self.toggle(ui);
        if self.clicked.take().is_some_and(|t| now < t + DOUBLE_MS) {
            self.fill();
        } else {
            self.clicked = Some(now);
        }
    }

    fn fill(&self) {
        self.cx.set_fullscreen(!self.cx.fullscreen());
    }

    fn canvas(&mut self, ui: &mut Ui<Msg>, e: CanvasEvent) {
        match e {
            CanvasEvent::Resized { .. } => {
                self.stir(ui);
                self.paint(ui, true);
            }
            CanvasEvent::PointerMove { .. } if self.cx.now_ms() > self.moved + 500 => {
                self.stir(ui);
            }
            // The empty places between the controls are not the picture.
            CanvasEvent::PointerDown { pos, button, .. } if button == MouseButton::Left => {
                let from = ui.rect(self.ids.controls);
                if !ui.is_visible(self.ids.controls) || pos.y < from.y {
                    self.click(ui);
                }
            }
            CanvasEvent::KeyDown { key, mods, .. } => {
                if let Some(m) = shortcut(key, mods) {
                    ui.post(m);
                }
            }
            _ => {}
        }
    }
}

fn build(b: &mut Builder<'_, Msg>, ids: &mut Ids) {
    b.canvas(Color::BLACK)
        .focusable()
        .on_event(Msg::Canvas)
        .bind(&mut ids.screen);
    b.column().children(|b| {
        b.spacer();
        let controls = b
            .column()
            .style(PanelStyle::StatusBar)
            .padding(8)
            .spacing(8);
        controls.bind(&mut ids.controls).children(|b| {
            b.label("")
                .small()
                .wrap()
                .tone(Tone::Danger)
                .visible(false)
                .bind(&mut ids.note);
            let bar = b.row().spacing(8).align_items(Align::Center);
            bar.children(|b| buttons(b, ids));
        });
    });
}

fn buttons(b: &mut Builder<'_, Msg>, ids: &mut Ids) {
    b.icon_button(Icon::Folder)
        .tooltip("Open a file (Ctrl+O)")
        .on_click(Msg::Open);
    b.icon_button(Icon::Play)
        .tooltip("Play (Space)")
        .on_click(Msg::Toggle)
        .bind(&mut ids.play[0]);
    b.icon_button(Icon::Pause)
        .tooltip("Pause (Space)")
        .visible(false)
        .on_click(Msg::Toggle)
        .bind(&mut ids.play[1]);
    b.label("0:00")
        .width(56)
        .text_align(TextAlign::Right)
        .bind(&mut ids.at);
    b.slider(0.0, 1.0, 0.0)
        .fill()
        .on_change(Msg::Seek)
        .bind(&mut ids.place);
    b.label("").width(56).bind(&mut ids.length);
    b.icon_button(Icon::Volume)
        .tooltip("Mute (M)")
        .on_click(Msg::Mute)
        .bind(&mut ids.sound[0]);
    b.icon_button(Icon::VolumeMute)
        .tooltip("Sound again (M)")
        .visible(false)
        .on_click(Msg::Mute)
        .bind(&mut ids.sound[1]);
    b.slider(0.0, 100.0, 100.0)
        .step(1.0)
        .width(80)
        .on_change(Msg::Volume)
        .bind(&mut ids.volume);
    b.icon_button(Icon::Maximize)
        .tooltip("Fill the screen (F)")
        .on_click(Msg::Fill);
}

impl sora_ui::App for App {
    type Msg = Msg;

    fn update(&mut self, ui: &mut Ui<Msg>, msg: Msg) {
        if matches!(
            msg,
            Msg::Toggle | Msg::Mute | Msg::Fill | Msg::Step(_) | Msg::Louder(_)
        ) {
            // Space is for playing, not for the button that was clicked last.
            ui.focus(self.ids.screen);
            self.stir(ui);
        }
        match msg {
            Msg::Due => {
                if let Some(v) = self.playing.as_ref().and_then(|p| p.player.video()) {
                    v.rest();
                    self.cx.request_frame(Msg::Frame);
                }
            }
            Msg::Frame => self.frame(ui),
            Msg::Sound => self.feed(ui),
            Msg::Tick => match self.playing.as_mut().map(|p| p.player.finished()) {
                // The end is where a click plays it again.
                Some(true) if ui.is_visible(self.ids.play[1]) => {
                    self.note(ui);
                    self.controls(ui);
                    self.tell_end();
                }
                Some(_) => {
                    self.note(ui);
                    self.time(ui);
                }
                None => {}
            },
            Msg::Toggle => self.toggle(ui),
            Msg::Seek(part) => {
                let length = self.playing.as_ref().and_then(|p| p.player.length());
                if let Some(l) = length {
                    self.seek(ui, l.mul_f32(part.clamp(0.0, 1.0)));
                }
            }
            Msg::Step(by) => {
                let at = self.playing.as_mut().map(|p| p.player.position());
                if let Some(at) = at {
                    let by_abs = Duration::from_secs(by.unsigned_abs().into());
                    let to = if by < 0 {
                        at.saturating_sub(by_abs)
                    } else {
                        at + by_abs
                    };
                    self.seek(ui, to);
                }
            }
            Msg::Volume(v) => {
                (self.volume, self.muted) = (v.clamp(0.0, 100.0) as u32, false);
                self.loudness();
                self.controls(ui);
            }
            Msg::Louder(by) => {
                let v = (self.volume as i32 + by).clamp(0, 100);
                self.update(ui, Msg::Volume(v as f32));
            }
            Msg::Mute => {
                self.muted = !self.muted;
                self.loudness();
                self.controls(ui);
            }
            Msg::Fill => self.fill(),
            Msg::Leave => {
                if self.cx.fullscreen() {
                    self.cx.set_fullscreen(false);
                }
            }
            Msg::Canvas(e) => self.canvas(ui, e),
            Msg::Hide(n) => self.hide(ui, n),
            Msg::Open => self.ask(ui),
            Msg::Chosen(Some(path)) => self.open(ui, &path),
            Msg::Chosen(None) | Msg::Told => {}
            Msg::Dialog(m) => self.dialogs.update(ui, m),
        }
    }
}
