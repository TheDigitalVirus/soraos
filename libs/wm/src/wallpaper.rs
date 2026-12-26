//! The desktop's wallpaper: which one is chosen, the one the host is making, the cross-fade to
//! it and the slideshow's timer.
//!
//! The engine draws none itself: the host makes every one off the frame loop
//! ([`HostAction::LoadWallpaper`]) and hands it over ([`Engine::wallpaper_loaded`]), so neither a
//! photo nor a 4K drawing holds a frame up. Until it arrives the old wallpaper stays (at the
//! start, a plain colour). A picture that cannot be read gives way to the default, without
//! saving that. A new wallpaper fades in over [`FADE_MS`] unless motion is reduced. The
//! slideshow ([`sora_proto::Settings::wallpaper_minutes`]) asks the host for the next one
//! ([`HostAction::NextWallpaper`]) that long after the last change.

use alloc::string::String;

use sora_gfx::{Filter, Size, Surface};
use sora_proto::BUILTIN_WALLPAPERS;

use crate::HostAction;
use crate::engine::Engine;

/// How long a new wallpaper takes to fade in.
pub const FADE_MS: u64 = 400;

/// The wallpaper's state (its pixels are [`Engine::wallpaper`]).
pub(crate) struct Wall {
    /// The setting: a built-in id or a picture's path.
    pub(crate) name: String,
    /// Slideshow interval (0: never).
    pub(crate) minutes: u16,
    /// What the host is making: name, size, dark version. `true`: replaces the old one at once
    /// (the same wallpaper for another screen size).
    pending: Option<(String, Size, bool, bool)>,
    /// A cross-fade: to, start (ms), how far it is (0..=256).
    fade: Option<(Surface<'static>, u64, u32)>,
    /// When the slideshow next moves on (ms).
    next_change: Option<u64>,
    /// The plain colour of the start is on the screen (no wallpaper yet).
    plain: bool,
}

impl Wall {
    pub(crate) fn new(name: &str, minutes: u16) -> Wall {
        let name = if sora_proto::wallpaper_ok(name) {
            name
        } else {
            BUILTIN_WALLPAPERS[0]
        };
        Wall {
            name: String::from(name),
            minutes: minutes.min(sora_proto::MAX_WALLPAPER_MINUTES),
            pending: None,
            fade: None,
            next_change: None,
            plain: true,
        }
    }

    pub(crate) fn fading(&self) -> bool {
        self.fade.is_some()
    }

    pub(crate) fn next_change(&self) -> Option<u64> {
        self.next_change
    }
}

/// The colour shown until the first wallpaper arrives: about that of the default one.
fn plain(size: Size, dark: bool) -> Surface<'static> {
    let mut s = Surface::new(size.w, size.h);
    s.pixels_mut()
        .fill(if dark { 0xff0c_1430 } else { 0xffdb_e6fb });
    s
}

/// `a` → `b` by `k` / 256 (opaque pixels), two channels at a time.
#[inline(always)]
fn blend(a: u32, b: u32, k: u32) -> u32 {
    let two = |m: u32| (((a & m) * (256 - k) + (b & m) * k) >> 8) & m;
    0xff00_0000 | two(0x00ff_00ff) | two(0x0000_ff00)
}

impl Engine {
    /// The start (from [`Engine::new`]): a plain colour, the chosen wallpaper asked for.
    pub(crate) fn initial_wallpaper(&mut self) {
        self.wallpaper = plain(self.screen, self.look.dark);
        self.request_wallpaper(false);
        self.arm_slideshow();
    }

    /// Asks the host for the wallpaper [`Wall::name`] as the screen and the theme are now.
    fn request_wallpaper(&mut self, at_once: bool) {
        // Pictures are the same in both themes.
        let dark = self.look.dark && sora_proto::wallpaper_picture(&self.wall.name).is_none();
        let (name, size) = (self.wall.name.clone(), self.screen);
        self.wall.pending = Some((name.clone(), size, dark, at_once));
        self.actions
            .push_back(HostAction::LoadWallpaper { name, size, dark });
    }

    fn arm_slideshow(&mut self) {
        self.wall.next_change =
            (self.wall.minutes > 0).then(|| self.now + self.wall.minutes as u64 * 60_000);
    }

    /// Changes to wallpaper `name` (valid) once the host has made it. Restarts the slideshow's
    /// wait.
    fn show_wallpaper(&mut self, name: &str) {
        self.wall.name = String::from(name);
        self.request_wallpaper(false);
        self.arm_slideshow();
        self.broadcast_settings();
    }

