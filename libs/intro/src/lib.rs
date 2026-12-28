//! The SORAOS boot animation, from where the kernel's part of it (`sora_splash`) stops: the
//! satellite draws its orbit and a second one its own, atoms come together into the planet
//! between them, the name rises and the bar fills. Pure computation on `sora-gfx` canvases; the
//! compositor plays it once before the desktop.
//!
//! The way it is told (a logo that builds itself, then the name, then the bar) is RustPi's (MIT,
//! Dimitri Fourny); the drawing and the code are SORAOS's own.
//!
//! [`Intro::paint`] covers the screen with the ground the kernel left there, [`Intro::frame`]
//! draws one moment of the animation off screen and copies it to [`Intro::area`] in one go, so a
//! display that scans the framebuffer out directly shows no half-drawn frame.

#![no_std]

use core::f32::consts::{PI, TAU};

use sora_gfx::{
    BlitMode, Canvas, Color, Font, GlyphCache, GradientStop, LinearGradient, Path, Point, PointF,
    Rasterizer, Rect, Surface, TextStyle, Transform, blend_over, draw_text_at, measure,
};
use sora_splash::Splash;

/// How long it takes, seconds. The last frame (`t` = this) is the finished picture.
pub const LENGTH: f32 = 2.0;

const TOP: Color = Color::hex(sora_splash::TOP);
const BOTTOM: Color = Color::hex(sora_splash::BOTTOM);
const CYAN: Color = Color::hex(0x4CC9F0);
const ICE: Color = Color::hex(sora_splash::SATELLITE);
const DEEP: Color = Color::hex(0x1D4E8F);
const RUST: Color = Color::hex(0xFF7A3D);
const TEXT: Color = Color::hex(0xE6EDFF);
const DIM: Color = Color::hex(0x93A0C8);
const TRACK: Color = Color::hex(0x26325A);

const NAME: (&str, &str) = ("SORA", "OS");
const MOTTO: &str = "Stellar Orbital Rust Atomic";

/// The part of the 1920x1080 design that moves: x, y, width, height.
const AREA: (f32, f32, f32, f32) = (600.0, 130.0, 720.0, 740.0);
/// The planet's centre in the design.
const CENTER: (f32, f32) = (sora_splash::CENTER.0 as f32, sora_splash::CENTER.1 as f32);
/// Design pixels per unit of the drawing.
const UNIT: f32 = 2.35;
/// Tilt of the orbits (radians), as on the wallpaper, and their height over their width.
const TILT: f32 = -0.32;
const FLAT: f32 = 0.34;

/// Seconds the glow behind the planet takes to come up.
const GLOW: f32 = 0.4;

struct Orbit {
    /// Half its width.
    rx: f32,
    /// When its satellite sets out, and how long the first turn (which draws the orbit) takes.
    begin: f32,
    draw: f32,
    /// How fast the satellite goes on its own (radians per second).
    cruise: f32,
    alpha: f32,
    body: Color,
    size: f32,
}

const ORBITS: [Orbit; 2] = [
    // The satellite that is already flying: `sora_splash` has the same orbit, size and speed.
    Orbit {
        rx: 70.0,
        begin: 0.0,
        draw: 0.55,
        cruise: sora_splash::SPEED as f32 * TAU / sora_splash::TURN as f32,
        alpha: 0.84,
        body: ICE,
        size: 5.2,
    },
    Orbit {
        rx: 103.0,
        begin: 0.18,
        draw: 0.6,
        cruise: 1.8,
        alpha: 0.41,
        body: RUST,
        size: 6.4,
    },
];

/// The planet's atoms, row by row, the distance between two and their radius.
const ROWS: [i32; 5] = [3, 4, 5, 4, 3];
const PITCH: f32 = 14.2;
const ATOM: f32 = 6.35;

// ---- timing --------------------------------------------------------------------------------

fn clamp01(x: f32) -> f32 {
    x.clamp(0.0, 1.0)
}

