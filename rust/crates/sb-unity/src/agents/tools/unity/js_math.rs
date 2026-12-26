//! `Math.sin`, `Math.cos` and `Math.hypot` to the last bit, for the files these tools write.
//!
//! V8 computes sine and cosine with fdlibm's polynomials in Horner order; the platform's libm
//! and the `libm` crate (musl's regrouping) round differently in about one argument in a
//! hundred. The argument reduction here is fdlibm's for `|x|` below 2^19·π/2, which covers every
//! angle these tools take. `Math.pow` needs nothing: it is the platform's `pow`, as `powf` is.
//!
//! The constants are fdlibm's, written with all the digits of the original source.

#![allow(
    clippy::excessive_precision,
    clippy::unreadable_literal,
    clippy::approx_constant
)]

const S1: f64 = -1.66666666666666324348e-01;
const S2: f64 = 8.33333333332248946124e-03;
const S3: f64 = -1.98412698298579493134e-04;
const S4: f64 = 2.75573137070700676789e-06;
const S5: f64 = -2.50507602534068634195e-08;
const S6: f64 = 1.58969099521155010221e-10;

const C1: f64 = 4.16666666666666019037e-02;
const C2: f64 = -1.38888888888741095749e-03;
const C3: f64 = 2.48015872894767294178e-05;
const C4: f64 = -2.75573143513906633035e-07;
const C5: f64 = 2.08757232129817482790e-09;
const C6: f64 = -1.13596475577881948265e-11;

const INVPIO2: f64 = 6.36619772367581382433e-01;
const PIO2_1: f64 = 1.57079632673412561417e+00;
const PIO2_1T: f64 = 6.07710050650619224932e-11;
const PIO2_2: f64 = 6.07710050630396597660e-11;
const PIO2_2T: f64 = 2.02226624879595063154e-21;
const PIO2_3: f64 = 2.02226624871116645580e-21;
const PIO2_3T: f64 = 8.47842766036889956997e-32;

fn high(x: f64) -> u32 {
    (x.to_bits() >> 32) as u32
}

/// `__kernel_sin(x, y, iy)`; `y` is the tail of `x`, `None` where there is none.
fn kernel_sin(x: f64, y: Option<f64>) -> f64 {
    if high(x) & 0x7fff_ffff < 0x3e40_0000 {
        return x;
    }
    let z = x * x;
    let v = z * x;
    let r = S2 + z * (S3 + z * (S4 + z * (S5 + z * S6)));
    match y {
        None => x + v * (S1 + z * r),
        Some(y) => x - ((z * (0.5 * y - v * r) - y) - v * S1),
    }
}

/// `__kernel_cos(x, y)`.
fn kernel_cos(x: f64, y: f64) -> f64 {
    let ix = high(x) & 0x7fff_ffff;
    if ix < 0x3e40_0000 {
        return 1.0;
    }
    let z = x * x;
    let r = z * (C1 + z * (C2 + z * (C3 + z * (C4 + z * (C5 + z * C6)))));
    if ix < 0x3fd3_3333 {
        return 1.0 - (0.5 * z - (z * r - x * y));
    }
    let qx = if ix > 0x3fe9_0000 {
        0.28125
    } else {
        f64::from_bits(u64::from(ix - 0x0020_0000) << 32)
    };
    let iz = 0.5 * z - qx;
    let a = 1.0 - qx;
    a - (iz - (z * r - x * y))
}

/// `__ieee754_rem_pio2` for `π/4 < |x| < 2^19·π/2`: the multiple of π/2 and what is left, in
/// two parts.
#[allow(clippy::cast_possible_truncation)] // below 2^20
fn rem_pio2(x: f64) -> (i32, f64, f64) {
    let t = x.abs();
    let n = (t * INVPIO2 + 0.5) as i32;
    let fnn = f64::from(n);
    let mut r = t - fnn * PIO2_1;
    let mut w = fnn * PIO2_1T;
    let ix = high(x) & 0x7fff_ffff;
    let j = (ix >> 20) as i32;
    let mut y0 = r - w;
    let exponent = |v: f64| ((high(v) >> 20) & 0x7ff) as i32;
    if j - exponent(y0) > 16 {
        let t2 = r;
        w = fnn * PIO2_2;
        r = t2 - w;
        w = fnn * PIO2_2T - ((t2 - r) - w);
        y0 = r - w;
        if j - exponent(y0) > 49 {
            let t3 = r;
            w = fnn * PIO2_3;
            r = t3 - w;
            w = fnn * PIO2_3T - ((t3 - r) - w);
            y0 = r - w;
        }
    }
    let y1 = (r - y0) - w;
    if x.is_sign_negative() {
        (-n, -y0, -y1)
    } else {
        (n, y0, y1)
    }
}

/// `Math.sin`.
pub(crate) fn sin(x: f64) -> f64 {
    let ix = high(x) & 0x7fff_ffff;
    if ix <= 0x3fe9_21fb {
        return kernel_sin(x, None);
    }
    if ix >= 0x7ff0_0000 {
        return f64::NAN;
    }
    let (n, y0, y1) = rem_pio2(x);
    match n & 3 {
        0 => kernel_sin(y0, Some(y1)),
        1 => kernel_cos(y0, y1),
        2 => -kernel_sin(y0, Some(y1)),
        _ => -kernel_cos(y0, y1),
    }
}

/// `Math.cos`.
pub(crate) fn cos(x: f64) -> f64 {
    let ix = high(x) & 0x7fff_ffff;
    if ix <= 0x3fe9_21fb {
        return kernel_cos(x, 0.0);
    }
    if ix >= 0x7ff0_0000 {
        return f64::NAN;
    }
    let (n, y0, y1) = rem_pio2(x);
    match n & 3 {
        0 => kernel_cos(y0, y1),
        1 => -kernel_sin(y0, Some(y1)),
        2 => -kernel_cos(y0, y1),
        _ => kernel_sin(y0, Some(y1)),
    }
}

/// `Math.hypot`: scaled by the largest magnitude, with a compensated sum.
pub(crate) fn hypot(values: &[f64]) -> f64 {
    let max = values.iter().fold(0.0_f64, |m, v| m.max(v.abs()));
    if values.iter().any(|v| v.is_infinite()) {
        return f64::INFINITY;
    }
    if values.iter().any(|v| v.is_nan()) {
        return f64::NAN;
    }
    if max == 0.0 {
        return 0.0;
    }
    let (mut sum, mut compensation) = (0.0_f64, 0.0_f64);
    for value in values {
        let n = value.abs() / max;
        let summand = n * n - compensation;
        let preliminary = sum + summand;
        compensation = (preliminary - sum) - summand;
        sum = preliminary;
    }
    sum.sqrt() * max
}
