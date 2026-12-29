//! The Appearance page's Wallpaper card: the built-in wallpapers and the pictures in
//! [`sora_proto::WALLPAPER_DIR`] as thumbnails (click one to use it), "Add picture…" (a PNG or a
//! JPEG copied into that folder), "Remove" (a picture, after asking) and the slideshow's interval.
//! Like every other control here it only shows what the compositor reports and sends
//! `SetSetting`.
//!
//! Reading and copying pictures is done on a worker thread, one job at a time: a photo takes
//! a good part of a second. A picture's thumbnail is kept in `WALLPAPER_DIR/.thumbs/NAME.thumb`
//! with the picture's size and modification time, so the next visit shows it at once. Hidden
//! files are never wallpapers ([`sora_proto::wallpaper_picture`]), so the kept thumbnails stay
//! out of the list and of the slideshow.

use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec::Vec;

use sora_app::dialogs::{Dialogs, FileDialog, MessageBox, describe};
use sora_app::{Context, Setting, Settings};
use sora_gfx::{BlitMode, Point, Rect, Size, Surface, View};
use sora_proto::{
    BUILTIN_WALLPAPERS, MAX_WALLPAPER_NAME, WALLPAPER_DIR, WALLPAPER_MINUTES, wallpaper_picture,
};
use sora_rt::thread::{self, JoinHandle};
use sora_rt::{fs, println, sysinfo};
use sora_ui::*;

use crate::Msg;

/// Thumbnail slots (built-in ones first, then pictures by name).
pub const SLOTS: usize = 24;
const PER_ROW: usize = 4;
/// A tile's height (logical px); its width follows the card, up to [`TILE_MAX_W`].
const TILE_H: i32 = 76;
const TILE_MAX_W: i32 = 160;
/// Thumbnails are made at this size and scaled to the tile when drawn.
const THUMB: Size = Size { w: 320, h: 180 };
/// Where root keeps the thumbnails; a person keeps them in their own folder.
const THUMBS_DIR: &str = "/data/wallpapers/.thumbs";

fn thumbs_dir() -> String {
    match sora_rt::env::person_home() {
        Some(home) => format!("{home}/.cache/thumbs"),
        None => String::from(THUMBS_DIR),
    }
}
/// Shown through a picture's transparent parts, as on the desktop.
const GROUND: u32 = 0xff07_0b1c;

#[derive(Clone)]
pub enum WallMsg {
    Tile(usize, CanvasEvent),
    Add,
    Added(Option<String>),
    Remove,
    RemoveAnswer(Option<usize>),
    Interval(usize),
    JobDone,
    /// A message box was closed.
    Told,
}

fn tile_ev<const I: usize>(e: CanvasEvent) -> Msg {
    Msg::Wall(WallMsg::Tile(I, e))
}

/// `on_event` takes a plain function: one for each tile.
const TILE_EV: [fn(CanvasEvent) -> Msg; SLOTS] = [
    tile_ev::<0>,
    tile_ev::<1>,
    tile_ev::<2>,
    tile_ev::<3>,
    tile_ev::<4>,
    tile_ev::<5>,
    tile_ev::<6>,
    tile_ev::<7>,
    tile_ev::<8>,
    tile_ev::<9>,
    tile_ev::<10>,
    tile_ev::<11>,
    tile_ev::<12>,
    tile_ev::<13>,
    tile_ev::<14>,
    tile_ev::<15>,
    tile_ev::<16>,
    tile_ev::<17>,
    tile_ev::<18>,
    tile_ev::<19>,
    tile_ev::<20>,
    tile_ev::<21>,
    tile_ev::<22>,
    tile_ev::<23>,
];

#[derive(Default)]
pub struct WallIds {
    rows: [WidgetId; SLOTS / PER_ROW],
    tiles: [WidgetId; SLOTS],
    labels: [WidgetId; SLOTS],
    name: WidgetId,
    add: WidgetId,
    remove: WidgetId,
    more: WidgetId,
    interval: WidgetId,
}

/// "Every 15 minutes".
fn interval_text(m: u16) -> String {
    match m {
        0 => String::from("Never"),
        1 => String::from("Every minute"),
        60 => String::from("Every hour"),
        m if m % 60 == 0 => format!("Every {} hours", m / 60),
        m => format!("Every {m} minutes"),
    }
}

