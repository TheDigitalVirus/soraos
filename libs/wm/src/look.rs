//! The desktop's look: colours and metrics of window frames, panel and overlays (derived
//! from the sora-ui SORAOS theme), the procedural wallpaper, and small geometry helpers.

use sora_gfx::{Color, GradientStop, LinearGradient, Path, Point, PointF, Rasterizer, Rect, Size, Surface, Transform};
use sora_ui::{Fonts, Scale, Theme};

/// Colours and metrics of everything the compositor draws itself.
#[derive(Clone, Copy)]
pub(crate) struct Look {
    /// The sora-ui theme at the desktop's scale.
    pub ui: Theme,
    pub dark: bool,
    /// The UI scale every metric here is computed for.
    pub s: Scale,
    /// Title bar height.
    pub title_h: i32,
    /// Window corner radius (normal state).
    pub radius: i32,
    /// Hairline width (window border, separators).
    pub line: i32,
    /// How far a window shadow can reach beyond its frame (for damage).
    pub reach: i32,
    /// Hairline around windows.
    pub border: Color,
    pub title_bg: Color,
    pub title_bg_idle: Color,
    pub title_fg: Color,
    pub title_fg_idle: Color,
    /// Line between title bar and content.
    pub title_sep: Color,
    /// Background shown where a window has no client pixels (resize with a slow client).
    pub content_bg: Color,
    pub shadow_focus: Color,
    pub shadow_idle: Color,
    pub btn_hover: Color,
    pub btn_press: Color,
    pub panel_bg: Color,
    pub panel_border: Color,
    pub panel_shadow: Color,
    pub popup_bg: Color,
    pub popup_border: Color,
    pub popup_shadow: Color,
}

pub(crate) const TITLE_H: i32 = 38;
pub(crate) const RADIUS: i32 = 10;
/// Shadow blur of the focused window / other windows, and their vertical offsets.
pub(crate) const SHADOW_BLUR_FOCUS: i32 = 30;
pub(crate) const SHADOW_OFF_FOCUS: i32 = 12;
pub(crate) const SHADOW_BLUR_IDLE: i32 = 18;
pub(crate) const SHADOW_OFF_IDLE: i32 = 6;
/// How far any window shadow can reach beyond the frame (for damage), plus slack.
pub(crate) const SHADOW_REACH: i32 = SHADOW_BLUR_FOCUS + SHADOW_OFF_FOCUS + 2;
/// Panel: floating bar at the bottom.
pub(crate) const PANEL_H: i32 = 48;
pub(crate) const PANEL_MARGIN: i32 = 8;
pub(crate) const PANEL_RADIUS: i32 = 14;
/// Screen space reserved at the bottom for the panel.
pub(crate) const PANEL_RESERVE: i32 = PANEL_H + 2 * PANEL_MARGIN;

impl Look {
    pub fn new(fonts: Fonts, dark: bool, s: Scale) -> Look {
        let ui = if dark { Theme::dark(fonts) } else { Theme::light(fonts) }.scaled(s);
        let c = &ui.colors;
        let (title_h, radius, line, reach) = (s.px(TITLE_H), s.px(RADIUS), s.line(), s.px(SHADOW_REACH));
        if dark {
            Look {
                ui,
                dark,
                s,
                title_h,
                radius,
                line,
                reach,
                border: Color::rgba(150, 175, 255, 40),
                title_bg: Color::hex(0x1B2545),
                title_bg_idle: Color::hex(0x141C36),
                title_fg: c.text,
                title_fg_idle: Color::hex(0x7884AD),
                title_sep: Color::rgba(0, 0, 0, 90),
                content_bg: c.bg,
                shadow_focus: Color::rgba(0, 0, 0, 150),
                shadow_idle: Color::rgba(0, 0, 0, 100),
                btn_hover: Color::rgba(200, 215, 255, 22),
                btn_press: Color::rgba(200, 215, 255, 40),
                panel_bg: Color::rgba(13, 19, 41, 214),
                panel_border: Color::rgba(150, 175, 255, 34),
                panel_shadow: Color::rgba(0, 0, 0, 110),
                popup_bg: Color::hex(0x1B2545),
                popup_border: Color::rgba(150, 175, 255, 36),
                popup_shadow: Color::rgba(0, 0, 0, 150),
            }
        } else {
            Look {
                ui,
                dark,
                s,
                title_h,
                radius,
                line,
                reach,
                border: Color::rgba(20, 30, 80, 46),
                title_bg: Color::hex(0xFCFDFF),
                title_bg_idle: Color::hex(0xEDF1FB),
                title_fg: c.text,
                title_fg_idle: Color::hex(0x7A86AB),
                title_sep: Color::rgba(20, 30, 80, 26),
                content_bg: c.bg,
                shadow_focus: Color::rgba(8, 18, 56, 112),
                shadow_idle: Color::rgba(8, 18, 56, 64),
                btn_hover: Color::rgba(20, 30, 80, 16),
                btn_press: Color::rgba(20, 30, 80, 32),
                panel_bg: Color::rgba(250, 251, 255, 206),
                panel_border: Color::rgba(255, 255, 255, 150),
                panel_shadow: Color::rgba(8, 18, 56, 60),
                popup_bg: Color::hex(0xFDFEFF),
                popup_border: Color::rgba(20, 30, 80, 30),
                popup_shadow: Color::rgba(8, 18, 56, 90),
            }
        }
    }

