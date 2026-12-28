extern crate std;
use std::vec;
use std::vec::Vec;

use super::*;

const UNSET: Color = 0xff00_ff00;
const SCREENS: [(u32, u32); 6] = [
    (160, 160),
    (640, 480),
    (1280, 800),
    (1920, 1080),
    (1080, 1920),
    (3840, 2160),
];

struct Screen {
    w: u32,
    h: u32,
    px: Vec<Color>,
}

impl Screen {
    fn new(w: u32, h: u32) -> Self {
        Self {
            w,
            h,
            px: vec![UNSET; (w * h) as usize],
        }
    }

    fn at(&self, x: u32, y: u32) -> Color {
        self.px[(y * self.w + x) as usize]
    }
}

impl Surface for Screen {
    fn fill_rect(&mut self, x: u32, y: u32, w: u32, h: u32, c: Color) {
        assert!(w > 0 && h > 0 && x + w <= self.w && y + h <= self.h);
        for row in y..y + h {
            let at = (row * self.w + x) as usize;
            self.px[at..at + w as usize].fill(c);
        }
    }
}

#[test]
fn sine_table() {
    assert_eq!(sin_cos(0), (0, 1024));
    assert_eq!(sin_cos(30 * 64), (512, 887));
    assert_eq!(sin_cos(90 * 64), (1024, 0));
    assert_eq!(sin_cos(180 * 64), (0, -1024));
    assert_eq!(sin_cos(270 * 64), (-1024, 0));
    assert_eq!(sin_cos(TURN), (0, 1024));
    for a in 0..TURN {
        let (s, c) = sin_cos(a);
        assert!((s * s + c * c - 1024 * 1024).abs() < 6000, "{a}: {s} {c}");
        // No steps: a 64th of a degree moves neither by more than one part.
        let (s2, c2) = sin_cos(a + 1);
        assert!((s - s2).abs() <= 1 && (c - c2).abs() <= 1, "{a}");
    }
}

#[test]
fn the_clock_alone_says_where_the_satellite_is() {
    assert_eq!(angle(0), 0);
    assert_eq!(angle(1000), SPEED);
    let turn_ms = TURN as u64 * 1000 / SPEED as u64;
    assert!(angle(turn_ms) > TURN - 20 || angle(turn_ms) < 20);
    // However long the machine has been on.
    assert!(angle(u64::MAX) < TURN);
    for ms in 0..10_000 {
        let step = (angle(ms + 16) + TURN - angle(ms)) % TURN;
        assert!((140..=141).contains(&step), "{ms}: {step}");
    }
}

#[test]
fn paint_is_the_wallpaper_gradient_with_stars() {
    let mut s = Screen::new(1280, 800);
    let mut a = Splash::new(1280, 800).unwrap();
    let all = a.paint(&mut s);
    assert_eq!((all.w, all.h), (1280, 800));
    assert_eq!((a.background(0), a.background(799)), (TOP, BOTTOM));
    assert!(!s.px.contains(&UNSET));
    let stars = (0..800)
        .flat_map(|y| (0..1280).map(move |x| (x, y)))
        .filter(|&(x, y)| s.at(x, y) != a.background(y))
        .count();
    assert!((100..400).contains(&stars), "{stars} pixels of stars");
}

#[test]
fn fades_in_to_a_satellite_in_its_colour() {
    for (w, h) in SCREENS {
        let mut blank = Screen::new(w, h);
        let mut a = Splash::new(w, h).unwrap();
        a.paint(&mut blank);
        let mut s = Screen::new(w, h);
        a.paint(&mut s);
        a.frame(&mut s, 0, 700);
        assert!(s.px == blank.px, "frame 0 shows only the ground");
        for t in 1..=FADE {
            a.frame(&mut s, t, 700 + t * 140);
        }
        let (x, y, r) = a.satellite(700 + FADE * 140);
        assert!(x > w as i32 * 8 && r >= 16);
        assert_eq!(s.at(x as u32 / 16, y as u32 / 16), SATELLITE, "{w}x{h}");
    }
}

#[test]
fn moving_frames_leave_nothing_behind() {
    for (w, h) in [(160, 160), (800, 600), (1920, 1080)] {
        let mut played = Screen::new(w, h);
        let mut a = Splash::new(w, h).unwrap();
        a.paint(&mut played);
        for t in 0..260 {
            // Not evenly: the kernel's thread runs when it can.
            let at = angle(t as u64 * 17 + (t as u64 % 5) * 9);
            a.frame(&mut played, t, at);
            if t < FADE || t % 20 > 1 {
                continue;
            }
            // The same frame drawn straight onto the ground.
            let mut fresh = Screen::new(w, h);
            let mut b = Splash::new(w, h).unwrap();
            b.paint(&mut fresh);
            b.frame(&mut fresh, t, at);
            assert!(played.px == fresh.px, "{w}x{h} frame {t}");
        }
    }
}

#[test]
fn frames_change_only_the_area_they_report() {
    for (w, h) in SCREENS {
        let mut s = Screen::new(w, h);
        let mut a = Splash::new(w, h).unwrap();
        a.paint(&mut s);
        a.frame(&mut s, FADE, 0);
        for t in 1..40 {
            let before = s.px.clone();
            let area = a.frame(&mut s, FADE + t, t * 700).unwrap();
            assert!(area.w < w && area.h < h, "a small part of the screen");
            for (i, (old, new)) in before.iter().zip(&s.px).enumerate() {
                let (x, y) = (i as u32 % w, i as u32 / w);
                let inside = (area.x..area.x + area.w).contains(&x)
                    && (area.y..area.y + area.h).contains(&y);
                assert!(old == new || inside, "{w}x{h} frame {t}: {x},{y}");
            }
        }
    }
}

#[test]
fn screens_too_small_or_absurd_are_left_alone() {
    assert!(Splash::new(159, 600).is_none());
    assert!(Splash::new(800, 100).is_none());
    assert!(Splash::new(u32::MAX, u32::MAX).is_none());
    assert!(Splash::new(MIN_SIDE, MIN_SIDE).is_some());
    // The largest: no arithmetic overflows (the tests check for it).
    let a = Splash::new(16384, 16384).unwrap();
    for at in 0..TURN {
        a.satellite(at);
    }
}