pub fn build(b: &mut Builder<'_, Msg>, ids: &mut WallIds, s: &Settings) {
    b.card().spacing(12).children(|b| {
        b.row()
            .spacing(12)
            .align_items(Align::Center)
            .children(|b| {
                b.heading("Wallpaper").fill();
                b.button("Remove")
                    .enabled(false)
                    .on_click(Msg::Wall(WallMsg::Remove))
                    .bind(&mut ids.remove);
                b.button("Add picture\u{2026}")
                    .on_click(Msg::Wall(WallMsg::Add))
                    .bind(&mut ids.add);
            });
        for r in 0..SLOTS / PER_ROW {
            ids.rows[r] = b.row().spacing(12).visible(r == 0).children(|b| {
                for i in r * PER_ROW..(r + 1) * PER_ROW {
                    // The cell stays (an even share of its row), its contents come and go.
                    b.column()
                        .spacing(4)
                        .fill()
                        .max_width(TILE_MAX_W)
                        .align_items(Align::Center)
                        .children(|b| {
                            b.canvas(Color::TRANSPARENT)
                                .visible(false)
                                .height(TILE_H)
                                .align(Align::Stretch)
                                .focusable()
                                .cursor(CursorShape::Pointer)
                                .on_event(TILE_EV[i])
                                .bind(&mut ids.tiles[i]);
                            b.caption("").bind(&mut ids.labels[i]);
                        });
                }
            });
        }
        b.caption("")
            .wrap()
            .visible(false)
            .bind(&mut ids.more);
        b.caption("").wrap().bind(&mut ids.name);
        let names: Vec<String> = WALLPAPER_MINUTES.iter().map(|&m| interval_text(m)).collect();
        let refs: Vec<&str> = names.iter().map(String::as_str).collect();
        crate::pages::setting_row(
            b,
            "Change wallpaper",
            "Goes through your pictures in name order, or through the built-in ones if there are none.",
            |b| {
                b.dropdown(&refs, interval_index(s.wallpaper_minutes))
                    .on_select(|i| Msg::Wall(WallMsg::Interval(i)))
                    .bind(&mut ids.interval);
            },
        );
    });
}

/// The interval offered for `m` minutes (the next longer one if the file says another).
fn interval_index(m: u16) -> usize {
    WALLPAPER_MINUTES
        .iter()
        .position(|&x| x >= m)
        .unwrap_or(WALLPAPER_MINUTES.len() - 1)
}

/// One tile's wallpaper.
struct Entry {
    /// The setting's value: a built-in id or a picture's path.
    name: String,
    title: String,
    /// Pictures: the file's size and modification time (they say whether a kept thumbnail is
    /// still the picture's).
    size: u64,
    mtime: u64,
    /// At [`THUMB`] size (`None`: being made, or the picture cannot be read).
    thumb: Option<Surface<'static>>,
    /// The picture could not be read.
    broken: bool,
    /// `thumb` scaled to the tile as last drawn.
    fitted: Option<Surface<'static>>,
}

