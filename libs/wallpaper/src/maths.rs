//! The few functions of real numbers the drawings need (`core` has none of them), good to about
//! one part in a thousand, which is less than one step of colour.

/// `x` rounded down.
pub(crate) fn floor(x: f32) -> f32 {
    let t = x as i32 as f32;
    if t > x { t - 1.0 } else { t }
}

/// Square root (0 for negative numbers).
pub(crate) fn sqrt(x: f32) -> f32 {
    if x <= 0.0 {
        return 0.0;
    }
    let mut y = f32::from_bits((x.to_bits() >> 1) + 0x1fbd_1df5);
    y = 0.5 * (y + x / y);
    0.5 * (y + x / y)
}

/// e to the power of `x`.
pub(crate) fn exp(x: f32) -> f32 {
    // 2^k · 2^f with f in 0..1, the second by a polynomial.
    let t = (x * core::f32::consts::LOG2_E).clamp(-120.0, 120.0);
    let k = floor(t);
    let f = t - k;
    let p = 1.0 + f * (0.695_976_2 + f * (0.224_940_4 + f * 0.079_083_4));
    f32::from_bits(((k as i32 + 127) as u32) << 23) * p
}

/// Sine of an angle in radians.
pub(crate) fn sin(x: f32) -> f32 {
    // One turn is 1; the half wave by a parabola, then corrected.
    let t = x * (0.5 * core::f32::consts::FRAC_1_PI);
    let t = t - floor(t + 0.5);
    let y = t * (8.0 - 16.0 * t.abs());
    y * (0.775 + 0.225 * y.abs())
}

/// 0 up to `a`, 1 from `b` on, smooth between.
pub(crate) fn smoothstep(a: f32, b: f32, x: f32) -> f32 {
    let t = ((x - a) / (b - a)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}
