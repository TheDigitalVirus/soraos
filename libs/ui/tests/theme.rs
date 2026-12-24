//! The two SORAOS palettes stay readable: WCAG contrast ratios of the pairs the toolkit draws.

#[path = "../examples/common/harness.rs"]
#[allow(dead_code)]
mod harness;

use harness::fonts;
use sora_ui::{Color, Theme};

/// Relative luminance of an opaque colour (WCAG 2.1).
fn luminance(c: Color) -> f32 {
    let lin = |v: u8| {
        let v = f32::from(v) / 255.0;
        if v <= 0.04045 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) }
    };
    0.2126 * lin(c.r()) + 0.7152 * lin(c.g()) + 0.0722 * lin(c.b())
}

fn contrast(a: Color, b: Color) -> f32 {
    let (a, b) = (luminance(a), luminance(b));
    (a.max(b) + 0.05) / (a.min(b) + 0.05)
}

#[test]
fn text_stays_readable_in_both_themes() {
    for (name, t) in [("alvorada", Theme::light(fonts())), ("azul-noite", Theme::dark(fonts()))] {
        let p = t.colors;
        let pairs = [
            ("text on bg", p.text, p.bg, 7.0),
            ("text on surface", p.text, p.surface, 7.0),
            ("text on chrome", p.text, p.chrome, 7.0),
            ("dim text on surface", p.text_dim, p.surface, 4.5),
            ("on accent", p.on_accent, p.accent, 4.5),
            ("accent on surface", p.accent, p.surface, 3.0),
            ("text on selection", p.text, p.accent_soft, 4.5),
            ("tooltip", p.on_tooltip, p.tooltip, 7.0),
        ];
        for (what, fg, bg, min) in pairs {
            let c = contrast(fg, bg);
            assert!(c >= min, "{name}: {what} is {c:.2}:1, want {min}:1");
        }
    }
}
