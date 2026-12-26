//! The built-in wallpapers. Each follows the theme: a dark version ("azul-noite") and a light
//! one ("alvorada"), and leaves its busiest part away from the middle, where windows open.

use alloc::vec::Vec;

use sora_gfx::{
    Color, GradientStop, LinearGradient, Path, PointF, Rasterizer, Rect, Size, Surface, Transform,
    blend_over,
};

use crate::maths::{exp, sin, smoothstep, sqrt};
use crate::paint::{Light, add, below, clouds, field, gradient, hex, mix, noise, ridge, stars};

/// A bell: 1 at the middle, falling to nothing over a few times `width`.
fn bell(d: f32, width: f32) -> f32 {
    exp(-(d / width) * (d / width))
}

// ---------------------------------------------------------------------------------------------
// Horizon

/// The edge of a planet seen from orbit, its air lit by a sun about to rise.
pub(crate) fn horizon(size: Size, dark: bool) -> Surface<'static> {
    let (w, h) = (size.w as f32, size.h as f32);
    // A circle so large that its edge is almost straight across the screen.
    let radius = 1.9 * w.max(h);
    let (cx, top) = (0.42 * w, 0.70 * h);
    let edge = ridge(size.w, |x| {
        top + radius - sqrt(radius * radius - (x - cx) * (x - cx))
    });
    let sun = 0.70 * w;
    let edge_at = |x: f32| edge[(x.max(0.0) as usize).min(edge.len() - 1)];
    // How much of the light reaches each place along the edge.
    let lit = |x: f32| 0.20 + 0.95 * bell(x - sun, 0.30 * w);
    let (sky_top, sky_low, air, glow, ground, rim) = if dark {
        (
            hex(0x04_0714),
            hex(0x0a_1534),
            hex(0x1f_8fd6),
            hex(0xc4_f1ff),
            hex(0x05_0a1a),
            hex(0x2a_86c8),
        )
    } else {
        (
            hex(0xa3_c0ee),
            hex(0xd3_e3fa),
            hex(0x34_5a78),
            hex(0x46_4028),
            hex(0x8f_b3de),
            hex(0x5a_5a50),
        )
    };
    let mut s = field(size, |x, y| {
        let up = (edge_at(x) - y).max(0.0) / h;
        let mut c = mix(sky_low, sky_top, smoothstep(0.0, 0.62, up));
        let k = lit(x);
        c = add(
            c,
            air,
            k * (0.55 * exp(-up / 0.020) + 0.38 * exp(-up / 0.075) + 0.20 * exp(-up / 0.22)),
        );
        let (dx, dy) = ((x - sun) / h, up);
        let d = sqrt(dx * dx * 0.55 + dy * dy);
        add(c, glow, 0.75 * exp(-d / 0.035) + 0.30 * exp(-d / 0.14))
    });
    if dark {
        stars(&mut s, 0.62, 7.0, Color::rgb(226, 238, 255), 11);
    }
    // The planet: dark towards us, its edge catching the light.
    let night = field(size, |x, y| {
        let down = (y - edge_at(x)).max(0.0) / h;
        let k = lit(x);
        let land = clouds(x / h * 5.0, y / h * 14.0, 4, 90);
        let c = add(
            ground,
            rim,
            (0.05 + 0.13 * smoothstep(0.45, 0.8, land)) * k * exp(-down / 0.16),
        );
        add(
            c,
            rim,
            k * (0.95 * exp(-down / 0.0045) + 0.42 * exp(-down / 0.028) + 0.18 * exp(-down / 0.10)),
        )
    });
    for (y, (row, from)) in s
        .pixels_mut()
        .chunks_mut(size.w as usize)
        .zip(night.pixels().chunks(size.w as usize))
        .enumerate()
    {
        for ((p, &n), &e) in row.iter_mut().zip(from).zip(&edge) {
            let part = (y + 1) as f32 - e;
            if part > 0.0 {
                *p = crate::paint::over(*p, n, part);
            }
        }
    }
    s
}

// ---------------------------------------------------------------------------------------------
// Nebula

