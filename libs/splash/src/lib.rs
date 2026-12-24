//! The SORAOS boot animation: a satellite going round a planet, the name under them, on the
//! dark wallpaper's gradient. Pixels only (a [`Surface`] to draw on), integer arithmetic: the
//! kernel plays it on the display, the tests on a buffer. No progress bar: boot is often over
//! before one would fill.
//!
//! [`Splash::paint`] covers the screen once; [`Splash::frame`] then redraws only what moves,
//! so a display that scans the framebuffer out directly does not flicker.

#![cfg_attr(not(test), no_std)]

/// `0x00RRGGBB`.
pub type Color = u32;

/// The dark wallpaper's gradient (`sora_wm`), top and bottom.
pub const TOP: Color = 0x07_0B1C;
pub const BOTTOM: Color = 0x10_1B44;
pub const ORBIT: Color = 0x24_507E;
pub const PLANET: Color = 0x1D_4E8F;
pub const HIGHLIGHT: Color = 0x4C_C9F0;
pub const SATELLITE: Color = 0xD8_F4FF;
pub const TEXT: Color = 0xDC_E8FF;

/// Frames of the fade in.
pub const FADE: u32 = 4;
/// Degrees the satellite moves per frame.
pub const STEP: i32 = 7;
/// Discs in the satellite's trail, the satellite itself included.
const TRAIL: usize = 6;
/// Smallest width and height it draws on.
pub const MIN_SIDE: u32 = 160;

/// Where the animation draws. Rectangles given to it lie inside the screen.
pub trait Surface {
    fn fill_rect(&mut self, x: u32, y: u32, w: u32, h: u32, c: Color);
}

/// A rectangle of the screen that changed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Area {
    pub x: u32,
    pub y: u32,
    pub w: u32,
    pub h: u32,
}

/// `sin(degrees) * 1024`, 0 to 90.
const SIN: [i32; 91] = [
    0, 18, 36, 54, 71, 89, 107, 125, 143, 160, 178, 195, 213, 230, 248, 265, 282, 299, 316, 333,
    350, 367, 384, 400, 416, 433, 449, 465, 481, 496, 512, 527, 543, 558, 573, 587, 602, 616, 630,
    644, 658, 672, 685, 698, 711, 724, 737, 749, 761, 773, 784, 796, 807, 818, 828, 839, 849, 859,
    868, 878, 887, 896, 904, 912, 920, 928, 935, 943, 949, 956, 962, 968, 974, 979, 984, 989, 994,
    998, 1002, 1005, 1008, 1011, 1014, 1016, 1018, 1020, 1022, 1023, 1023, 1024, 1024,
];

/// Sine and cosine of `deg` (any integer), times 1024.
pub fn sin_cos(deg: i32) -> (i32, i32) {
    let sin = |a: i32| -> i32 {
        let a = a.rem_euclid(360) as usize;
        match a {
            0..=90 => SIN[a],
            91..=180 => SIN[180 - a],
            181..=270 => -SIN[a - 180],
            _ => -SIN[360 - a],
        }
    };
    (sin(deg), sin(deg.rem_euclid(360) + 90))
}

fn polar(deg: i32, r: i32) -> (i32, i32) {
    let (s, c) = sin_cos(deg);
    ((c * r) / 1024, (s * r) / 1024)
}

/// The satellite at frame `t`, from the orbit's centre: it starts at the top.
pub fn orbit(t: u32, r: i32) -> (i32, i32) {
    polar((t % 360) as i32 * STEP - 90, r)
}

/// Opacity (0..=255) of the drawing at frame `t`.
pub fn opacity(t: u32) -> u32 {
    (t.min(FADE) * 255) / FADE
}

/// `a` towards `b` by `n / d`, channel by channel.
fn mix(a: Color, b: Color, n: u32, d: u32) -> Color {
    let channel = |shift: u32| {
        let from = ((a >> shift) & 0xff) as i32;
        let to = ((b >> shift) & 0xff) as i32;
        ((from + (to - from) * n as i32 / d as i32) as u32) << shift
    };
    channel(16) | channel(8) | channel(0)
}

/// Letters of the name, 5x7 (bit 4 is the left column).
const NAME: [[u8; 7]; 6] = {
    const S: [u8; 7] = [0x0f, 0x10, 0x10, 0x0e, 0x01, 0x01, 0x1e];
    const O: [u8; 7] = [0x0e, 0x11, 0x11, 0x11, 0x11, 0x11, 0x0e];
    const R: [u8; 7] = [0x1e, 0x11, 0x11, 0x1e, 0x14, 0x12, 0x11];
    const A: [u8; 7] = [0x0e, 0x11, 0x11, 0x1f, 0x11, 0x11, 0x11];
    [S, O, R, A, O, S]
};