    /// Logical units to pixels at the desktop's scale.
    #[inline]
    pub fn px(&self, v: i32) -> i32 {
        self.s.px(v)
    }

    /// Fractional logical lengths to pixels.
    #[inline]
    pub fn pxf(&self, v: f32) -> f32 {
        self.s.pxf(v)
    }

    /// Screen space reserved at the bottom for the panel.
    pub fn panel_reserve(&self) -> i32 {
        self.px(PANEL_RESERVE)
    }
}

// ---------------------------------------------------------------------------------------------
// Geometry helpers

/// Cubic ease-out of `t` in `[0, 1]`.
pub(crate) fn ease_out(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    let u = 1.0 - t;
    1.0 - u * u * u
}

/// Progress (0..=1) of an animation started at `start` lasting `dur` ms, at `now`.
pub(crate) fn progress(start: u64, dur: u32, now: u64) -> f32 {
    if dur == 0 || now >= start + dur as u64 {
        return 1.0;
    }
    now.saturating_sub(start) as f32 / dur as f32
}

pub(crate) fn lerp_i(a: i32, b: i32, t: f32) -> i32 {
    let v = a as f32 + (b as f32 - a as f32) * t;
    if v >= 0.0 { (v + 0.5) as i32 } else { (v - 0.5) as i32 }
}

pub(crate) fn lerp_rect(a: Rect, b: Rect, t: f32) -> Rect {
    Rect::new(lerp_i(a.x, b.x, t), lerp_i(a.y, b.y, t), lerp_i(a.w, b.w, t), lerp_i(a.h, b.h, t))
}

/// `r` scaled by `s` about its centre.
pub(crate) fn scale_rect(r: Rect, s: f32) -> Rect {
    let w = (r.w as f32 * s + 0.5) as i32;
    let h = (r.h as f32 * s + 0.5) as i32;
    Rect::new(r.x + (r.w - w) / 2, r.y + (r.h - h) / 2, w, h)
}

/// `a − b` as at most four rectangles (top, bottom, left, right bands).
pub(crate) fn subtract(a: Rect, b: Rect, out: &mut [Rect; 4]) -> usize {
    let i = a.intersect(&b);
    if i.is_empty() {
        out[0] = a;
        return 1;
    }
    let mut n = 0;
    let mut push = |r: Rect| {
        if !r.is_empty() {
            out[n] = r;
            n += 1;
        }
    };
    push(Rect::from_ltrb(a.x, a.y, a.right(), i.y));
    push(Rect::from_ltrb(a.x, i.bottom(), a.right(), a.bottom()));
    push(Rect::from_ltrb(a.x, i.y, i.x, i.bottom()));
    push(Rect::from_ltrb(i.right(), i.y, a.right(), i.bottom()));
    n
}

pub(crate) fn center_in(size: Size, area: Rect) -> Rect {
    Rect::new(area.x + (area.w - size.w) / 2, area.y + (area.h - size.h) / 2, size.w, size.h)
}

pub(crate) fn dist2(a: Point, b: Point) -> i64 {
    let dx = a.x as i64 - b.x as i64;
    let dy = a.y as i64 - b.y as i64;
    dx * dx + dy * dy
}

// ---------------------------------------------------------------------------------------------
// Wallpaper