/// Clouds of gas between stars.
pub(crate) fn nebula(size: Size, dark: bool) -> Surface<'static> {
    let h = size.h as f32;
    let (ground, blue, violet, cyan) = if dark {
        (
            hex(0x05_0817),
            hex(0x1a_3f9e),
            hex(0x5c_2c98),
            hex(0x3f_c6e6),
        )
    } else {
        (
            hex(0xea_f1ff),
            hex(0xa9_c6fb),
            hex(0xd6_c3f7),
            hex(0x96_dff0),
        )
    };
    let mut s = field(size, |x, y| {
        let (u, v) = (x / h, y / h);
        // Clouds pushed about by other clouds: threads instead of puffs.
        let (a, b) = (
            clouds(u * 1.7 + 3.1, v * 1.7, 4, 21),
            clouds(u * 1.7, v * 1.7 + 7.7, 4, 37),
        );
        let gas = clouds(u * 1.5 + 1.9 * a, v * 1.5 + 1.9 * b, 5, 53);
        // A band from the lower left to the upper right.
        let band = bell(v - 0.92 + 0.46 * u, 0.42);
        let k = smoothstep(0.30, 0.78, gas) * (0.18 + 0.82 * band);
        let tint = smoothstep(0.35, 0.65, a);
        let bright = smoothstep(0.55, 0.86, gas) * band;
        if dark {
            let c = add(ground, mix(blue, violet, tint), 0.95 * k);
            add(c, cyan, 0.62 * bright * bright)
        } else {
            let c = mix(ground, mix(blue, violet, tint), 0.85 * k);
            mix(c, cyan, 0.55 * bright)
        }
    });
    if dark {
        stars(&mut s, 1.0, 3.2, Color::rgb(232, 240, 255), 5);
    }
    s
}

// ---------------------------------------------------------------------------------------------
// Atom

/// The cloud an electron makes around a nucleus: hydrogen's 4d orbital cut through the middle,
/// its two signs in two colours.
pub(crate) fn atom(size: Size, dark: bool) -> Surface<'static> {
    let (w, h) = (size.w as f32, size.h as f32);
    let (cx, cy) = (0.69 * w, 0.44 * h);
    // The atom's radius in pixels.
    let unit = 0.0135 * w.min(1.6 * h);
    // The axis leans to the right.
    let (sx, sy) = (sin(0.55), -sin(0.55 + core::f32::consts::FRAC_PI_2));
    let (top, low, plus, minus) = if dark {
        (
            hex(0x06_0a1c),
            hex(0x0d_1840),
            hex(0x3f_c4ee),
            hex(0x5f_55e0),
        )
    } else {
        (
            hex(0xd6_e3fa),
            hex(0xec_f3ff),
            hex(0x2f_9fd0),
            hex(0x7d_78e6),
        )
    };
    let mut s = field(size, |x, y| {
        let c = mix(top, low, y / h);
        let (dx, dy) = ((x - cx) / unit, (y - cy) / unit);
        let r2 = dx * dx + dy * dy;
        let r = sqrt(r2);
        // r² (12 − r) e^(−r/4) (3 cos² − 1), in units of the radius.
        let along = dx * sx + dy * sy;
        let wave = (3.0 * along * along - r2) * (12.0 - r) * exp(-r / 4.0);
        // The square is how likely the electron is there; its square root shows the faint parts.
        let k = sqrt((wave * wave / 90_000.0).min(4.0));
        let k = k * k / (0.028 + k * k) * smoothstep(52.0, 18.0, r);
        let tint = if wave >= 0.0 { plus } else { minus };
        if dark {
            add(c, tint, 0.80 * k)
        } else {
            mix(c, tint, 0.62 * k)
        }
    });
    // The nucleus.
    let (core, halo) = if dark {
        (Color::hex(0xF0FBFF), Color::hex(0x4CC9F0))
    } else {
        (Color::hex(0x0F2A55), Color::hex(0x2F9FD0))
    };
    let mut c = s.canvas();
    for (r, a) in [(1.10, 40), (0.72, 66), (0.48, 110)] {
        c.fill_circle(cx, cy, r * unit, halo.fade(a));
    }
    c.fill_circle(cx, cy, 0.28 * unit, core);
    if dark {
        stars(&mut s, 0.95, 16.0, Color::rgb(226, 238, 255), 29);
    }
    s
}

// ---------------------------------------------------------------------------------------------
// Aurora