/// The animation on one screen size.
pub struct Splash {
    width: u32,
    height: u32,
    /// Centre of the planet and of the orbit.
    cx: i32,
    cy: i32,
    /// Orbit radius and pixel size of the lettering.
    r: i32,
    k: i32,
    /// Trail discs on screen: centre and radius.
    trail: [Option<(i32, i32, i32)>; TRAIL],
    /// The parts that stand still are on screen at full strength.
    settled: bool,
}

impl Splash {
    /// `None` on a screen smaller than [`MIN_SIDE`] either way.
    pub fn new(width: u32, height: u32) -> Option<Self> {
        if width < MIN_SIDE || height < MIN_SIDE {
            return None;
        }
        let k = (height / 140).clamp(2, 8) as i32;
        let r = 14 * k + 14;
        Some(Self {
            width,
            height,
            cx: width as i32 / 2,
            cy: height as i32 / 2 - r / 2 - 4 * k,
            r,
            k,
            trail: [None; TRAIL],
            settled: false,
        })
    }

    /// Centre of the planet.
    pub fn planet_center(&self) -> (u32, u32) {
        (self.cx as u32, self.cy as u32)
    }

    fn name_y(&self) -> i32 {
        self.cy + self.r + 10 * self.k
    }

    fn background(&self, y: i32) -> Color {
        mix(TOP, BOTTOM, y as u32, self.height - 1)
    }

    /// The part of a rectangle that is on screen.
    fn clip(&self, x: i32, y: i32, w: i32, h: i32) -> Option<Area> {
        let (x0, y0) = (x.max(0), y.max(0));
        let x1 = (x + w).min(self.width as i32);
        let y1 = (y + h).min(self.height as i32);
        (x0 < x1 && y0 < y1).then(|| Area {
            x: x0 as u32,
            y: y0 as u32,
            w: (x1 - x0) as u32,
            h: (y1 - y0) as u32,
        })
    }

    /// A rectangle of `color` at `strength / 255` over the background (row by row: the
    /// background is a gradient).
    fn rect(
        &self,
        s: &mut dyn Surface,
        (x, y, w, h): (i32, i32, i32, i32),
        color: Color,
        strength: u32,
    ) {
        let Some(a) = self.clip(x, y, w, h) else {
            return;
        };
        for row in a.y..a.y + a.h {
            let c = mix(self.background(row as i32), color, strength, 255);
            s.fill_rect(a.x, row, a.w, 1, c);
        }
    }

    /// The background over a rectangle.
    fn erase(&self, s: &mut dyn Surface, area: (i32, i32, i32, i32)) {
        self.rect(s, area, 0, 0);
    }

    /// A disc of `color` at `strength / 255` over the background.
    fn disc(&self, s: &mut dyn Surface, (x, y, r): (i32, i32, i32), color: Color, strength: u32) {
        let mut dx = r;
        // From the widest row (the middle) outwards: the half width only shrinks.
        for dy in 0..=r {
            while dx * dx + dy * dy > r * r + r {
                dx -= 1;
            }
            for row in [y - dy, y + dy] {
                self.rect(s, (x - dx, row, 2 * dx + 1, 1), color, strength);
                if dy == 0 {
                    break;
                }
            }
        }
    }

    /// The background over the whole screen. The next frame draws everything again.
    pub fn paint(&mut self, s: &mut dyn Surface) -> Area {
        self.erase(s, (0, 0, self.width as i32, self.height as i32));
        self.trail = [None; TRAIL];
        self.settled = false;
        Area {
            x: 0,
            y: 0,
            w: self.width,
            h: self.height,
        }
    }

    /// Frame `t` over what frame `t - 1` (or [`paint`](Self::paint)) left; returns the area
    /// that may have changed.
    pub fn frame(&mut self, s: &mut dyn Surface, t: u32) -> Area {
        let strength = opacity(t);
        let (cx, cy, r, k) = (self.cx, self.cy, self.r, self.k);
        for (x, y, radius) in core::mem::take(&mut self.trail).into_iter().flatten() {
            let side = 2 * radius + 1;
            self.erase(s, (x - radius, y - radius, side, side));
        }
        for deg in (0..360).step_by(3) {
            let (dx, dy) = polar(deg, r);
            self.rect(s, (cx + dx - 1, cy + dy - 1, 2, 2), ORBIT, strength);
        }
        if !self.settled {
            self.disc(s, (cx, cy, r / 3), PLANET, strength);
            // Light from the upper left.
            self.disc(
                s,
                (cx - r / 8, cy - r / 8, r / 9),
                HIGHLIGHT,
                strength * 3 / 5,
            );
            let left = cx - (NAME.len() as i32 * 6 - 1) * k / 2;
            for (i, rows) in NAME.iter().enumerate() {
                for (row, bits) in rows.iter().enumerate() {
                    let y = self.name_y() + row as i32 * k;
                    for col in 0..5 {
                        if bits >> (4 - col) & 1 == 1 {
                            let x = left + (i as i32 * 6 + col) * k;
                            self.rect(s, (x, y, k, k), TEXT, strength);
                        }
                    }
                }
            }
            self.settled = strength == 255;
        }
        // The oldest first: the satellite ends on top.
        for i in (0..TRAIL).rev() {
            if t < i as u32 {
                continue;
            }
            let (dx, dy) = orbit(t - i as u32, r);
            let radius = ((TRAIL - i) as i32 * (k + 1) / TRAIL as i32).max(1);
            let disc = (cx + dx, cy + dy, radius);
            let fade = strength * (TRAIL - i) as u32 / TRAIL as u32;
            self.disc(s, disc, SATELLITE, fade);
            self.trail[i] = Some(disc);
        }
        // The orbit with the trail on it, down to the foot of the name.
        let margin = k + 3;
        let top = cy - r - margin;
        self.clip(
            cx - r - margin,
            top,
            2 * (r + margin),
            self.name_y() + 7 * k - top,
        )
        .unwrap_or(Area {
            x: 0,
            y: 0,
            w: self.width,
            h: self.height,
        })
    }
}

