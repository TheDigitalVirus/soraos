//! The first part of the SORAOS boot animation: stars, and a satellite on its way round a planet
//! that is not there yet. The kernel plays it while it starts the devices; the compositor goes on
//! from the same picture (`sora_intro`: the orbits, the planet, the name). Pixels only (a
//! [`Surface`] to draw on) and integer arithmetic, as the kernel has no floating point.
//!
//! The two meet without a jump because they share what is on screen: the ground
//! ([`Splash::paint`]) and where the satellite is, which depends on the clock alone ([`angle`]).
//!
//! [`Splash::paint`] covers the screen once; [`Splash::frame`] then redraws only what moves,
//! so a display that scans the framebuffer out directly does not flicker.

#![cfg_attr(not(test), no_std)]

/// `0x00RRGGBB`.
pub type Color = u32;

/// The dark wallpaper's gradient (`sora_wallpaper`), top and bottom.
pub const TOP: Color = 0x07_0B1C;
pub const BOTTOM: Color = 0x10_1B44;
pub const STAR: Color = 0xD8_E8FF;
pub const SATELLITE: Color = 0xD8_F4FF;

/// Everything is laid out on a screen of this size, scaled to fit the real one.
pub const DESIGN: (u32, u32) = (1920, 1080);
/// The planet's centre in the design.
pub const CENTER: (i32, i32) = (960, 420);
/// Half the width of the satellite's orbit in the design, times 16; its height is 0.34 of it.
const ORBIT_16: i32 = 2632;
const FLAT_1024: i32 = 348;
/// Cosine and sine of the orbit's tilt (-0.32 rad), times 1024.
const TILT: (i32, i32) = (972, -322);
/// The satellite's radius in the design, times 16: 22 % more in front, less behind.
const RADIUS_16: i32 = 196;

/// A turn, in the units of [`angle`] (64 to a degree).
pub const TURN: u32 = 360 * 64;
/// How far the satellite goes in a second, in the same units (2.4 rad).
pub const SPEED: u32 = 8801;

/// Frames of the fade in.
pub const FADE: u32 = 8;
/// Discs in the satellite's trail, the satellite itself included, and the angle between two.
const TRAIL: usize = 40;
const TRAIL_STEP: u32 = 68;
const STARS: u32 = 170;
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

/// Sine and cosine of `a` (64 to a degree), times 1024.
fn sin_cos(a: u32) -> (i32, i32) {
    let whole = |deg: u32| -> i32 {
        let deg = (deg % 360) as usize;
        match deg {
            0..=90 => SIN[deg],
            91..=180 => SIN[180 - deg],
            181..=270 => -SIN[deg - 180],
            _ => -SIN[360 - deg],
        }
    };
    // Between two degrees: a straight line, or the satellite would move in steps of 3 pixels.
    let sin = |a: u32| {
        let (deg, part) = (a / 64, (a % 64) as i32);
        let (from, to) = (whole(deg), whole(deg + 1));
        from + (to - from) * part / 64
    };
    let a = a % TURN;
    (sin(a), sin(a + 90 * 64))
}

