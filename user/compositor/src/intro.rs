//! The compositor's part of the boot animation (`sora_intro`), played once before the first
//! desktop frame. The kernel's part (`sora_splash`) is on the screen until the framebuffer is
//! mapped, and this one goes on from it.

use sora_gfx::Canvas;
use sora_intro::{Fonts, Intro, LENGTH};
use sora_rt::display::{Display, Framebuffer, Rect};
use sora_rt::input::{EV_KEY, InputEvent, InputQueue, KEY_PRESSED};
use sora_rt::println;
use sora_rt::time::{Duration, Instant, sleep_until};

/// Between two frames; a slower machine shows fewer, in the same time.
const FRAME: Duration = Duration::from_micros(16_667);
/// A frame that takes longer than this to reach the screen is not waited for.
const PRESENT_WAIT: Duration = Duration::from_millis(200);

/// Plays it. A key or a click ends it at once; input meanwhile goes nowhere else.
pub fn play(display: &Display, input: &InputQueue, fb: &mut Framebuffer, fonts: &sora_ui::Fonts) {
    let (w, h, stride) = (fb.width() as i32, fb.height() as i32, fb.stride());
    let start = Instant::now();
    let Some(mut intro) = Intro::new(w, h, start.as_nanos() / 1_000_000) else {
        return;
    };
    let fonts = Fonts {
        sans: fonts.ui,
        mono: fonts.mono,
    };
    let mut frames = 0u32;
    let skipped = loop {
        let at = Instant::now();
        // The last frame is the finished picture, however late.
        let t = (at - start).as_secs_f32().min(LENGTH);
        let Some(mut canvas) = Canvas::new(fb.pixels(), w, h, stride) else {
            return;
        };
        let a = if frames == 0 {
            intro.paint(&mut canvas);
            sora_gfx::Rect::new(0, 0, w, h)
        } else {
            intro.area()
        };
        intro.frame(&mut canvas, fonts, t);
        let r = Rect::new(a.x as u32, a.y as u32, a.w as u32, a.h as u32);
        if let Err(e) = display.present(&[r]) {
            println!("compositor: boot animation: present failed: {:?}", e);
            return;
        }
        frames += 1;
        let _ = display.wait_present_done(Some(Instant::after(PRESENT_WAIT)));
        if pressed(input) {
            break true;
        }
        if t >= LENGTH {
            break false;
        }
        sleep_until(at + FRAME);
    };
    println!(
        "compositor: boot animation, {} frames in {} ms{}",
        frames,
        (Instant::now() - start).as_millis(),
        if skipped { ", skipped" } else { "" }
    );
}

/// Takes what is in the queue: was a key or a button pressed?
fn pressed(input: &InputQueue) -> bool {
    let mut evs = [InputEvent::default(); 32];
    let mut any = false;
    // Bounded: a device that never stops must not hold the desktop back.
    for _ in 0..16 {
        match input.read(&mut evs) {
            Ok(0) | Err(_) => break,
            Ok(n) => {
                any |= evs[..n]
                    .iter()
                    .any(|e| e.ev_type == EV_KEY && e.value == KEY_PRESSED);
            }
        }
    }
    any
}