/// Progress (0..1) at `t` of a step that begins at `from` and takes `length` seconds.
fn step(t: f32, from: f32, length: f32) -> f32 {
    clamp01((t - from) / length)
}

/// Fast, then slowing down.
fn ease_out(x: f32) -> f32 {
    let u = 1.0 - x;
    1.0 - u * u * u
}

/// Slow at both ends.
fn ease(x: f32) -> f32 {
    x * x * (3.0 - 2.0 * x)
}

/// A little past its goal and back.
fn pop(x: f32) -> f32 {
    let u = x - 1.0;
    (1.0 + 2.9 * u * u * u + 1.9 * u * u).max(0.0)
}

fn fade(c: Color, a: f32) -> Color {
    c.fade((clamp01(a) * 255.0) as u8)
}

/// `a` towards `b`.
fn mix(a: Color, b: Color, t: f32) -> Color {
    a.lerp(b, (clamp01(t) * 255.0) as u8)
}

// ---- geometry ------------------------------------------------------------------------------

/// The design on a surface: its scale and where its corner falls.
#[derive(Clone, Copy)]
struct Fit {
    k: f32,
    x: f32,
    y: f32,
}

impl Fit {
    fn point(&self, x: f32, y: f32) -> (f32, f32) {
        (self.x + x * self.k, self.y + y * self.k)
    }
}

/// The background as `sora_splash` draws it, on the part of the screen that `canvas` holds.
struct Ground<'a, 'c> {
    canvas: &'a mut Canvas<'c>,
    /// The screen position of the canvas's corner.
    at: Point,
}

impl sora_splash::Surface for Ground<'_, '_> {
    fn fill_rect(&mut self, x: u32, y: u32, w: u32, h: u32, c: u32) {
        let r = Rect::new(
            x as i32 - self.at.x,
            y as i32 - self.at.y,
            w as i32,
            h as i32,
        );
        self.canvas.fill_rect(r, Color::hex(c));
    }
}

impl Orbit {
    fn point(&self, a: f32) -> PointF {
        let p = Transform::rotate(a).apply(PointF::new(self.rx, 0.0));
        PointF::new(p.x, p.y * FLAT)
    }

    /// How far (radians) the satellite has come at `t`.
    fn travel(&self, t: f32) -> f32 {
        let u = (t - self.begin).max(0.0);
        TAU * ease(clamp01(u / self.draw)) + self.cruise * u
    }

    /// The part of the orbit from angle `from` to `to` in front of the planet, or behind it.
    fn arc(&self, from: f32, to: f32, front: bool) -> Path {
        let mut p = Path::new();
        // Half turns: the even ones pass in front.
        let first = (from / PI) as i32 - 1;
        for i in first..=(to / PI) as i32 {
            let (a, b) = ((i as f32 * PI).max(from), ((i + 1) as f32 * PI).min(to));
            if (i.rem_euclid(2) == 0) != front || a >= b {
                continue;
            }
            let n = ((b - a) * 20.0) as i32 + 2;
            for j in 0..=n {
                let q = self.point(a + (b - a) * j as f32 / n as f32);
                if j == 0 {
                    p.move_to(q.x, q.y);
                } else {
                    p.line_to(q.x, q.y);
                }
            }
        }
        p
    }
}

// ---- the animation -------------------------------------------------------------------------

/// The faces of the name and of the line under it.
#[derive(Clone, Copy)]
pub struct Fonts<'a, 'f> {
    pub sans: &'a Font<'f>,
    pub mono: &'a Font<'f>,
}

/// The animation on one screen.
pub struct Intro {
    splash: Splash,
    area: Rect,
    fit: Fit,
    /// Where the first satellite is at the start (radians).
    start: f32,
    /// The ground under [`Intro::area`]: as the kernel left it, and with the glow.
    plain: Surface<'static>,
    lit: Surface<'static>,
    frame: Surface<'static>,
    raster: Rasterizer,
    glyphs: GlyphCache,
}

