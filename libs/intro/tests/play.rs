//! The animation on whole screens: it starts from the kernel's picture, stays in its area and
//! ends with everything in place.

use std::sync::LazyLock;

use sora_gfx::{Color, Font, Rect, Surface};
use sora_intro::{Fonts, Intro, LENGTH};
use sora_splash::Splash;

const SCREENS: [(i32, i32); 6] = [
    (160, 160),
    (640, 480),
    (1280, 800),
    (1920, 1080),
    (1080, 1920),
    (3840, 2160),
];

static SANS: LazyLock<Font<'static>> = LazyLock::new(|| font("Lato-Regular.ttf"));
static MONO: LazyLock<Font<'static>> = LazyLock::new(|| font("SourceCodePro-Regular.ttf"));

fn font(name: &str) -> Font<'static> {
    let path = format!("{}/../../assets/fonts/{name}", env!("CARGO_MANIFEST_DIR"));
    Font::from_vec(std::fs::read(path).unwrap()).unwrap()
}

fn fonts() -> Fonts<'static, 'static> {
    Fonts {
        sans: &SANS,
        mono: &MONO,
    }
}

struct Screen(Surface<'static>);

impl Screen {
    fn at(&self, x: i32, y: i32) -> u32 {
        self.0.pixel(x, y).unwrap() & 0xff_ffff
    }
}

impl sora_splash::Surface for Screen {
    fn fill_rect(&mut self, x: u32, y: u32, w: u32, h: u32, c: u32) {
        let r = Rect::new(x as i32, y as i32, w as i32, h as i32);
        self.0.canvas().fill_rect(r, Color::hex(c));
    }
}

/// The screen as the kernel leaves it `ms` after the machine started.
fn kernel(w: i32, h: i32, ms: u64) -> (Screen, Splash) {
    let mut s = Screen(Surface::new(w, h));
    let mut k = Splash::new(w as u32, h as u32).unwrap();
    k.paint(&mut s);
    k.frame(&mut s, sora_splash::FADE, sora_splash::angle(ms));
    (s, k)
}

/// Seconds into the animation of every frame at 60 per second.
fn times() -> impl Iterator<Item = f32> {
    (0..=(LENGTH * 60.0) as i32).map(|i| i as f32 / 60.0)
}

fn far(a: u32, b: u32) -> i32 {
    (0..3)
        .map(|i| ((a >> (8 * i) & 0xff) as i32 - (b >> (8 * i) & 0xff) as i32).abs())
        .max()
        .unwrap()
}

#[test]
fn goes_on_from_the_kernels_picture() {
    for (w, h) in SCREENS {
        for ms in [0, 333, 700, 1234, 2500, 999_999] {
            let (left, k) = kernel(w, h, ms);
            let mut intro = Intro::new(w, h, ms).unwrap();
            let mut s = Screen(Surface::new(w, h));
            intro.paint(&mut s.0.canvas());
            intro.frame(&mut s.0.canvas(), fonts(), 0.0);
            // The satellite is where it was: the same pixels but at its edge and on its trail.
            let (x, y, r) = k.satellite(sora_splash::angle(ms));
            let (x, y, r) = (x / 16, y / 16, r / 16);
            assert!(
                far(s.at(x, y), sora_splash::SATELLITE) < 3,
                "{w}x{h} at {ms}"
            );
            let half = r * 2 / 3;
            for (dx, dy) in [(-half, 0), (half, 0), (0, -half), (0, half)] {
                let d = far(s.at(x + dx, y + dy), left.at(x + dx, y + dy));
                assert!(r < 4 || d < 12, "{w}x{h} at {ms}: {d} at {dx},{dy}");
            }
            // And nothing else moved or changed.
            let near = intro.area().w / 3;
            for py in 0..h {
                for px in 0..w {
                    let d = far(s.at(px, py), left.at(px, py));
                    let close = (px - x).abs() < near && (py - y).abs() < near;
                    assert!(d == 0 || close, "{w}x{h} at {ms}: {px},{py} by {d}");
                }
            }
        }
    }
}

#[test]
fn frames_stay_in_the_area_with_no_seam() {
    for (w, h) in SCREENS {
        let mut intro = Intro::new(w, h, 400).unwrap();
        let mut s = Screen(Surface::new(w, h));
        intro.paint(&mut s.0.canvas());
        let ground = Surface::new(w, h);
        let mut ground = Screen(ground);
        intro.paint(&mut ground.0.canvas());
        let a = intro.area();
        for t in times() {
            intro.frame(&mut s.0.canvas(), fonts(), t);
            for y in 0..h {
                for x in 0..w {
                    let inside = x > a.x && x < a.right() - 1 && y > a.y && y < a.bottom() - 1;
                    if !inside {
                        let d = far(s.at(x, y), ground.at(x, y));
                        assert!(d <= 1, "{w}x{h} at {t}: {x},{y} differs by {d}");
                    }
                }
            }
        }
    }
}

#[test]
fn a_frame_does_not_depend_on_the_ones_before() {
    let (w, h) = (1280, 800);
    let mut played = Intro::new(w, h, 400).unwrap();
    let mut s = Screen(Surface::new(w, h));
    played.paint(&mut s.0.canvas());
    for t in times().step_by(7).chain([LENGTH]) {
        played.frame(&mut s.0.canvas(), fonts(), t);
        let mut fresh = Intro::new(w, h, 400).unwrap();
        let mut f = Screen(Surface::new(w, h));
        fresh.paint(&mut f.0.canvas());
        fresh.frame(&mut f.0.canvas(), fonts(), t);
        assert!(s.0.pixels() == f.0.pixels(), "at {t}");
    }
}

#[test]
fn ends_with_everything_in_place() {
    // The design's own size: its coordinates are pixels.
    let (w, h) = (1920, 1080);
    let mut intro = Intro::new(w, h, 0).unwrap();
    let mut s = Screen(Surface::new(w, h));
    intro.paint(&mut s.0.canvas());
    let bright = |s: &Screen, r: Rect| {
        (r.y..r.bottom())
            .flat_map(|y| (r.x..r.right()).map(move |x| (x, y)))
            .filter(|&(x, y)| (s.at(x, y) & 0xff) > 0xb0)
            .count()
    };
    let name = Rect::new(800, 660, 320, 60);
    let motto = Rect::new(800, 745, 320, 24);
    intro.frame(&mut s.0.canvas(), fonts(), 0.4);
    assert_eq!((bright(&s, name), bright(&s, motto)), (0, 0));
    intro.frame(&mut s.0.canvas(), fonts(), LENGTH);
    // The atom in the middle, the first and the last one of the row across the middle.
    assert!(
        far(s.at(960, 420), 0x4C_C9F0) < 12,
        "{:06x}",
        s.at(960, 420)
    );
    let step = 2.35 * 14.2;
    for x in [960.0 - 2.0 * step, 960.0 + 2.0 * step] {
        assert!(s.at(x as i32, 420) & 0xff > 0xa0, "an atom at {x}");
    }
    assert!(bright(&s, name) > 3000, "the name");
    assert!(bright(&s, motto) > 300, "what it stands for");
    // The bar, full: blue at one end, the colour of rust at the other.
    let (l, r) = (s.at(806, 838), s.at(1112, 838));
    assert!(l & 0xff > 0xa0 && r >> 16 > 0xc0, "{l:06x} {r:06x}");
}

#[test]
fn a_screen_it_does_not_fit_has_none() {
    assert!(Intro::new(159, 600, 0).is_none());
    assert!(Intro::new(0, -4, 0).is_none());
    assert!(Intro::new(1 << 20, 1 << 20, 0).is_none());
}

/// Times beyond both ends (a late frame, a clock that stood still) are frames like any other.
#[test]
fn any_time_is_a_frame() {
    let mut intro = Intro::new(800, 600, u64::MAX).unwrap();
    let mut s = Surface::new(800, 600);
    for t in [-1.0, 0.0, LENGTH, 60.0, 3600.0] {
        intro.frame(&mut s.canvas(), fonts(), t);
    }
}
