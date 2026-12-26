//! The machine's volume on the desktop: a row of the quick menu, an item of the panel, the
//! keyboard's volume keys and what they show for a moment. The engine only says what was chosen
//! ([`HostAction::SettingChanged`](crate::HostAction)); the host sets the volume. Without a sound
//! device ([`Engine::set_sound`]) nothing of it is there.

use sora_gfx::{Color, GlyphCache, Point, Rect, Size, Surface};
use sora_proto::{Key, KeyState, Setting};
use sora_ui::{Icon, IconCache, Scale};

use crate::engine::{Engine, Grab};
use crate::keymap::KeyEvent;
use crate::look::Look;
use crate::shell::{Menu, PanelHit, style, text_centered};

/// What a volume key, or a notch of the wheel, changes.
const STEP: u8 = 5;
/// How long the indicator stays after the last key.
const SHOWN_MS: u64 = 1500;
const SIZE: Size = Size::new(232, 52);

/// What is chosen.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) struct Volume {
    /// There is a sound device.
    pub sound: bool,
    pub level: u8,
    pub muted: bool,
}

impl Volume {
    pub fn silent(self) -> bool {
        self.muted || self.level == 0
    }

    pub fn icon(self) -> Icon {
        if self.silent() {
            Icon::VolumeMute
        } else {
            Icon::Volume
        }
    }
}

/// The indicator the volume keys bring up.
pub(crate) struct Indicator {
    /// Until when it is there.
    pub until: Option<u64>,
    pub rect: Rect,
    pub cache: Surface<'static>,
    pub dirty: bool,
}

impl Indicator {
    pub fn new() -> Indicator {
        Indicator {
            until: None,
            rect: Rect::EMPTY,
            cache: Surface::new(0, 0),
            dirty: true,
        }
    }
}

/// The track of a slider in `r` and its part up to `level`, with the knob.
pub(crate) fn draw_slider(c: &mut sora_gfx::Canvas<'_>, look: &Look, r: Rect, v: Volume) {
    let colors = look.ui.colors;
    let h = look.px(4);
    let track = Rect::new(r.x, r.y + (r.h - h) / 2, r.w, h);
    c.fill_rounded_rect(track, h as f32 * 0.5, colors.border_strong);
    let x = r.w * v.level.min(100) as i32 / 100;
    let on = if v.muted {
        colors.text_disabled
    } else {
        colors.accent
    };
    c.fill_rounded_rect(
        Rect::new(track.x, track.y, x.max(h.min(r.w)), h),
        h as f32 * 0.5,
        on,
    );
    let knob = if v.muted {
        colors.text_disabled
    } else {
        Color::WHITE
    };
    let y = r.y as f32 + r.h as f32 * 0.5;
    c.fill_circle((r.x + x) as f32, y, look.pxf(7.0), on);
    c.fill_circle((r.x + x) as f32, y, look.pxf(5.0), knob);
}

pub(crate) fn render_indicator(
    o: &mut Indicator,
    v: Volume,
    look: &Look,
    g: &mut GlyphCache,
    icons: &mut IconCache,
) {
    o.dirty = false;
    let size = o.rect.size();
    if o.cache.size() != size {
        o.cache = Surface::new(size.w, size.h);
    }
    let (px, colors) = (|n: i32| look.px(n), look.ui.colors);
    let mut c = o.cache.canvas();
    c.clear(Color::TRANSPARENT);
    let full = Rect::new(0, 0, size.w, size.h);
    c.fill_rounded_rect(full, look.pxf(14.0), look.popup_bg);
    c.stroke_rounded_rect(full, look.pxf(14.0), look.line as f32, look.popup_border);
    icons.draw_centered(
        &mut c,
        v.icon(),
        Rect::new(px(12), 0, px(24), size.h),
        px(20),
        colors.text,
    );
    draw_slider(
        &mut c,
        look,
        Rect::new(px(50), 0, size.w - px(50 + 52), size.h),
        v,
    );
    let mut text = Percent::default();
    text_centered(
        &mut c,
        g,
        &style(look, 13.5, colors.text),
        Rect::new(size.w - px(44), 0, px(36), size.h),
        text.of(v.level),
    );
}

/// A number from 0 to 100 as text.
#[derive(Default)]
pub(crate) struct Percent([u8; 3]);

impl Percent {
    pub fn of(&mut self, n: u8) -> &str {
        let n = n.min(100);
        self.0 = [b'0' + n / 100, b'0' + n / 10 % 10, b'0' + n % 10];
        let from = if n >= 100 {
            0
        } else if n >= 10 {
            1
        } else {
            2
        };
        core::str::from_utf8(&self.0[from..]).unwrap_or("")
    }
}