impl Intro {
    /// For a `w`x`h` screen, to start `uptime_ms` after the machine did (which says where the
    /// satellite is). `None` on a screen it does not fit.
    pub fn new(w: i32, h: i32, uptime_ms: u64) -> Option<Intro> {
        let mut splash = Splash::new(u32::try_from(w).ok()?, u32::try_from(h).ok()?)?;
        let (dw, dh) = (sora_splash::DESIGN.0 as f32, sora_splash::DESIGN.1 as f32);
        let k = (w as f32 / dw).min(h as f32 / dh);
        let (x, y) = ((w as f32 - dw * k) / 2.0, (h as f32 - dh * k) / 2.0);
        let area = Rect::new(
            (x + AREA.0 * k) as i32,
            (y + AREA.1 * k) as i32,
            (AREA.2 * k) as i32 + 1,
            (AREA.3 * k) as i32 + 1,
        )
        .intersect(&Rect::new(0, 0, w, h));
        let fit = Fit {
            k,
            x: x - area.x as f32,
            y: y - area.y as f32,
        };
        let mut plain = Surface::new(area.w, area.h);
        splash.paint(&mut Ground {
            canvas: &mut plain.canvas(),
            at: Point::new(area.x, area.y),
        });
        let mut lit = Surface::new(area.w, area.h);
        lit.canvas().blit(
            &plain.view(),
            plain.bounds(),
            Point::new(0, 0),
            BlitMode::Copy,
        );
        glow(&mut lit, fit);
        Some(Intro {
            splash,
            area,
            fit,
            start: sora_splash::angle(uptime_ms) as f32 * TAU / sora_splash::TURN as f32,
            plain,
            lit,
            frame: Surface::new(area.w, area.h),
            raster: Rasterizer::new(),
            glyphs: GlyphCache::new(256 * 1024),
        })
    }

    /// The part of the screen that frames change.
    pub fn area(&self) -> Rect {
        self.area
    }

    /// The ground over the whole screen.
    pub fn paint(&mut self, screen: &mut Canvas<'_>) {
        self.splash.paint(&mut Ground {
            canvas: screen,
            at: Point::new(0, 0),
        });
    }

    /// The moment `t` seconds after the start, over whatever [`Intro::area`] shows.
    pub fn frame(&mut self, screen: &mut Canvas<'_>, fonts: Fonts<'_, '_>, t: f32) {
        self.light(t);
        let whole = self.frame.bounds();
        let mut c = self.frame.canvas();
        let (cx, cy) = self.fit.point(CENTER.0, CENTER.1);
        let k = UNIT * self.fit.k;
        let view = Transform::scale(k, k).then(&Transform::translate(cx, cy));
        let tilted = Transform::rotate(TILT).then(&view);
        for front in [false, true] {
            for (i, o) in ORBITS.iter().enumerate().rev() {
                // The second sets out on the other side of the first.
                let start = self.start + if i == 0 { 0.0 } else { 0.85 * PI };
                orbit(&mut c, &mut self.raster, o, &tilted, k, start, t, front);
            }
            if !front {
                planet(&mut c, &view, k, t);
            }
        }
        words(&mut c, &mut self.glyphs, fonts, self.fit, t);
        bar(&mut c, self.fit, t);
        let at = Point::new(self.area.x, self.area.y);
        screen.blit(&self.frame.view(), whole, at, BlitMode::Copy);
    }

    /// Starts a frame: the ground, the glow coming up.
    fn light(&mut self, t: f32) {
        let up = (ease(step(t, 0.0, GLOW)) * 255.0) as u8;
        let (plain, lit) = (self.plain.pixels(), self.lit.pixels());
        let out = self.frame.pixels_mut();
        if up == 255 {
            out.copy_from_slice(lit);
            return;
        }
        for ((o, &p), &l) in out.iter_mut().zip(plain).zip(lit) {
            *o = if p == l {
                p
            } else {
                Color(p).lerp(Color(l), up).0
            };
        }
    }
}