/// Where on its orbit the satellite is `ms` milliseconds after the machine started: 0 is the
/// right end, a quarter of a [`TURN`] the point nearest to us.
pub fn angle(ms: u64) -> u32 {
    ((ms % (TURN as u64 * 1000)) * SPEED as u64 / 1000 % TURN as u64) as u32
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

/// A disc in 1/16 pixels (centre and radius) and how bright it is, of 255.
type Disc = (i32, i32, i32, u32);

/// How much of a pixel a disc covers, of 16 (it is looked at in as many places).
fn covered((cx, cy, r, _): Disc, x: u32, y: u32) -> u32 {
    let mut n = 0;
    for j in 0..4 {
        let dy = y as i32 * 16 + 2 + 4 * j - cy;
        for i in 0..4 {
            let dx = x as i32 * 16 + 2 + 4 * i - cx;
            n += (dx * dx + dy * dy <= r * r) as u32;
        }
    }
    n
}

/// The animation on one screen size.
pub struct Splash {
    width: u32,
    height: u32,
    /// The design's scale, as a fraction.
    num: i32,
    den: i32,
    /// What the trail on screen covers.
    trail: Option<Area>,
}

impl Splash {
    /// `None` on a screen smaller than [`MIN_SIDE`] either way, or too large to count on.
    pub fn new(width: u32, height: u32) -> Option<Self> {
        const SIDES: core::ops::RangeInclusive<u32> = MIN_SIDE..=16384;
        if !SIDES.contains(&width) || !SIDES.contains(&height) {
            return None;
        }
        let (num, den) = if width * DESIGN.1 < height * DESIGN.0 {
            (width, DESIGN.0)
        } else {
            (height, DESIGN.1)
        };
        Some(Self {
            width,
            height,
            num: num as i32,
            den: den as i32,
            trail: None,
        })
    }

    /// The satellite at `angle`, in 1/16 pixels: centre and radius.
    pub fn satellite(&self, angle: u32) -> (i32, i32, i32) {
        let (s, c) = sin_cos(angle);
        // In 1/16 of a design pixel, then tilted, then scaled.
        let (x, y) = (ORBIT_16 * c / 1024, ORBIT_16 * s / 1024 * FLAT_1024 / 1024);
        let tx = (x * TILT.0 - y * TILT.1) / 1024;
        let ty = (x * TILT.1 + y * TILT.0) / 1024;
        let px = |v: i32| (v as i64 * self.num as i64 / self.den as i64) as i32;
        let r = px(RADIUS_16 + RADIUS_16 * s / 1024 * 22 / 100).max(16);
        (
            self.width as i32 * 8 + px(tx),
            self.height as i32 * 8 + px((CENTER.1 - DESIGN.1 as i32 / 2) * 16 + ty),
            r,
        )
    }

    /// The gradient's colour at row `y`.
    pub fn background(&self, y: u32) -> Color {
        mix(TOP, BOTTOM, y, self.height - 1)
    }

    /// Calls `f(x, y, side, strength)` for each star: always the same ones.
    fn stars(&self, mut f: impl FnMut(u32, u32, u32, u32)) {
        let mut seed = 0x9e37_79b9u32;
        let mut next = || {
            seed ^= seed << 13;
            seed ^= seed >> 17;
            seed ^= seed << 5;
            seed
        };
        let unit = ((self.height + 540) / 1080).max(1);
        for i in 0..STARS {
            let (x, y, a) = (next() % self.width, next() % self.height, 36 + next() % 110);
            let side = if i % 9 == 0 { 2 * unit } else { unit };
            f(x, y, side.min(self.width - x).min(self.height - y), a);
        }
    }

    /// The ground (gradient and stars) over the part of a rectangle that is on screen.
    fn ground(&self, s: &mut dyn Surface, a: Area) {
        let (x1, y1) = (a.x + a.w, a.y + a.h);
        for row in a.y..y1 {
            s.fill_rect(a.x, row, a.w, 1, self.background(row));
        }
        self.stars(|x, y, side, strength| {
            let (l, r) = (x.max(a.x), (x + side).min(x1));
            for row in y.max(a.y)..(y + side).min(y1) {
                if l < r {
                    let c = mix(self.background(row), STAR, strength, 255);
                    s.fill_rect(l, row, r - l, 1, c);
                }
            }
        });
    }

    /// The pixels a disc can touch.
    fn bounds(&self, (x, y, r, _): Disc) -> Option<Area> {
        let clamp = |v: i32, max: u32| v.clamp(0, max as i32) as u32;
        let x0 = clamp((x - r).div_euclid(16), self.width);
        let y0 = clamp((y - r).div_euclid(16), self.height);
        let x1 = clamp((x + r).div_euclid(16) + 1, self.width);
        let y1 = clamp((y + r).div_euclid(16) + 1, self.height);
        (x0 < x1 && y0 < y1).then_some(Area {
            x: x0,
            y: y0,
            w: x1 - x0,
            h: y1 - y0,
        })
    }

    /// Draws `discs[i]` over the gradient at `strength / 255`, its edge smoothed. Where one of
    /// the discs beside it (those from `i - 2` to `i + after`) is brighter, that one shows:
    /// the trail is one line, not a row of beads.
    fn disc(&self, s: &mut dyn Surface, discs: &[Disc], i: usize, after: usize, strength: u32) {
        let Some(a) = self.bounds(discs[i]).filter(|_| strength > 0) else {
            return;
        };
        let near = &discs[i.saturating_sub(2)..(i + after + 1).min(discs.len())];
        let bright = |x: u32, y: u32| {
            let of = |d: &Disc| covered(*d, x, y) * d.3;
            match covered(discs[i], x, y) {
                0 => 0,
                _ => near.iter().map(of).max().unwrap_or(0),
            }
        };
        for y in a.y..a.y + a.h {
            let ground = self.background(y);
            // Neighbours of one colour go in one rectangle.
            let (mut from, mut last) = (a.x, 0);
            for x in a.x..=a.x + a.w {
                let b = if x < a.x + a.w { bright(x, y) } else { 0 };
                if b != last {
                    if last > 0 {
                        let c = mix(ground, SATELLITE, last / 16 * strength / 255, 255);
                        s.fill_rect(from, y, x - from, 1, c);
                    }
                    (from, last) = (x, b);
                }
            }
        }
    }

    /// The ground over the whole screen.
    pub fn paint(&mut self, s: &mut dyn Surface) -> Area {
        let all = Area {
            x: 0,
            y: 0,
            w: self.width,
            h: self.height,
        };
        self.ground(s, all);
        self.trail = None;
        all
    }

    /// Frame `t` (which only fades in) with the satellite at `angle`, over what the frame before
    /// or [`paint`](Self::paint) left; returns the area that may have changed.
    pub fn frame(&mut self, s: &mut dyn Surface, t: u32, angle: u32) -> Option<Area> {
        let strength = t.min(FADE) * 255 / FADE;
        let old = self.trail.take();
        if let Some(a) = old {
            self.ground(s, a);
        }
        let discs: [Disc; TRAIL] = core::array::from_fn(|i| {
            let (x, y, r) = self.satellite(angle % TURN + TURN - i as u32 * TRAIL_STEP);
            match i {
                0 => (x, y, r, 255),
                _ => {
                    let left = (TRAIL - i) as u32;
                    (x, y, (r * 3 / 10).max(8), 200 * left / TRAIL as u32)
                }
            }
        });
        // The oldest first: the satellite ends on top.
        for i in (0..TRAIL).rev() {
            self.disc(s, &discs, i, if i == 0 { 8 } else { 2 }, strength);
        }
        let new = discs.iter().filter_map(|d| self.bounds(*d)).reduce(union);
        self.trail = new;
        old.into_iter().chain(new).reduce(union)
    }
}

/// The smallest rectangle with both in it.
fn union(a: Area, b: Area) -> Area {
    let (x, y) = (a.x.min(b.x), a.y.min(b.y));
    Area {
        x,
        y,
        w: (a.x + a.w).max(b.x + b.w) - x,
        h: (a.y + a.h).max(b.y + b.h) - y,
    }
}

#[cfg(test)]
mod tests;
