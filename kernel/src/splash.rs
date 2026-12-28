//! The first part of the boot animation (drawn by `sora_splash`) on the primary display: a
//! satellite among stars. The compositor goes on from there (`sora_intro`).
//!
//! A thread started right after the `display` stage; boot does not wait for it. It ends when
//! user space takes the screen (maps the framebuffer, presents or changes the mode:
//! [`screen_taken`], called by `object::display`) and stops moving after [`MAX_FRAMES`],
//! leaving the last one up. Where the satellite is depends on the clock alone, so that whoever
//! takes the screen knows it. `nosplash` turns it off, and boots that use the screen for
//! something else (`test`, `utest`, `gfxdemo`, `archtest`) have none.

use core::sync::atomic::{AtomicBool, Ordering};
use core::time::Duration;

use sora_splash::{Color, Splash, Surface};

use crate::drivers::display::{self, DisplayDevice, Framebuffer, Rect};
use crate::sync::Mutex;
use crate::time::{Instant, now_ns};
use crate::{bootargs, info, sched, warn};

const FRAME: Duration = Duration::from_millis(16);
/// About 10 s: a boot that takes longer keeps the last frame (nothing spins for ever).
const MAX_FRAMES: u32 = 625;

/// What [`Player::play`] did: the frames presented and where the satellite is in the last.
#[derive(Default)]
struct Played {
    frames: u32,
    #[cfg_attr(not(feature = "selftest"), allow(dead_code))]
    satellite: (u32, u32),
}

/// The player of the boot's animation.
static BOOT: Player = Player::new();

/// The framebuffer as the animation draws on it.
struct Screen<'a>(&'a Framebuffer);

impl Surface for Screen<'_> {
    fn fill_rect(&mut self, x: u32, y: u32, w: u32, h: u32, c: Color) {
        self.0.fill_rect(Rect::new(x, y, w, h), 0xff00_0000 | c);
    }
}

/// An animation that can be told to leave the screen alone.
struct Player {
    stopped: AtomicBool,
    /// Held while a frame is drawn and presented.
    drawing: Mutex<()>,
}

impl Player {
    const fn new() -> Self {
        Self {
            stopped: AtomicBool::new(false),
            drawing: Mutex::new(()),
        }
    }

    /// Once this returns the animation does not touch the screen again. Thread context.
    fn stop(&self) {
        self.stopped.store(true, Ordering::Release);
        drop(self.drawing.lock());
    }

    fn stopped(&self) -> bool {
        self.stopped.load(Ordering::Acquire)
    }

    /// Plays up to `frames` frames on `d`, until [`stop`](Self::stop).
    fn play(&self, d: &dyn DisplayDevice, frames: u32) -> Played {
        let mut played = Played::default();
        let fb = d.framebuffer();
        let m = fb.mode();
        let Some(mut splash) = Splash::new(m.width, m.height) else {
            return played;
        };
        let mut screen = Screen(&fb);
        for t in 0..frames {
            {
                let _drawing = self.drawing.lock();
                if self.stopped() {
                    return played;
                }
                let whole = (t == 0).then(|| splash.paint(&mut screen));
                let angle = sora_splash::angle(now_ns() / 1_000_000);
                let moved = splash.frame(&mut screen, t, angle);
                if let Some(a) = whole.or(moved)
                    && let Err(e) = d.present(&[Rect::new(a.x, a.y, a.w, a.h)])
                {
                    warn!("splash: present: {:?}", e);
                    return played;
                }
                let (x, y, _) = splash.satellite(angle);
                played = Played {
                    frames: t + 1,
                    satellite: (x as u32 / 16, y as u32 / 16),
                };
            }
            sched::sleep(FRAME);
        }
        played
    }
}

/// `LATE_INIT` stage.
pub fn start() {
    const OTHER_USES: [&str; 5] = ["nosplash", "test", "utest", "gfxdemo", "archtest"];
    if OTHER_USES.iter().any(|a| bootargs::has(a)) {
        return;
    }
    let Some(d) = display::get() else { return };
    let play = move || {
        let t = Instant::now();
        let n = BOOT.play(d, MAX_FRAMES).frames;
        info!(
            "splash: {} frames in {} ms{}",
            n,
            t.elapsed().as_millis(),
            if BOOT.stopped() {
                ", screen taken by user space"
            } else {
                ""
            }
        );
    };
    if let Err(e) = sched::spawn("splash", play) {
        warn!("splash: no thread: {:?}", e);
    }
}

/// User space is about to use the screen: the animation is over.
pub fn screen_taken() {
    BOOT.stop();
}

#[cfg(feature = "selftest")]
mod tests {
    use alloc::sync::Arc;

    use super::*;
    use crate::kprint;

    const MARK: u32 = 0xff12_3456;

    fn pixel(fb: &Framebuffer, x: u32, y: u32) -> u32 {
        let at = (y * (fb.mode().stride / 4) + x) as usize;
        // SAFETY: (x, y) is on the screen, inside the framebuffer's pages.
        unsafe { fb.as_ptr().add(at).read_volatile() }
    }

    crate::ktest!(
        fn splash_draws_and_leaves_a_stopped_screen_alone() {
            let Some(d) = display::get() else {
                kprint!("  no display, skipped\n");
                return;
            };
            let fb = d.framebuffer();
            let m = fb.mode();
            if Splash::new(m.width, m.height).is_none() {
                kprint!("  screen too small, skipped\n");
                return;
            }
            let player = Player::new();
            let frames = sora_splash::FADE + 2;
            let played = player.play(d, frames);
            assert_eq!(played.frames, frames);
            d.wait_presented();
            let (x, y) = played.satellite;
            assert_eq!(pixel(&fb, x, y), 0xff00_0000 | sora_splash::SATELLITE);

            player.stop();
            fb.put(x, y, MARK);
            assert_eq!(player.play(d, frames).frames, 0);
            assert_eq!(pixel(&fb, x, y), MARK);
        }
    );

    crate::ktest!(
        fn splash_stops_while_playing() {
            let Some(d) = display::get() else {
                kprint!("  no display, skipped\n");
                return;
            };
            let fb = d.framebuffer();
            let m = fb.mode();
            if Splash::new(m.width, m.height).is_none() {
                kprint!("  screen too small, skipped\n");
                return;
            }
            // Inside the first frame, which covers the whole screen.
            let (x, y) = (m.width / 2, m.height / 2);
            let player = Arc::new(Player::new());
            let thread = {
                let player = player.clone();
                sched::spawn("splash-test", move || {
                    // Far longer than the test lets it run.
                    assert!(player.play(d, MAX_FRAMES).frames < MAX_FRAMES);
                })
                .expect("thread")
            };
            sched::sleep(FRAME * 4);
            player.stop();
            // No frame from here on: the mark stays.
            fb.put(x, y, MARK);
            sched::sleep(FRAME * 4);
            assert_eq!(pixel(&fb, x, y), MARK);
            thread.join();
        }
    );
}