#[cfg(test)]
mod tests {
    extern crate std;
    use std::vec;
    use std::vec::Vec;

    use super::*;

    const UNSET: Color = 0xff00_ff00;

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

    fn play(w: u32, h: u32, frames: u32) -> (Screen, Splash) {
        let mut s = Screen::new(w, h);
        let mut a = Splash::new(w, h).unwrap();
        a.paint(&mut s);
        for t in 0..=frames {
            a.frame(&mut s, t);
        }
        (s, a)
    }

    #[test]
    fn sine_table() {
        assert_eq!(sin_cos(0), (0, 1024));
        assert_eq!(sin_cos(30), (512, 887));
        assert_eq!(sin_cos(90), (1024, 0));
        assert_eq!(sin_cos(180), (0, -1024));
        assert_eq!(sin_cos(270), (-1024, 0));
        assert_eq!(sin_cos(-90), (-1024, 0));
        for d in 0..360 {
            let (s, c) = sin_cos(d);
            assert!((s * s + c * c - 1024 * 1024).abs() < 4096, "{d}");
        }
    }

    #[test]
    fn satellite_starts_at_the_top_and_goes_round() {
        assert_eq!(orbit(0, 100), (0, -100));
        let (x, y) = orbit(26, 100);
        assert!(
            x.abs() < 5 && y > 98,
            "at the bottom half way round: {x},{y}"
        );
        // Any frame number: the angle does not overflow.
        assert_eq!(orbit(360, 100), (0, -100));
        let _ = orbit(u32::MAX, 100);
    }

    #[test]
    fn paint_is_the_wallpaper_gradient() {
        let mut s = Screen::new(640, 480);
        let area = Splash::new(640, 480).unwrap().paint(&mut s);
        assert_eq!((area.w, area.h), (640, 480));
        assert_eq!(s.at(0, 0), TOP);
        assert_eq!(s.at(639, 479), BOTTOM);
        assert!(!s.px.contains(&UNSET));
    }

    #[test]
    fn fades_in() {
        assert_eq!(opacity(0), 0);
        assert_eq!(opacity(FADE), 255);
        assert_eq!(opacity(FADE + 100), 255);
        let (s, _) = play(1024, 768, 0);
        let mut blank = Screen::new(1024, 768);
        Splash::new(1024, 768).unwrap().paint(&mut blank);
        assert!(s.px == blank.px, "frame 0 shows only the background");
        // The centre shows the planet's own colour at every lettering size.
        for h in (MIN_SIDE..1200).step_by(70) {
            let (s, a) = play(800, h, FADE);
            let (cx, cy) = a.planet_center();
            assert_eq!(s.at(cx, cy), PLANET, "height {h}");
        }
    }

    #[test]
    fn moving_frames_leave_nothing_behind() {
        for t in [FADE + 1, 40, 200] {
            let (played, _) = play(800, 600, t);
            // The same frame drawn straight onto the background.
            let mut fresh = Screen::new(800, 600);
            let mut a = Splash::new(800, 600).unwrap();
            a.paint(&mut fresh);
            a.frame(&mut fresh, t);
            assert!(played.px == fresh.px, "frame {t}");
        }
    }

    #[test]
    fn frames_change_only_the_area_they_report() {
        for (w, h) in [
            (160, 160),
            (640, 480),
            (1280, 800),
            (1920, 1080),
            (3840, 2160),
        ] {
            let (mut s, mut a) = play(w, h, FADE);
            for t in FADE + 1..FADE + 60 {
                let before = s.px.clone();
                let area = a.frame(&mut s, t);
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
    fn tiny_screens_are_left_alone() {
        assert!(Splash::new(159, 600).is_none());
        assert!(Splash::new(800, 100).is_none());
        assert!(Splash::new(MIN_SIDE, MIN_SIDE).is_some());
    }
}