    /// The host made (or could not make: `None`) the wallpaper asked for with
    /// [`HostAction::LoadWallpaper`]. One that is no longer wanted (another one chosen meanwhile,
    /// the screen or the theme changed) is ignored: returns whether it was used.
    pub fn wallpaper_loaded(
        &mut self,
        now: u64,
        name: &str,
        size: Size,
        dark: bool,
        made: Option<Surface<'static>>,
    ) -> bool {
        self.now = self.now.max(now);
        let Some((_, _, _, at_once)) = self
            .wall
            .pending
            .as_ref()
            .filter(|(n, s, d, _)| n == name && *s == size && *d == dark)
        else {
            return false;
        };
        let at_once = *at_once;
        self.wall.pending = None;
        match made {
            Some(s) if s.size() == self.screen => {
                self.wall.plain = false;
                // Before the first frame there is nothing on the screen to fade from.
                if at_once || self.reduce_motion || self.last_frame.is_none() {
                    self.wall.fade = None;
                    self.wallpaper = s;
                } else {
                    // From what is on the screen now, a fade in progress included.
                    self.wall.fade = Some((s, self.now, 0));
                }
                self.damage_all();
            }
            _ if name != BUILTIN_WALLPAPERS[0] => {
                // Unreadable (gone, damaged): the default instead, not saved, so the picture is
                // tried again next time.
                self.wall.name = String::from(BUILTIN_WALLPAPERS[0]);
                self.request_wallpaper(at_once);
                self.broadcast_settings();
            }
            _ => {}
        }
        true
    }

    /// Advances a cross-fade to `now` (from [`Engine::render`]).
    pub(crate) fn step_wallpaper(&mut self, now: u64) {
        let Some((to, start, done)) = &mut self.wall.fade else {
            return;
        };
        let t = now.saturating_sub(*start);
        if t < FADE_MS {
            // Smoothstep, so that it starts and ends gently. What is on the screen is already
            // `done` of the way: it goes the part of the rest that is due, without a third
            // copy of the screen.
            let x = t as f32 / FADE_MS as f32;
            let due = (x * x * (3.0 - 2.0 * x) * 256.0) as u32;
            if due <= *done {
                return;
            }
            let k = (due - *done) * 256 / (256 - *done);
            *done = due;
            for (d, &b) in self.wallpaper.pixels_mut().iter_mut().zip(to.pixels()) {
                *d = blend(*d, b, k);
            }
        } else if let Some((to, ..)) = self.wall.fade.take() {
            self.wallpaper = to;
        }
        self.damage_all();
    }

    /// The slideshow's next wallpaper, chosen by the host after [`HostAction::NextWallpaper`]
    /// (not saved). Invalid names are ignored.
    pub fn rotate_wallpaper(&mut self, name: &str) {
        if sora_proto::wallpaper_ok(name) && name != self.wall.name {
            self.show_wallpaper(name);
        }
    }

    /// The slideshow's timer (from [`Engine::tick`]).
    pub(crate) fn tick_wallpaper(&mut self) {
        if self.wall.next_change.is_some_and(|t| self.now >= t) {
            // Set again now: if the host finds nothing else to show, it is asked again later.
            self.arm_slideshow();
            self.actions.push_back(HostAction::NextWallpaper {
                current: self.wall.name.clone(),
            });
        }
    }

    /// [`sora_proto::Setting::Wallpaper`], a valid name: returns whether it changed.
    pub(crate) fn set_wallpaper(&mut self, name: &str) -> bool {
        if name == self.wall.name {
            return false;
        }
        self.show_wallpaper(name);
        true
    }

    /// [`sora_proto::Setting::WallpaperMinutes`], a valid value: returns whether it changed.
    pub(crate) fn set_wallpaper_minutes(&mut self, m: u16) -> bool {
        if m == self.wall.minutes {
            return false;
        }
        self.wall.minutes = m;
        self.arm_slideshow();
        self.broadcast_settings();
        true
    }

    /// After a mode change: the old one stretched until the host has made it for the new size.
    pub(crate) fn wallpaper_resized(&mut self) {
        let old = match self.wall.fade.take() {
            Some((to, ..)) => to,
            None => core::mem::replace(&mut self.wallpaper, Surface::new(0, 0)),
        };
        self.wallpaper = if self.wall.plain {
            plain(self.screen, self.look.dark)
        } else {
            let mut s = Surface::new(self.screen.w, self.screen.h);
            let all = s.bounds();
            s.canvas()
                .blit_scaled(&old.view(), old.bounds(), all, Filter::Nearest);
            s
        };
        self.request_wallpaper(true);
    }

    /// After a theme change: the built-in ones have a version for each; pictures stay.
    pub(crate) fn wallpaper_theme_changed(&mut self) {
        if self.wall.plain {
            self.wallpaper = plain(self.screen, self.look.dark);
        }
        if sora_proto::wallpaper_picture(&self.wall.name).is_none() {
            self.request_wallpaper(false);
        }
    }
}