/// What the worker did.
enum Made {
    /// The thumbnail of the picture at a path.
    Thumb(String, Option<Surface<'static>>),
    /// A picture copied into the folder: from, to (or why not).
    Added(String, Result<String, String>),
}

pub struct WallPage {
    ids: WallIds,
    entries: Vec<Entry>,
    selected: String,
    minutes: u16,
    dark: bool,
    hover: [bool; SLOTS],
    focus: [bool; SLOTS],
    job: Option<JoinHandle<Made>>,
    /// Pictures chosen to be added, waiting for the worker.
    adding: Vec<String>,
    /// The picture that the question about removing it names: by the answer, the slideshow may
    /// have gone on to another one.
    removing: String,
    /// The wallpaper in both themes, for the miniature desktops above.
    previews: [Option<Surface<'static>>; 2],
}

/// The kept thumbnail of picture `file`.
fn thumb_path(file: &str) -> String {
    format!("{}/{file}.thumb", thumbs_dir())
}

const THUMB_MAGIC: &[u8; 4] = b"SWT1";

fn read_thumb(file: &str, size: u64, mtime: u64) -> Option<Surface<'static>> {
    let b = fs::read(&thumb_path(file)).ok()?;
    let (head, px) = b.split_at_checked(20)?;
    if px.len() != 4 * (THUMB.w * THUMB.h) as usize || head[..4] != *THUMB_MAGIC {
        return None;
    }
    if head[4..12] != size.to_le_bytes() || head[12..20] != mtime.to_le_bytes() {
        return None;
    }
    let mut s = Surface::new(THUMB.w, THUMB.h);
    for (p, c) in s.pixels_mut().iter_mut().zip(px.as_chunks::<4>().0) {
        *p = u32::from_le_bytes(*c) | 0xff00_0000;
    }
    Some(s)
}

/// Keeps a thumbnail; without room for it, it is made again next time.
fn write_thumb(file: &str, size: u64, mtime: u64, s: &Surface<'_>) {
    let mut b = Vec::with_capacity(20 + 4 * s.pixels().len());
    b.extend_from_slice(THUMB_MAGIC);
    b.extend_from_slice(&size.to_le_bytes());
    b.extend_from_slice(&mtime.to_le_bytes());
    for p in s.pixels() {
        b.extend_from_slice(&p.to_le_bytes());
    }
    let _ = fs::create_dir_all(&thumbs_dir());
    let _ = replace(&thumb_path(file), &b);
}

/// Writes `path` whole or not at all: under a temporary name, then renamed.
fn replace(path: &str, data: &[u8]) -> sora_rt::Result<()> {
    let (dir, file) = path.rsplit_once('/').unwrap_or(("", path));
    let tmp = format!("{dir}/.{}.tmp", &file[..file.floor_char_boundary(200)]);
    let r = fs::write(&tmp, data).and_then(|()| fs::rename(&tmp, path));
    if r.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    r
}

/// Memory for one picture: a quarter of what is free.
fn room() -> u64 {
    sysinfo::system().map_or(64 << 20, |s| s.free_ram / 4)
}

/// Worker: a picture's thumbnail, kept for the next time.
fn make_thumb(path: &str, size: u64, mtime: u64) -> Option<Surface<'static>> {
    if size > sora_wallpaper::MAX_FILE.min(room()) {
        return None;
    }
    let data = fs::read(path).ok()?;
    let s = sora_wallpaper::picture(&data, THUMB, GROUND, room()).ok()?;
    if let Some(file) = wallpaper_picture(path) {
        write_thumb(file, size, mtime, &s);
    }
    Some(s)
}

/// Worker: copies the picture at `src` into the wallpaper folder, if it is one and is not there
/// already. Returns its new path.
fn add_picture(src: &str) -> Result<String, String> {
    if wallpaper_picture(src).is_some() {
        return Ok(src.to_string());
    }
    let unread = |e| format!("It cannot be read: {}", describe(e));
    let len = fs::metadata(src).map_err(unread)?.len();
    let most = sora_wallpaper::MAX_FILE.min(room());
    if len > most {
        return Err(format!(
            "It has {} MiB; pictures of up to {} MiB can be used.",
            len >> 20,
            most >> 20
        ));
    }
    let data = fs::read(src).map_err(unread)?;
    // Read to the end, not only its header: a damaged one is found now, not on the desktop.
    let thumb = sora_wallpaper::picture(&data, THUMB, GROUND, room())
        .map_err(|e| format!("It cannot be shown: {e}."))?;
    let ending = if data.starts_with(b"\xff\xd8") {
        "jpg"
    } else {
        "png"
    };
    // Its file name, made into a wallpaper's.
    let base = src.rsplit('/').next().unwrap_or("");
    let stem = base.rsplit_once('.').map_or(base, |(s, _)| s);
    let stem: String = stem
        .trim_start_matches('.')
        .chars()
        .filter(|c| !c.is_control())
        .collect();
    let longest = MAX_WALLPAPER_NAME - WALLPAPER_DIR.len() - "/ 999.jpg".len();
    let stem = match &stem[..stem.floor_char_boundary(longest)] {
        "" => "picture",
        s => s,
    };
    if let Err(e) = fs::create_dir(WALLPAPER_DIR)
        && e != sora_rt::Error::ALREADY_EXISTS
    {
        return Err(format!(
            "Pictures are kept on the data disk: {}",
            describe(e)
        ));
    }
    for n in 1..1000 {
        let file = if n == 1 {
            format!("{stem}.{ending}")
        } else {
            format!("{stem} {n}.{ending}")
        };
        let dest = format!("{WALLPAPER_DIR}/{file}");
        match fs::metadata(&dest) {
            Ok(m) if m.len() == len && fs::read(&dest).is_ok_and(|old| old == data) => {
                return Ok(dest);
            }
            Ok(_) => continue,
            Err(_) => {}
        }
        replace(&dest, &data).map_err(|e| format!("It cannot be copied: {}", describe(e)))?;
        if let Ok(m) = fs::metadata(&dest) {
            write_thumb(&file, m.len(), m.mtime, &thumb);
        }
        return Ok(dest);
    }
    Err(String::from("Too many pictures have its name."))
}