/// Adds the faint light behind the planet, dithered: its steps would show.
fn glow(s: &mut Surface<'_>, fit: Fit) {
    const BAYER: [u8; 16] = [0, 8, 2, 10, 12, 4, 14, 6, 3, 11, 1, 9, 15, 7, 13, 5];
    let (cx, cy) = fit.point(CENTER.0, CENTER.1);
    let (rx, ry) = (355.0 * fit.k, 285.0 * fit.k);
    let stride = s.stride().max(1);
    for (y, row) in s.pixels_mut().chunks_mut(stride).enumerate() {
        let dy = (y as f32 + 0.5 - cy) / ry;
        for (x, p) in row.iter_mut().enumerate() {
            let dx = (x as f32 + 0.5 - cx) / rx;
            let v = 1.0 - (dx * dx + dy * dy);
            if v > 0.0 {
                let a = v * v * 78.0 + BAYER[(y & 3) * 4 + (x & 3)] as f32 / 16.0;
                *p = blend_over(*p, DEEP.fade(a as u8).0);
            }
        }
    }
}

/// The half of an orbit, and of what flies there, in front of the planet or behind it.
#[allow(clippy::too_many_arguments)]
fn orbit(
    c: &mut Canvas<'_>,
    raster: &mut Rasterizer,
    o: &Orbit,
    xf: &Transform,
    k: f32,
    start: f32,
    t: f32,
    front: bool,
) {
    let flying = o.begin == 0.0;
    let size = if flying {
        1.0
    } else {
        pop(step(t, o.begin, 0.16))
    };
    if t < o.begin || size <= 0.0 {
        return;
    }
    let gone = o.travel(t);
    let shade = if front { 1.0 } else { 0.68 };
    if front && flying {
        // A dark edge parts the orbit from the atoms, only where it passes over them.
        let over = o.arc(TAU + 0.24 * PI, TAU + 0.80 * PI, true);
        let gap = fade(ground(), step(t, 0.45, 0.2));
        raster.stroke_path(c, &over, xf, 5.4 * k, gap);
    }
    let line = o.arc(start, start + gone.min(TAU), front);
    raster.stroke_path(c, &line, xf, 2.3 * k, fade(CYAN, o.alpha * shade));
    // The trail: longer while the orbit is being drawn. Strokes laid over each other, each
    // shorter than the last: no joints to see.
    let head = start + gone;
    let busy = 1.0 - step(t, o.begin + o.draw * 0.7, 0.4);
    let long = if flying {
        0.75 + (0.7 * busy).min(gone)
    } else {
        (0.75 + 0.7 * busy).min(gone)
    };
    const STROKES: i32 = 12;
    for i in 0..STROKES {
        let b = i as f32 / STROKES as f32;
        // One turn up, so that a trail reaching back over the start has no negative angle.
        let tail = o.arc(TAU + head - long * (1.0 - b), TAU + head, front);
        let color = fade(o.body, 0.13 * shade);
        raster.stroke_path(c, &tail, xf, (2.3 + 1.5 * b) * k, color);
    }
    let p = o.point(head);
    if (p.y >= 0.0) == front {
        // Nearer to us, it is larger.
        let r = o.size * size * (1.0 + 0.22 * p.y / (o.rx * FLAT)) * k;
        let at = xf.apply(p);
        let halo = if flying { ease(step(t, 0.0, 0.3)) } else { 1.0 };
        for i in 0..9 {
            c.fill_circle(
                at.x,
                at.y,
                r * (2.9 - 0.2 * i as f32),
                fade(o.body, 0.03 * halo),
            );
        }
        c.fill_circle(at.x, at.y, r, o.body);
    }
}

/// The ground's colour around the planet.
fn ground() -> Color {
    mix(mix(TOP, BOTTOM, 0.39), DEEP, 0.24)
}