/// Curtains of light over dark hills; by day, morning mist over them.
pub(crate) fn aurora(size: Size, dark: bool) -> Surface<'static> {
    let (w, h) = (size.w as f32, size.h as f32);
    let sky: [(f32, Light); 3] = if dark {
        [
            (0.0, hex(0x04_0918)),
            (0.55, hex(0x08_1a35)),
            (1.0, hex(0x0c_3148)),
        ]
    } else {
        [
            (0.0, hex(0xb4_cdf4)),
            (0.55, hex(0xdb_e8fb)),
            (1.0, hex(0xfb_eadb)),
        ]
    };
    let (low, high) = if dark {
        (hex(0x3d_f0b4), hex(0x4a_6cf0))
    } else {
        (hex(0x8f_e6cf), hex(0xb6_b4f6))
    };
    let mut s = field(size, |x, y| {
        let (u, v) = (x / h, y / h);
        let mut c = gradient(&sky, v / 0.86);
        for (i, (base, reach, k)) in [(0.56, 0.30, 0.85), (0.44, 0.24, 0.60), (0.33, 0.20, 0.38)]
            .into_iter()
            .enumerate()
        {
            let p = i as f32 * 2.1;
            // The foot of the curtain waves; its folds are brighter where it turns.
            let foot = base
                + 0.060 * sin(u * 2.3 + p)
                + 0.032 * sin(u * 5.1 + 1.7 * p)
                + 0.05 * (noise(u * 1.6, p, 71) - 0.5);
            let up = foot - v;
            let fold = clouds(
                u * 9.0 + 0.6 * sin(u * 3.0 + p),
                v * 0.45 + p,
                3,
                80 + i as u32,
            );
            let here = smoothstep(0.18, 0.75, noise(u * 1.1 + 4.0 * p, 0.0, 97 + i as u32));
            let shape = if up > 0.0 {
                exp(-up / (reach * (0.55 + 0.9 * fold)))
            } else {
                exp(up / 0.016)
            };
            let k = k * shape * here * (0.35 + 1.15 * smoothstep(0.25, 0.8, fold));
            let tint = mix(low, high, smoothstep(0.02, 0.9 * reach, up));
            c = if dark {
                add(c, tint, 0.78 * k)
            } else {
                mix(c, tint, 0.75 * k.min(1.0))
            };
        }
        c
    });
    if dark {
        stars(&mut s, 0.70, 7.0, Color::rgb(226, 238, 255), 47);
    }
    let hills: [(f32, f32, f32, u32); 3] = [
        (0.80, 0.10, 1.5, 0),
        (0.87, 0.085, 2.3, 1),
        (0.945, 0.06, 3.4, 2),
    ];
    let (far, near) = if dark {
        (hex(0x0b_2b3e), hex(0x03_0a14))
    } else {
        (hex(0xc3_d4ea), hex(0x7f_9cc2))
    };
    for (base, tall, freq, i) in hills {
        let line = ridge(size.w, |x| {
            let u = x / h * freq;
            (base - tall * (clouds(u + 11.0 * i as f32, 0.5, 6, 130 + i) - 0.42)) * h
        });
        let tint = mix(far, near, i as f32 / 2.0);
        below(&mut s, &line, |y| {
            mix(tint, near, smoothstep(base, base + 0.2, y / h) * 0.6)
        });
    }
    let _ = w;
    s
}

// ---------------------------------------------------------------------------------------------
// Oxide

/// Dunes of rust under a low sun.
pub(crate) fn oxide(size: Size, dark: bool) -> Surface<'static> {
    let (w, h) = (size.w as f32, size.h as f32);
    let (sx, sy) = (0.70 * w, 0.42 * h);
    let sky: [(f32, Light); 4] = if dark {
        [
            (0.0, hex(0x12_0a1a)),
            (0.35, hex(0x33_1424)),
            (0.62, hex(0x74_2c24)),
            (0.85, hex(0xb4_5530)),
        ]
    } else {
        [
            (0.0, hex(0xf3_d9c4)),
            (0.35, hex(0xf8_dcc0)),
            (0.62, hex(0xf7_c9a0)),
            (0.85, hex(0xf0_aa78)),
        ]
    };
    let glow = if dark { hex(0xff_9a5c) } else { hex(0xff_f4e2) };
    let mut s = field(size, |x, y| {
        let c = gradient(&sky, y / h);
        let (dx, dy) = ((x - sx) / h, (y - sy) / h);
        let d = sqrt(dx * dx + dy * dy);
        if dark {
            add(c, glow, 0.34 * exp(-d / 0.16))
        } else {
            mix(c, glow, 0.70 * exp(-d / 0.20))
        }
    });
    if dark {
        stars(&mut s, 0.45, 14.0, Color::rgb(255, 232, 214), 61);
    }
    let sun = if dark {
        Color::hex(0xFFC08A)
    } else {
        Color::hex(0xFFFAF0)
    };
    s.canvas().fill_circle(sx, sy, 0.085 * h, sun);
    let (far, near) = if dark {
        (hex(0x8e_3f2b), hex(0x17_0a10))
    } else {
        (hex(0xe6_9a68), hex(0x8a_3a24))
    };
    const DUNES: usize = 6;
    for i in 0..DUNES {
        let k = i as f32 / (DUNES - 1) as f32;
        let base = 0.56 + 0.40 * k * (0.75 + 0.25 * k);
        let line = ridge(size.w, |x| {
            let u = x / h;
            let p = i as f32 * 1.9;
            // Long backs with a sharper side: a wave bent by another one.
            let bend = u * (1.3 + 0.5 * k) + p + 0.45 * sin(u * 1.1 + 2.3 * p);
            let long = sin(bend + 0.35 * sin(bend));
            let small = clouds(u * 3.0 + 9.0 * p, p, 4, 170 + i as u32) - 0.5;
            (base + (0.040 + 0.028 * k) * long + 0.028 * small) * h
        });
        // Dust between the dunes: each is paler towards its foot.
        let tint = mix(far, near, k);
        let next = mix(far, near, (k - 0.22).max(0.0));
        below(&mut s, &line, |y| {
            mix(
                tint,
                next,
                0.75 * smoothstep(base - 0.03, base + 0.20, y / h),
            )
        });
    }
    s
}