/// The pictures in the wallpaper folder: `(path, size, mtime)`, by name.
fn pictures() -> Vec<(String, u64, u64)> {
    let mut v = Vec::new();
    for e in fs::read_dir(WALLPAPER_DIR).into_iter().flatten() {
        match e {
            Ok(e) if e.is_file() => {
                v.push((format!("{WALLPAPER_DIR}/{}", e.name), e.size, e.mtime))
            }
            Ok(_) => {}
            Err(e) => println!(
                "settings: {WALLPAPER_DIR}: some of it is missing: {}",
                describe(e)
            ),
        }
    }
    v.retain(|(p, _, _)| wallpaper_picture(p).is_some());
    v.sort_by(|a, b| sora_wallpaper::by_name(&a.0, &b.0));
    v
}

/// `text` cut to `max` characters with an ellipsis.
fn short(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        return text.to_string();
    }
    let mut s: String = text.chars().take(max - 1).collect();
    s.push('\u{2026}');
    s
}

impl WallPage {
    pub fn new(ids: WallIds) -> WallPage {
        WallPage {
            ids,
            entries: Vec::new(),
            selected: String::new(),
            minutes: 0,
            dark: false,
            hover: [false; SLOTS],
            focus: [false; SLOTS],
            job: None,
            adding: Vec::new(),
            removing: String::new(),
            previews: [None, None],
        }
    }

