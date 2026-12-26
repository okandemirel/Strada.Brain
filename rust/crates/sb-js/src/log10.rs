//! `Math.log10` as V8 computes it: fdlibm's `log10` over fdlibm's `log`. The platform's own
//! functions and other ports of them differ from it in the last bit, and from one another.

/// `Math.log10(x)`.
pub fn log10(x: f64) -> f64 {
    const TWO54: f64 = 18_014_398_509_481_984.0;
    const LOG10_2HI: f64 = 3.010_299_956_636_117_7e-1;
    const LOG10_2LO: f64 = 3.694_239_077_158_931e-13;
    if x == 0.0 {
        return f64::NEG_INFINITY;
    }
    if x < 0.0 {
        return f64::NAN;
    }
    if !x.is_finite() || x == 1.0 {
        return if x == 1.0 { 0.0 } else { x };
    }
    // A subnormal is scaled up first.
    let (x, scaled) = if x < f64::MIN_POSITIVE {
        (x * TWO54, -54)
    } else {
        (x, 0)
    };
    let bits = x.to_bits();
    let k = scaled + (bits >> 52) as i32 - 1023;
    let i = i32::from(k < 0);
    let mantissa = f64::from_bits((bits & FRACTION) | ((0x3ff - i as u64) << 52));
    let y = f64::from(k + i);
    let z = y * LOG10_2LO + std::f64::consts::LOG10_E * log(mantissa);
    z + y * LOG10_2HI
}

const FRACTION: u64 = 0x000f_ffff_ffff_ffff;

/// fdlibm's `log` of a normal positive number.
fn log(x: f64) -> f64 {
    const LN2_HI: f64 = 6.931_471_803_691_238e-1;
    const LN2_LO: f64 = 1.908_214_929_270_587_7e-10;
    const LG: [f64; 7] = [
        6.666_666_666_666_735e-1,
        3.999_999_999_940_942e-1,
        2.857_142_874_366_239e-1,
        2.222_219_843_214_978_4e-1,
        1.818_357_216_161_805e-1,
        1.531_383_769_920_937_3e-1,
        1.479_819_860_511_658_6e-1,
    ];
    let bits = x.to_bits();
    let high = (bits >> 32) as i32 & 0x000f_ffff;
    let i = (high + 0x95f64) & 0x10_0000;
    let k = (bits >> 52) as i32 - 1023 + (i >> 20);
    // Between sqrt(2)/2 and sqrt(2).
    let f = f64::from_bits((bits & FRACTION) | (((i ^ 0x3ff0_0000) as u64) << 32)) - 1.0;
    let dk = f64::from(k);
    if 0x000f_ffff & (2 + high) < 3 {
        if f == 0.0 {
            return dk * LN2_HI + dk * LN2_LO;
        }
        let r = f * f * (0.5 - 0.333_333_333_333_333_3 * f);
        return dk * LN2_HI - ((r - dk * LN2_LO) - f);
    }
    let [lg1, lg2, lg3, lg4, lg5, lg6, lg7] = LG;
    let s = f / (2.0 + f);
    let z = s * s;
    let w = z * z;
    let t1 = w * (lg2 + w * (lg4 + w * lg6));
    let t2 = z * (lg1 + w * (lg3 + w * (lg5 + w * lg7)));
    let r = t2 + t1;
    if ((high - 0x6147a) | (0x6b851 - high)) > 0 {
        let hfsq = 0.5 * f * f;
        dk * LN2_HI - ((hfsq - (s * (hfsq + r) + dk * LN2_LO)) - f)
    } else {
        dk * LN2_HI - ((s * (f - r) - dk * LN2_LO) - f)
    }
}

#[cfg(test)]
mod tests {
    use super::log10;

    /// What Node 26.15.0 answers.
    #[test]
    fn it_answers_what_node_does() {
        for (x, answer) in [
            (5e-324, -323.3062153431158),
            (1e-310, -310.0),
            (0.001, -3.0),
            (0.75, -0.12493873660829993),
            (1.0, 0.0),
            (1.0000001, 4.3429446044209946e-8),
            (4591.0, 3.6619072927660206),
            (5427.0, 3.7345598215794764),
            (8192.0, 3.9133899436317554),
            (200000.0, 5.301029995663981),
            (1000000.0, 6.0),
            (2097152.0, 6.321629908943605),
            (1.7976931348623157e308, 308.25471555991675),
        ] {
            assert_eq!(log10(x).to_bits(), f64::to_bits(answer), "{x}");
        }
        assert_eq!(log10(0.0), f64::NEG_INFINITY);
        assert_eq!(log10(-0.0), f64::NEG_INFINITY);
        assert_eq!(log10(f64::INFINITY), f64::INFINITY);
        assert!(log10(-1.0).is_nan());
        assert!(log10(f64::NAN).is_nan());
    }
}