fn planet(c: &mut Canvas<'_>, view: &Transform, k: f32, t: f32) {
    for (j, &n) in ROWS.iter().enumerate() {
        for i in 0..n {
            let x = (i as f32 - (n - 1) as f32 / 2.0) * PITCH;
            let y = (j as f32 - 2.0) * PITCH * 0.866;
            // From the middle outwards, those of a ring one after the other.
            let ring = match (x * x + y * y) / (PITCH * PITCH) {
                d if d < 0.5 => 0.0,
                d if d < 1.5 => 1.0,
                _ => 2.0,
            };
            let turn = ((i * 5 + j as i32 * 3) % 7) as f32 / 7.0;
            let p = step(t, 0.45 + ring * 0.10 + turn * 0.10, 0.22);
            if p <= 0.0 {
                continue;
            }
            // Each comes from outside, growing.
            let far = 1.0 + 0.9 * (1.0 - ease_out(p));
            let at = view.apply(PointF::new(x * far, y * far));
            // Light from the upper left.
            let dark = clamp01((x * 0.62 + y * 0.78) / 62.0 + 0.5) * 2.0;
            let color = if dark < 1.0 {
                mix(ICE, CYAN, dark)
            } else {
                mix(CYAN, DEEP, dark - 1.0)
            };
            let r = ATOM * pop(p) * k;
            c.fill_circle(at.x, at.y, r * 1.16, fade(ground(), p * 0.9));
            c.fill_circle(at.x, at.y, r, fade(color, p * 3.0));
        }
    }
}

/// The name, rising into its place, and what it stands for.
fn words(c: &mut Canvas<'_>, glyphs: &mut GlyphCache, fonts: Fonts<'_, '_>, fit: Fit, t: f32) {
    let p = ease_out(step(t, 0.86, 0.28));
    if p > 0.0 {
        let size = 74.0 * fit.k;
        let first = TextStyle::new(fonts.sans, size, fade(TEXT, p));
        let second = TextStyle::new(fonts.sans, size, fade(CYAN, p));
        // Bold by drawing it three times, a little further each.
        let bold = (size * 0.03).max(0.5);
        let w = measure(&first, NAME.0);
        let (mid, y) = fit.point(960.0, 715.0 + 18.0 * (1.0 - p));
        let x = mid - (w + measure(&second, NAME.1) + bold) / 2.0;
        for dx in [0.0, bold * 0.5, bold] {
            draw_text_at(c, glyphs, &first, x + dx, y as i32, NAME.0);
            draw_text_at(c, glyphs, &second, x + w + dx, y as i32, NAME.1);
        }
    }
    let p = ease(step(t, 1.04, 0.28));
    if p > 0.0 {
        let style = TextStyle::new(fonts.mono, 19.0 * fit.k, fade(DIM, p));
        let (mid, y) = fit.point(960.0, 762.0);
        let x = mid - measure(&style, MOTTO) / 2.0;
        draw_text_at(c, glyphs, &style, x, y as i32, MOTTO);
    }
}

fn bar(c: &mut Canvas<'_>, fit: Fit, t: f32) {
    let shown = step(t, 0.95, 0.12);
    if shown <= 0.0 {
        return;
    }
    let (x, y) = fit.point(800.0, 836.0);
    let track = Rect::new(
        x as i32,
        y as i32,
        (320.0 * fit.k) as i32,
        ((4.0 * fit.k) as i32).max(2),
    );
    c.fill_rounded_rect(track, track.h as f32 / 2.0, fade(TRACK, shown));
    let done = (track.w as f32 * ease(step(t, 1.0, 0.92))) as i32;
    if done > 0 {
        let stops = [
            GradientStop::new(0.0, mix(DEEP, CYAN, 0.35)),
            GradientStop::new(0.6, CYAN),
            GradientStop::new(1.0, RUST),
        ];
        let clip = c.clip();
        c.intersect_clip(Rect::new(track.x, track.y, done, track.h));
        c.fill_gradient(track, &LinearGradient::horizontal(track, &stops));
        c.set_clip(clip);
    }
}
