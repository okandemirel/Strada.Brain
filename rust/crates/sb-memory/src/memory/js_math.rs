//! `Math.log` to the last bit. The engine computes it as fdlibm does, which rounds its last sum
//! in another order than the C libraries: a score would differ from the original's in its last
//! digit.

const LN2_HI: f64 = 6.931_471_803_691_238e-1;
const LN2_LO: f64 = 1.908_214_929_270_587_7e-10;
const TWO54: f64 = 18_014_398_509_481_984.0;

fn high_word(x: f64) -> i32 {
    (x.to_bits() >> 32) as i32
}

fn with_high_word(x: f64, high: i32) -> f64 {
    f64::from_bits((x.to_bits() & 0xffff_ffff) | (u64::from(high as u32) << 32))
}

/// `Math.log(x)`.
pub(crate) fn log(x: f64) -> f64 {
    const LG: [f64; 7] = [
        6.666_666_666_666_735e-1,
        3.999_999_999_940_942e-1,
        2.857_142_874_366_239e-1,
        2.222_219_843_214_978_4e-1,
        1.818_357_216_161_805e-1,
        1.531_383_769_920_937_3e-1,
        1.479_819_860_511_658_6e-1,
    ];
    let mut x = x;
    let mut hx = high_word(x);
    let mut k = 0;
    if hx < 0x0010_0000 {
        if x == 0.0 {
            return f64::NEG_INFINITY;
        }
        if hx < 0 {
            return f64::NAN;
        }
        k -= 54;
        x *= TWO54;
        hx = high_word(x);
    }
    if hx >= 0x7ff0_0000 {
        return x + x;
    }
    k += (hx >> 20) - 1023;
    hx &= 0x000f_ffff;
    let i = (hx + 0x95f64) & 0x0010_0000;
    x = with_high_word(x, hx | (i ^ 0x3ff0_0000));
    k += i >> 20;
    let dk = f64::from(k);
    let f = x - 1.0;
    if (0x000f_ffff & (2 + hx)) < 3 {
        if f == 0.0 {
            return if k == 0 {
                0.0
            } else {
                dk * LN2_HI + dk * LN2_LO
            };
        }
        let r = f * f * (0.5 - 0.333_333_333_333_333_3 * f);
        return if k == 0 {
            f - r
        } else {
            dk * LN2_HI - ((r - dk * LN2_LO) - f)
        };
    }
    let s = f / (2.0 + f);
    let z = s * s;
    let w = z * z;
    let t1 = w * (LG[1] + w * (LG[3] + w * LG[5]));
    let t2 = z * (LG[0] + w * (LG[2] + w * (LG[4] + w * LG[6])));
    let r = t2 + t1;
    if ((hx - 0x6147a) | (0x6b851 - hx)) > 0 {
        let hfsq = 0.5 * f * f;
        if k == 0 {
            f - (hfsq - s * (hfsq + r))
        } else {
            dk * LN2_HI - ((hfsq - (s * (hfsq + r) + dk * LN2_LO)) - f)
        }
    } else if k == 0 {
        f - s * (f - r)
    } else {
        dk * LN2_HI - ((s * (f - r) - dk * LN2_LO) - f)
    }
}

#[cfg(test)]
mod tests {
    use super::log;

    /// The bits the engine gives. The first three are quotients of an index, which the C
    /// libraries round otherwise.
    #[test]
    fn rounds_as_the_engine_does() {
        for (x, bits) in [
            (4.0 / 3.0, 0x3fd2_6962_1134_db91),
            (7.0 / 5.0, 0x3fd5_88c2_d913_348e),
            (9.0 / 2.0, 0x3ff8_10b3_75dc_e91e),
            (1.0, 0x0000_0000_0000_0000),
            (1.0 / 3.0, 0xbff1_93ea_7aad_030b),
            (2.0, 0x3fe6_2e42_fefa_39ef),
            (1.0 + 1e-7, 0x3e7a_d7f2_847b_6492),
            (5e-324, 0xc087_4385_446d_71c3),
            (0.0, 0xfff0_0000_0000_0000),
            (f64::INFINITY, 0x7ff0_0000_0000_0000),
            (1e300, 0x4085_9634_47f8_7fb5),
        ] {
            assert_eq!(log(x).to_bits(), bits, "log({x})");
        }
        assert!(log(-1.0).is_nan() && log(f64::NAN).is_nan());
    }
}