impl Engine {
    /// Whether the machine has a sound device: the host says so once it knows.
    pub fn set_sound(&mut self, on: bool) {
        if self.volume.sound == on {
            return;
        }
        self.volume.sound = on;
        self.panel.sound = on;
        self.close_menu();
        self.menu.sound = on;
        self.relayout_panel();
        self.dirty_panel();
        self.broadcast_settings();
        self.refresh_pointer();
    }

    /// [`Setting::Volume`] or [`Setting::Muted`], valid: returns whether anything changed.
    pub(crate) fn set_volume(&mut self, level: u8, muted: bool) -> bool {
        let new = Volume {
            level,
            muted,
            ..self.volume
        };
        if new == self.volume {
            return false;
        }
        self.volume = new;
        self.dirty_panel_item(PanelHit::Volume);
        if self.menu.open {
            self.menu.dirty = true;
            self.damage.add(self.menu.rect);
        }
        self.indicator.dirty = true;
        if self.indicator.until.is_some() {
            self.damage.add(self.indicator.rect);
        }
        self.broadcast_settings();
        true
    }

    pub(crate) fn toggle_mute(&mut self) {
        self.change_setting(Setting::Muted(!self.volume.muted));
    }

    /// Louder or quieter by a step.
    pub(crate) fn step_volume(&mut self, up: bool) {
        let v = self.volume.level;
        let v = if up {
            v.saturating_add(STEP).min(100)
        } else {
            v.saturating_sub(STEP)
        };
        if v != self.volume.level {
            self.change_setting(Setting::Volume(v));
        } else if up && self.volume.muted {
            self.change_setting(Setting::Muted(false));
        }
    }

    /// The wheel over something that shows the volume: `down` pixels.
    pub(crate) fn scroll_volume(&mut self, down: i32) {
        if self.volume.sound && down != 0 {
            self.step_volume(down < 0);
        }
    }

    /// Follows the pointer along the quick menu's slider.
    pub(crate) fn drag_volume(&mut self) {
        let Some(track) = Menu::volume_track(self.look.s, self.menu.sound) else {
            return;
        };
        if !self.menu.open {
            self.grab = Grab::None;
            return;
        }
        let x = self.pointer.x - self.menu.rect.x - track.x;
        let v = ((x * 100 + track.w / 2) / track.w.max(1)).clamp(0, 100) as u8;
        self.change_setting(Setting::Volume(v));
    }

    /// The keyboard's volume keys; true if it was one.
    pub(crate) fn volume_key(&mut self, ev: &KeyEvent) -> bool {
        match ev.key {
            Key::VolumeUp => self.step_volume(true),
            Key::VolumeDown => self.step_volume(false),
            Key::Mute if ev.state == KeyState::Pressed => self.toggle_mute(),
            Key::Mute => return true,
            _ => return false,
        }
        self.show_volume();
        true
    }

    /// Brings the indicator up, or keeps it.
    fn show_volume(&mut self) {
        let s = self.look.s;
        let size = Size::new(s.px(SIZE.w), s.px(SIZE.h));
        let bottom = if self.panel_hidden() {
            self.screen.h
        } else {
            self.panel.rect.y
        };
        let r = Rect::new(
            (self.screen.w - size.w) / 2,
            bottom - s.px(28) - size.h,
            size.w,
            size.h,
        );
        if self.indicator.until.is_none() || self.indicator.rect != r {
            self.hide_volume();
            self.indicator.rect = r;
        }
        self.indicator.dirty = true;
        self.indicator.until = Some(self.now + SHOWN_MS);
        self.damage.add(r.outset(self.overlay_reach()));
    }

    pub(crate) fn hide_volume(&mut self) {
        if self.indicator.until.take().is_some() {
            self.damage
                .add(self.indicator.rect.outset(self.overlay_reach()));
        }
    }

    /// Takes the indicator away when it is time.
    pub(crate) fn tick_volume(&mut self) {
        if self.indicator.until.is_some_and(|t| self.now >= t) {
            self.hide_volume();
        }
    }
}

/// Where the volume is in the quick menu's row `r`: the icon, the slider's track and the number.
pub(crate) fn row_parts(r: Rect, s: Scale) -> (Rect, Rect, Rect) {
    let px = |v: i32| s.px(v);
    let icon = Rect::new(r.x, r.y, px(36), r.h);
    let number = Rect::new(r.right() - px(40), r.y, px(34), r.h);
    let x = r.x + px(46);
    (icon, Rect::new(x, r.y, number.x - px(10) - x, r.h), number)
}

/// Whether `p` in the row `r` is on the icon, not the slider.
pub(crate) fn on_icon(r: Rect, s: Scale, p: Point) -> bool {
    row_parts(r, s).0.contains(p)
}