// ---------------------------------------------------------------------------------------------
// Orbit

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
    let dx2: Vec<f32> = (x0..x1)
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
            *d = blend_over(*d, color.fade((a * 255.0) as u8).0);
        }
    }
}

/// Opaque `p` with `inc` (0 or 1 per colour channel) added, saturating at 255. Branch-free:
/// a channel at 255 (exact zero-byte test on `p ^ 0xFFFFFF`) drops its increment, the others
/// cannot carry.
#[inline(always)]
pub(crate) fn dither_px(p: u32, inc: u32) -> u32 {
    let t = p & 0x00FF_FFFF;
    let x = t ^ 0x00FF_FFFF;
    let full = !(((x & 0x007F_7F7F) + 0x007F_7F7F) | x | 0x007F_7F7F) & 0x0080_8080;
    0xFF00_0000 | (t + (inc & !(full >> 7)))
}

/// The SORAOS wallpaper: a vertical gradient with a soft glow at the top right, faint stars
/// (dark), and a planet with its orbit rings and a satellite, dithered against banding.
pub(crate) fn orbit(size: Size, dark: bool) -> Surface<'static> {
    let mut s = Surface::new(size.w, size.h);
    let (w, h) = (size.w as f32, size.h as f32);
    let full = Rect::new(0, 0, size.w, size.h);
    let (top, bottom, lit) = if dark {
        (0x070B1C, 0x101B44, Color::rgba(29, 78, 143, 190))
    } else {
        (0xCFDCF7, 0xE6F0FF, Color::rgba(159, 196, 240, 190))
    };
    let stops = [
        GradientStop::new(0.0, Color::hex(top)),
        GradientStop::new(1.0, Color::hex(bottom)),
    ];
    s.canvas()
        .fill_gradient(full, &LinearGradient::vertical(full, &stops));
    glow(&mut s, w * 0.95, h * 0.05, w * 0.6, h * 0.7, lit);
    if dark {
        points(&mut s, size);
    }
    planet(&mut s, size, dark);
    // Ordered dither (±1 level) hides 8-bit gradient banding on large calm areas.
    const BAYER: [i32; 16] = [0, 8, 2, 10, 12, 4, 14, 6, 3, 11, 1, 9, 15, 7, 13, 5];
    let stride = s.stride();
    for (y, row) in s.pixels_mut().chunks_mut(stride.max(1)).enumerate() {
        // Per column of the 4×4 pattern: what each channel gains, (d + 4) / 8 for d = -8..7
        // (0 or 1), saturating at 255.
        let inc: [u32; 4] =
            core::array::from_fn(|i| ((BAYER[(y & 3) * 4 + i] - 8 + 4) / 8) as u32 * 0x01_0101);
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
fn points(s: &mut Surface<'_>, size: Size) {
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

/// The planet, with three tilted orbit rings and a satellite on the first.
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
        raster.stroke_path(
            &mut c,
            &p,
            &tilt,
            (h / 500.0).max(1.0),
            Color::rgba(r, g, b, alpha),
        );
    }
    c.fill_circle(cx, cy, unit * 0.34, Color::rgba(r, g, b, 46));
    c.fill_circle(cx, cy, unit * 0.26, body);
    // At 0.9 rad along the first ring (no trigonometry in `core`: its cosine and sine).
    let at = tilt.apply(PointF::new(0.6216 * unit, 0.7833 * unit * FLAT));
    c.fill_circle(at.x, at.y, (unit * 0.07).max(3.0), moon);
}