/// Adds an elliptical soft glow (`color` at the centre fading to nothing at the rim).
/// Works on whole rows of the wallpaper: the per-pixel float expressions are exactly those of
/// a pixel-by-pixel loop, with `dx²` hoisted per column.
fn glow(s: &mut Surface<'_>, cx: f32, cy: f32, rx: f32, ry: f32, color: Color) {
    let (size, stride) = (s.size(), s.stride());
    let x0 = ((cx - rx).max(0.0)) as i32;
    let x1 = ((cx + rx) as i32 + 1).min(size.w);
    let y0 = ((cy - ry).max(0.0)) as i32;
    let y1 = ((cy + ry) as i32 + 1).min(size.h);
    if x0 >= x1 || y0 >= y1 {
        return;
    }
    let dx2: alloc::vec::Vec<f32> = (x0..x1)
        .map(|x| {
            let dx = (x as f32 + 0.5 - cx) / rx;
            dx * dx
        })
        .collect();
    for y in y0..y1 {
        let dy = (y as f32 + 0.5 - cy) / ry;
        let dy2 = dy * dy;
        let o = y as usize * stride;
        let row = &mut s.pixels_mut()[o + x0 as usize..o + x1 as usize];
        for (d, &dx2) in row.iter_mut().zip(&dx2) {
            // Outside the ellipse (v <= 0) the bell is 0 and blending 0 leaves the pixel as
            // it is, so clamping instead of branching changes nothing (and vectorizes).
            let v = (1.0 - (dx2 + dy2)).max(0.0);
            // Smooth bell: v² · (3 − 2v) keeps the rim invisible.
            let a = v * v * (3.0 - 2.0 * v);
            *d = sora_gfx::blend_over(*d, color.fade((a * 255.0) as u8).0);
        }
    }
}

/// Opaque `p` with `inc` (0 or 1 per colour channel) added, saturating at 255. Branch-free:
/// a channel at 255 (exact zero-byte test on `p ^ 0xFFFFFF`) drops its increment, the others
/// cannot carry.
#[inline(always)]
fn dither_px(p: u32, inc: u32) -> u32 {
    let t = p & 0x00FF_FFFF;
    let x = t ^ 0x00FF_FFFF;
    let full = !(((x & 0x007F_7F7F) + 0x007F_7F7F) | x | 0x007F_7F7F) & 0x0080_8080;
    0xFF00_0000 | (t + (inc & !(full >> 7)))
}

/// Renders the SORAOS wallpaper: a vertical gradient ("azul-noite" or "alvorada") with a soft
/// glow at the top right, faint stars (dark), and a planet with its orbit rings and a
/// satellite, dithered against banding. Deterministic for a given size and theme.
pub(crate) fn wallpaper(size: Size, dark: bool) -> Surface<'static> {
    let mut s = Surface::new(size.w, size.h);
    let (w, h) = (size.w as f32, size.h as f32);
    let full = Rect::new(0, 0, size.w, size.h);
    let (top, bottom, lit) = if dark {
        (0x070B1C, 0x101B44, Color::rgba(29, 78, 143, 190))
    } else {
        (0xCFDCF7, 0xE6F0FF, Color::rgba(159, 196, 240, 190))
    };
    let stops = [GradientStop::new(0.0, Color::hex(top)), GradientStop::new(1.0, Color::hex(bottom))];
    s.canvas().fill_gradient(full, &LinearGradient::vertical(full, &stops));
    glow(&mut s, w * 0.95, h * 0.05, w * 0.6, h * 0.7, lit);
    if dark {
        stars(&mut s, size);
    }
    planet(&mut s, size, dark);
    // Ordered dither (±1 level) hides 8-bit gradient banding on large calm areas.
    const BAYER: [i32; 16] = [0, 8, 2, 10, 12, 4, 14, 6, 3, 11, 1, 9, 15, 7, 13, 5];
    let stride = s.stride();
    for (y, row) in s.pixels_mut().chunks_mut(stride.max(1)).enumerate() {
        // Per column of the 4×4 pattern: what each channel gains, (d + 4) / 8 for d = -8..7
        // (0 or 1), saturating at 255.
        let inc: [u32; 4] = core::array::from_fn(|i| ((BAYER[(y & 3) * 4 + i] - 8 + 4) / 8) as u32 * 0x01_0101);
        let (chunks, rest) = row.as_chunks_mut::<4>();
        for c in chunks {
            for (p, &i) in c.iter_mut().zip(&inc) {
                *p = dither_px(*p, i);
            }
        }
        for (p, &i) in rest.iter_mut().zip(&inc) {
            *p = dither_px(*p, i);
        }
    }
    s
}