    /// The wallpaper in the light (`false`) or the dark theme, small.
    pub fn preview(&self, dark: bool) -> Option<View<'_>> {
        if wallpaper_picture(&self.selected).is_some() {
            let e = self.entries.iter().find(|e| e.name == self.selected)?;
            return e.thumb.as_ref().map(|t| t.view());
        }
        self.previews[dark as usize].as_ref().map(|t| t.view())
    }

    /// Reads the folder again: tiles for the built-in wallpapers and the pictures, thumbnails
    /// that were kept at once, the others made one after another.
    pub fn refresh(&mut self, ui: &mut Ui<Msg>, cx: &Context<Msg>) {
        let mut old: Vec<Entry> = core::mem::take(&mut self.entries);
        for id in BUILTIN_WALLPAPERS {
            let kept = old
                .iter_mut()
                .find(|e| e.name == id)
                .and_then(|e| e.thumb.take());
            self.entries.push(Entry {
                name: id.to_string(),
                title: sora_wallpaper::title(id),
                size: 0,
                mtime: 0,
                thumb: kept.or_else(|| Some(sora_wallpaper::builtin(id, THUMB, self.dark))),
                broken: false,
                fitted: None,
            });
        }
        let pics = pictures();
        let hidden = pics.len().saturating_sub(SLOTS - self.entries.len());
        for (path, size, mtime) in pics.into_iter().take(SLOTS - BUILTIN_WALLPAPERS.len()) {
            let kept = old
                .iter_mut()
                .find(|e| e.name == path && e.size == size && e.mtime == mtime)
                .map(|e| (e.thumb.take(), e.broken));
            let (thumb, broken) = kept.unwrap_or_else(|| {
                (
                    read_thumb(wallpaper_picture(&path).unwrap_or(""), size, mtime),
                    false,
                )
            });
            self.entries.push(Entry {
                title: sora_wallpaper::title(&path),
                name: path,
                size,
                mtime,
                thumb,
                broken,
                fitted: None,
            });
        }
        for i in 0..SLOTS {
            let e = self.entries.get(i);
            ui.set_visible(self.ids.tiles[i], e.is_some());
            ui.set_visible(self.ids.labels[i], e.is_some());
            if let Some(e) = e {
                ui.set_text(self.ids.labels[i], &short(&e.title, 18));
            }
        }
        for r in 0..SLOTS / PER_ROW {
            ui.set_visible(self.ids.rows[r], r * PER_ROW < self.entries.len());
        }
        ui.set_visible(self.ids.more, hidden > 0);
        ui.set_text(
            self.ids.more,
            &match hidden {
                1 => format!("One more picture in {WALLPAPER_DIR} is part of the slideshow."),
                n => format!("{n} more pictures in {WALLPAPER_DIR} are part of the slideshow."),
            },
        );
        self.show_selection(ui);
        self.next_job(ui, cx);
        self.redraw(ui);
    }

    /// Gives the worker its next job, if it has none: a picture to add, then a missing
    /// thumbnail.
    fn next_job(&mut self, ui: &mut Ui<Msg>, cx: &Context<Msg>) {
        ui.set_enabled(self.ids.add, self.adding.is_empty());
        if self.job.is_some() {
            return;
        }
        let b = thread::Builder::new();
        let j = if !self.adding.is_empty() {
            let src = self.adding[0].clone();
            b.spawn(move || {
                let r = add_picture(&src);
                Made::Added(src, r)
            })
        } else if let Some(e) = self.entries.iter().find(|e| e.thumb.is_none() && !e.broken) {
            let (path, size, mtime) = (e.name.clone(), e.size, e.mtime);
            b.spawn(move || {
                let t = make_thumb(&path, size, mtime);
                Made::Thumb(path, t)
            })
        } else {
            return;
        };
        if let Ok(j) = j
            && cx
                .watch_once(&j, sora_rt::abi::signals::TERMINATED, |_| {
                    Msg::Wall(WallMsg::JobDone)
                })
                .is_ok()
        {
            self.job = Some(j);
        } else if !self.adding.is_empty() {
            println!("settings: no thread to add {}", self.adding[0]);
            self.adding.clear();
            ui.set_enabled(self.ids.add, true);
        }
    }

    /// Shows what the compositor reports.
    pub fn apply(&mut self, ui: &mut Ui<Msg>, cx: &Context<Msg>, s: &Settings) {
        if s.dark != self.dark {
            self.dark = s.dark;
            // The built-in ones have a light and a dark version.
            for e in self
                .entries
                .iter_mut()
                .filter(|e| wallpaper_picture(&e.name).is_none())
            {
                e.thumb = Some(sora_wallpaper::builtin(&e.name, THUMB, self.dark));
                e.fitted = None;
            }
        }
        if s.wallpaper_minutes != self.minutes || self.entries.is_empty() {
            self.minutes = s.wallpaper_minutes;
            ui.set_selected(self.ids.interval, Some(interval_index(self.minutes)));
        }
        let moved = s.wallpaper != self.selected;
        self.selected = s.wallpaper.clone();
        if moved && wallpaper_picture(&self.selected).is_none() {
            self.previews = [false, true]
                .map(|dark| Some(sora_wallpaper::builtin(&self.selected, THUMB, dark)));
        }
        if self.entries.is_empty() || (moved && !self.entries.iter().any(|e| e.name == s.wallpaper))
        {
            self.refresh(ui, cx);
        } else {
            self.show_selection(ui);
            self.redraw(ui);
        }
    }

    fn show_selection(&mut self, ui: &mut Ui<Msg>) {
        let picture = wallpaper_picture(&self.selected).is_some();
        ui.set_enabled(self.ids.remove, picture);
        let title = sora_wallpaper::title(&self.selected);
        let text = if picture {
            format!("{title} \u{2014} a picture in {WALLPAPER_DIR}.")
        } else if title.is_empty() {
            title
        } else {
            format!("{title} \u{2014} built in, with a light and a dark version.")
        };
        ui.set_text(self.ids.name, &text);
    }

    fn redraw(&mut self, ui: &mut Ui<Msg>) {
        for i in 0..self.entries.len() {
            self.draw_tile(ui, i);
        }
    }

    fn draw_tile(&mut self, ui: &mut Ui<Msg>, i: usize) {
        let Some(e) = self.entries.get_mut(i) else {
            return;
        };
        let selected = e.name == self.selected;
        let (hover, focused) = (self.hover[i], self.focus[i]);
        ui.draw_canvas(self.ids.tiles[i], |d| {
            let k = d.theme.scale;
            let host = d.theme.colors;
            let s = d.canvas.size();
            d.canvas.clear(host.surface);
            let m = k.px(4);
            let r = Rect::new(m, m, s.w - 2 * m, s.h - 2 * m);
            if r.w < 8 || r.h < 8 {
                return;
            }
            let radius = k.pxf(8.0);
            match &e.thumb {
                Some(t) => {
                    let size = Size::new(r.w, r.h);
                    if e.fitted.as_ref().is_none_or(|f| f.size() != size) {
                        e.fitted = Some(sora_gfx::resample::cover(&t.view(), size));
                    }
                    if let Some(f) = &e.fitted {
                        d.canvas
                            .blit(&f.view(), f.bounds(), Point::new(r.x, r.y), BlitMode::Copy);
                    }
                }
                None => {
                    d.canvas.fill_rect(r, host.control);
                    let label = if e.broken {
                        "Cannot be read"
                    } else {
                        "Loading\u{2026}"
                    };
                    let style =
                        sora_gfx::TextStyle::new(d.theme.fonts.ui, k.pxf(11.0), host.text_dim);
                    let w = sora_gfx::measure(&style, label);
                    sora_gfx::draw_text_at(
                        &mut d.canvas,
                        d.glyphs,
                        &style,
                        (r.x + (r.w - w as i32) / 2) as f32,
                        r.y + r.h / 2 + k.px(4),
                        label,
                    );
                }
            }
            // Rounded corners: a ring in the card's colour hides what is outside.
            d.canvas.stroke_rounded_rect(
                r.outset(m),
                radius + k.pxf(4.0),
                k.pxf(8.0),
                host.surface,
            );
            let l = k.line();
            d.canvas
                .stroke_rounded_rect(r, radius, l as f32, host.border);
            let ring = Rect::new(l, l, s.w - 2 * l, s.h - 2 * l);
            if selected {
                d.canvas
                    .stroke_rounded_rect(ring, radius + k.pxf(3.0), k.pxf(2.5), host.accent);
            } else if focused {
                d.canvas.stroke_rounded_rect(
                    ring,
                    radius + k.pxf(3.0),
                    k.pxf(2.0),
                    host.accent_soft,
                );
            } else if hover {
                d.canvas.stroke_rounded_rect(
                    ring,
                    radius + k.pxf(3.0),
                    k.pxf(1.5),
                    host.border_strong,
                );
            }
            if focused && selected {
                d.canvas.stroke_rounded_rect(
                    Rect::new(0, 0, s.w, s.h),
                    radius + k.pxf(4.0),
                    l as f32,
                    host.accent_soft,
                );
            }
        });
    }

    fn choose(&mut self, cx: &Context<Msg>, i: usize) {
        if let Some(e) = self.entries.get(i)
            && e.name != self.selected
            && !e.broken
        {
            println!("settings: wallpaper {} requested", e.name);
            cx.set_setting(Setting::Wallpaper(e.name.clone()));
        }
    }

    fn tile(&mut self, ui: &mut Ui<Msg>, cx: &Context<Msg>, i: usize, ev: CanvasEvent) {
        let last = self.entries.len();
        match ev {
            CanvasEvent::Resized(_) => self.draw_tile(ui, i),
            CanvasEvent::PointerMove { .. } if !self.hover[i] => {
                self.hover[i] = true;
                self.draw_tile(ui, i);
            }
            CanvasEvent::PointerLeave => {
                self.hover[i] = false;
                self.draw_tile(ui, i);
            }
            CanvasEvent::PointerUp { .. } => self.choose(cx, i),
            CanvasEvent::Focus(on) => {
                self.focus[i] = on;
                self.draw_tile(ui, i);
            }
            CanvasEvent::KeyDown { key, .. } => match key {
                Key::Enter | Key::Char(' ') => self.choose(cx, i),
                Key::Left if i > 0 => ui.focus(self.ids.tiles[i - 1]),
                Key::Right if i + 1 < last => ui.focus(self.ids.tiles[i + 1]),
                Key::Up if i >= PER_ROW => ui.focus(self.ids.tiles[i - PER_ROW]),
                Key::Down if i + PER_ROW < last => ui.focus(self.ids.tiles[i + PER_ROW]),
                _ => {}
            },
            _ => {}
        }
    }

    /// The worker is done. True if the miniature desktops are to be drawn again.
    fn job_done(
        &mut self,
        ui: &mut Ui<Msg>,
        dialogs: &mut Dialogs<Msg>,
        cx: &Context<Msg>,
    ) -> bool {
        let made = self.job.take().and_then(|j| j.join().ok());
        let mut shown = false;
        match made {
            Some(Made::Thumb(path, thumb)) => {
                if let Some(k) = self.entries.iter().position(|e| e.name == path) {
                    let e = &mut self.entries[k];
                    e.broken = thumb.is_none();
                    e.thumb = thumb;
                    e.fitted = None;
                    shown = path == self.selected;
                    if self.entries[k].broken {
                        println!("settings: wallpaper {} cannot be read", path);
                    }
                    self.draw_tile(ui, k);
                }
            }
            Some(Made::Added(src, r)) => {
                self.adding.retain(|a| *a != src);
                match r {
                    Ok(dest) => {
                        println!("settings: wallpaper picture {} added as {}", src, dest);
                        self.refresh(ui, cx);
                        cx.set_setting(Setting::Wallpaper(dest));
                    }
                    Err(why) => {
                        println!("settings: wallpaper picture {} refused: {}", src, why);
                        dialogs.message(
                            ui,
                            MessageBox::new("This picture cannot be used", &why)
                                .icon(Icon::Warning)
                                .button("OK"),
                            |_| Msg::Wall(WallMsg::Told),
                        );
                    }
                }
            }
            None => {}
        }
        self.next_job(ui, cx);
        shown
    }

    /// Handles a message of this card. True if the miniature desktops are to be drawn again.
    pub fn update(
        &mut self,
        ui: &mut Ui<Msg>,
        dialogs: &mut Dialogs<Msg>,
        cx: &Context<Msg>,
        m: WallMsg,
    ) -> bool {
        match m {
            WallMsg::Tile(i, ev) => self.tile(ui, cx, i, ev),
            WallMsg::JobDone => return self.job_done(ui, dialogs, cx),
            WallMsg::Add => dialogs.file(
                ui,
                FileDialog::open()
                    .title("Add a wallpaper picture")
                    .filter("Pictures (PNG, JPEG)", &["png", "jpg", "jpeg"]),
                |p| Msg::Wall(WallMsg::Added(p)),
            ),
            WallMsg::Added(path) => {
                self.adding.extend(path);
                self.next_job(ui, cx);
            }
            WallMsg::Remove => {
                if wallpaper_picture(&self.selected).is_some() {
                    self.removing = self.selected.clone();
                    let title = sora_wallpaper::title(&self.selected);
                    dialogs.message(
                        ui,
                        MessageBox::new(
                            "Remove this wallpaper?",
                            &format!("\u{201c}{title}\u{201d} is deleted from {WALLPAPER_DIR}. The picture it was copied from stays."),
                        )
                        .icon(Icon::Warning)
                        .destructive("Remove")
                        .cancel("Cancel"),
                        |a| Msg::Wall(WallMsg::RemoveAnswer(a)),
                    );
                }
            }
            WallMsg::RemoveAnswer(Some(0)) => {
                let path = core::mem::take(&mut self.removing);
                if let Some(file) = wallpaper_picture(&path) {
                    if path == self.selected {
                        // The desktop shows the default first, so it never tries the gone file.
                        cx.set_setting(Setting::Wallpaper(String::from(BUILTIN_WALLPAPERS[0])));
                    }
                    match fs::remove_file(&path) {
                        Ok(()) => {
                            println!("settings: wallpaper picture {} removed", path);
                            let _ = fs::remove_file(&thumb_path(file));
                        }
                        Err(e) => {
                            println!("settings: cannot remove {}: {:?}", path, e);
                            dialogs.message(
                                ui,
                                MessageBox::new("This picture was not removed", &describe(e))
                                    .icon(Icon::Warning)
                                    .button("OK"),
                                |_| Msg::Wall(WallMsg::Told),
                            );
                        }
                    }
                    self.refresh(ui, cx);
                }
            }
            WallMsg::RemoveAnswer(_) | WallMsg::Told => {}
            WallMsg::Interval(i) => {
                if let Some(&m) = WALLPAPER_MINUTES.get(i)
                    && m != self.minutes
                {
                    println!("settings: wallpaper interval {} min requested", m);
                    cx.set_setting(Setting::WallpaperMinutes(m));
                }
            }
        }
        false
    }
}
