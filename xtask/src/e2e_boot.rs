//! `cargo xtask e2e`, boot phase: the boot animation (`sora_splash` in the kernel, `sora_intro` in
//! the compositor). Four boots:
//!
//! 1. As a person sees it: the kernel's part ends when the compositor takes the screen, whose part
//!    plays to its end. The name, the line under it and the ground are on the screen exactly as
//!    the host draws them with the same library.
//! 2. A key ends it.
//! 3. `reducemotion`: the desktop comes without the compositor's part.
//! 4. `nosplash`: without either.
//!
//! That a desktop restarted after a crash does not play it again is checked by the desktop phase.
//! Screenshot: `target/e2e/boot-1-animation.png`.

use std::path::Path;
use std::time::{Duration, Instant};

use sora_gfx::{Font, Rect, Surface};
use sora_intro::{Fonts, Intro, LENGTH};

use crate::e2e::{Image, Report, shot};
use crate::screenshot::{Session, SessionOpts};

/// The kernel's line when the compositor takes the screen, and the compositor's two.
const TAKEN: &str = "screen taken by user space";
const PLAYED: &str = "compositor: boot animation, ";
const READY: &str = "compositor: ready";

struct Phase<'a> {
    rest: &'a [String],
    quiet: bool,
    out: &'a Path,
    bad: usize,
}

impl Phase<'_> {
    fn boot(&self, append: &str, ready: &str) -> Result<Session, String> {
        let mut common = crate::parse(self.rest)?;
        let mut append = String::from(append);
        if !common.append.is_empty() {
            append.push(' ');
            append.push_str(&std::mem::take(&mut common.append));
        }
        Session::start(&SessionOpts {
            common,
            ready: ready.into(),
            quiet: self.quiet,
            append,
        })
    }

    /// Ends a boot: keeps its log, counts the kernel's warnings and errors.
    fn finish(&mut self, s: Session, n: u32) -> Vec<String> {
        let log = s.serial_lines();
        let path = self.out.join(format!("serial-boot-{n}.log"));
        let _ = std::fs::write(path, log.join("\n") + "\n");
        s.quit();
        self.bad += crate::e2e::bad_log_lines(&log);
        log
    }
}

fn has(log: &[String], text: &str) -> bool {
    log.iter().any(|l| l.contains(text))
}

/// Frames, milliseconds and whether it was skipped, from the compositor's line.
fn played(log: &[String]) -> Option<(u32, u32, bool)> {
    let l = log.iter().find_map(|l| l.split_once(PLAYED))?.1;
    let mut n = l.split_whitespace().filter_map(|w| w.parse::<u32>().ok());
    Some((n.next()?, n.next()?, l.contains("skipped")))
}

/// The end of the animation, drawn here.
fn finished(w: u32, h: u32) -> Result<Surface<'static>, String> {
    let font = |name: &str| {
        let path = crate::root().join("assets/fonts").join(name);
        let data = std::fs::read(&path).map_err(|e| format!("{}: {e}", path.display()))?;
        Font::from_vec(data).map_err(|e| format!("{name}: {e:?}"))
    };
    let (sans, mono) = (
        font("Lato-Regular.ttf")?,
        font("SourceCodePro-Regular.ttf")?,
    );
    let fonts = Fonts {
        sans: &sans,
        mono: &mono,
    };
    let mut s = Surface::new(w as i32, h as i32);
    let mut intro = Intro::new(w as i32, h as i32, 0).ok_or("no animation on this screen")?;
    intro.paint(&mut s.canvas());
    intro.frame(&mut s.canvas(), fonts, LENGTH);
    Ok(s)
}

/// Pixels of `r` that are not as in `want`.
fn wrong(img: &Image, want: &Surface, r: Rect) -> usize {
    let far =
        |a: u32, b: u32| (0..3).any(|k| (a >> (8 * k) & 0xff).abs_diff(b >> (8 * k) & 0xff) > 1);
    (r.y..r.bottom())
        .flat_map(|y| (r.x..r.right()).map(move |x| (x, y)))
        .filter(|&(x, y)| far(img.at(x as u32, y as u32), want.pixel(x, y).unwrap_or(0)))
        .count()
}

pub fn run(rest: &[String], quiet: bool, out: &Path) -> Result<(Report, usize), String> {
    let mut r = Report::default();
    let mut p = Phase {
        rest,
        quiet,
        out,
        bad: 0,
    };

    // 1. To its end.
    let mut s = p.boot("", TAKEN)?;
    let (w, h) = s.screen;
    let want = finished(w, h)?;
    // The design is 1920x1080, scaled to fit and centred. The name and the line under it, where
    // no satellite passes; and the ground beside them.
    let k = (w as f32 / 1920.0).min(h as f32 / 1080.0);
    let at = |x: f32, y: f32| {
        let (ox, oy) = ((w as f32 - 1920.0 * k) / 2.0, (h as f32 - 1080.0 * k) / 2.0);
        ((ox + x * k) as i32, (oy + y * k) as i32)
    };
    let (x0, y0) = at(560.0, 650.0);
    let (x1, y1) = at(1360.0, 780.0);
    let name = Rect::from_ltrb(x0, y0, x1, y1);
    let mut best = usize::MAX;
    let until = Instant::now() + Duration::from_secs(30);
    while best > 0 && Instant::now() < until && !has(&s.serial_lines(), READY) {
        best = best.min(wrong(&shot(&mut s, "boot-1-animation", out)?, &want, name));
    }
    r.check(best == 0, || {
        format!("the name was never on the screen as the host draws it (at best {best} pixels off)")
    });
    s.wait_serial(READY, Duration::from_secs(30))?;
    let log = p.finish(s, 1);
    r.check(has(&log, "splash: ") && has(&log, TAKEN), || {
        "the kernel's part did not play".into()
    });
    let l = played(&log);
    let full = (LENGTH * 1000.0) as u32;
    r.check(
        l.is_some_and(|(n, ms, skipped)| n >= 8 && (full..full + 2000).contains(&ms) && !skipped),
        || format!("the compositor's part, frames and ms: {l:?}"),
    );

    // 2. A key ends it, whatever the key.
    let mut s = p.boot("", TAKEN)?;
    s.chord(&["spc"])?;
    s.wait_serial(READY, Duration::from_secs(30))?;
    let l = played(&p.finish(s, 2));
    r.check(
        l.is_some_and(|(_, ms, skipped)| skipped && ms < full),
        || format!("after a key, frames and ms: {l:?}"),
    );

    // 3 and 4. Without.
    let s = p.boot("reducemotion", READY)?;
    let log = p.finish(s, 3);
    r.check(has(&log, TAKEN) && !has(&log, PLAYED), || {
        "reducemotion: the kernel's part only was expected".into()
    });
    let s = p.boot("nosplash", READY)?;
    let log = p.finish(s, 4);
    r.check(!has(&log, "splash: ") && !has(&log, PLAYED), || {
        "nosplash: an animation played".into()
    });
    Ok((r, p.bad))
}