/// Fixed points of light over the upper three quarters of the dark wallpaper.
fn stars(s: &mut Surface<'_>, size: Size) {
    let (w, h) = (size.w.max(0) as u32, size.h.max(0) as u32 * 3 / 4);
    if w == 0 || h == 0 {
        return;
    }
    let mut seed = 0x9e37_79b9u32;
    let mut next = || {
        seed ^= seed << 13;
        seed ^= seed >> 17;
        seed ^= seed << 5;
        seed
    };
    let mut c = s.canvas();
    for _ in 0..(w as u64 * size.h as u64 / 9000).max(20) {
        let (x, y) = ((next() % w) as i32, (next() % h) as i32);
        let a = 40 + (next() % 90) as u8;
        c.fill_rect(Rect::new(x, y, 1, 1), Color::rgba(230, 237, 255, a));
    }
}

/// The planet of the wallpaper, with three tilted orbit rings and a satellite on the first.
fn planet(s: &mut Surface<'_>, size: Size, dark: bool) {
    let (w, h) = (size.w as f32, size.h as f32);
    let (cx, cy) = (w * 0.76, h * 0.34);
    let unit = w.min(h) * 0.16;
    /// Height of a ring over its width.
    const FLAT: f32 = 0.34;
    let tilt = Transform::rotate(-0.28).then(&Transform::translate(cx, cy));
    let (ring, body, moon) = if dark {
        ((76, 201, 240), Color::hex(0x286C90), Color::hex(0xE6EDFF))
    } else {
        ((18, 115, 184), Color::hex(0x8DBEE3), Color::hex(0x121A33))
    };
    let (r, g, b) = ring;
    let mut c = s.canvas();
    let mut raster = Rasterizer::new();
    for (scale, alpha) in [(1.0, 90), (1.7, 60), (2.5, 36)] {
        let mut p = Path::new();
        p.ellipse(0.0, 0.0, unit * scale, unit * scale * FLAT);
        raster.stroke_path(&mut c, &p, &tilt, (h / 500.0).max(1.0), Color::rgba(r, g, b, alpha));
    }
    c.fill_circle(cx, cy, unit * 0.34, Color::rgba(r, g, b, 46));
    c.fill_circle(cx, cy, unit * 0.26, body);
    // At 0.9 rad along the first ring (no trigonometry in `core`: its cosine and sine).
    let at = tilt.apply(PointF::new(0.6216 * unit, 0.7833 * unit * FLAT));
    c.fill_circle(at.x, at.y, (unit * 0.07).max(3.0), moon);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn subtract_covers_difference() {
        let a = Rect::new(0, 0, 100, 80);
        let b = Rect::new(20, 10, 30, 200);
        let mut out = [Rect::EMPTY; 4];
        let n = subtract(a, b, &mut out);
        let area: u64 = out[..n].iter().map(|r| r.area()).sum();
        assert_eq!(area, a.area() - a.intersect(&b).area());
        for r in &out[..n] {
            assert!(a.contains_rect(r) && !r.intersects(&b));
        }
        assert_eq!(subtract(a, Rect::new(500, 0, 1, 1), &mut out), 1);
        assert_eq!(subtract(a, a, &mut out), 0);
    }

    #[test]
    fn dither_px_is_a_saturating_add() {
        for v in [0u32, 1, 2, 127, 128, 254, 255] {
            for a in [0u8, 1] {
                for (r, g, b, al) in [(v, 255 - v, v / 2, 0), (255, v, 255, 255), (v, v, v, 7)] {
                    let p = al << 24 | r << 16 | g << 8 | b;
                    let want = u32::from_le_bytes([(b as u8).saturating_add(a), (g as u8).saturating_add(a), (r as u8).saturating_add(a), 0xFF]);
                    assert_eq!(dither_px(p, a as u32 * 0x01_0101), want, "{p:08x} +{a}");
                }
            }
        }
    }

    #[test]
    fn wallpaper_is_opaque_and_deterministic() {
        let a = wallpaper(Size::new(64, 40), false);
        let b = wallpaper(Size::new(64, 40), false);
        assert_eq!(a.pixels(), b.pixels());
        assert!(a.pixels().iter().all(|p| p >> 24 == 255));
        let d = wallpaper(Size::new(64, 40), true);
        assert!(d.pixels().iter().all(|p| p >> 24 == 255));
    }
}
