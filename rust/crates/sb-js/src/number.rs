//! Numbers as text and back: `String(n)`, `toFixed`, `toLocaleString("en-US")`, `toString(radix)`
//! of a whole number, `Math.round`, `parseInt`, `parseFloat` and `Number(text)`.

use crate::error::{JsError, range_error};
use crate::text::{trim, trim_start};

/// `String(n)`: `1e+21`, `5e-324`, `0` for `-0`, `NaN`, `-Infinity`.
pub fn number_to_string(n: f64) -> String {
    ryu_js::Buffer::new().format(n).to_owned()
}

/// `n.toFixed(digits)`.
pub fn to_fixed(n: f64, digits: u32) -> Result<String, JsError> {
    let digits = u8::try_from(digits)
        .ok()
        .filter(|d| *d <= 100)
        .ok_or_else(|| range_error("toFixed() digits argument must be between 0 and 100"))?;
    Ok(ryu_js::Buffer::new().format_to_fixed(n, digits).to_owned())
}

/// `n.toLocaleString("en-US")`: groups of three and at most three fraction digits, halves of
/// the shortest decimal form rounded away from zero.
pub fn to_locale_string_en_us(n: f64) -> String {
    if n.is_nan() {
        return "NaN".to_owned();
    }
    let sign = if n.is_sign_negative() { "-" } else { "" };
    if n.is_infinite() {
        return format!("{sign}∞");
    }
    // V8's shortest round-trip digits, written out without an exponent.
    let shortest = without_exponent(&number_to_string(n.abs()));
    let (whole, fraction) = shortest.split_once('.').unwrap_or((&shortest, ""));
    let mut digits: Vec<u8> = whole.bytes().chain(fraction.bytes().take(3)).collect();
    let mut point = whole.chars().count();
    digits.resize(point + 3, b'0');
    if fraction.as_bytes().get(3).is_some_and(|&d| d >= b'5') {
        let mut carry = true;
        for d in digits.iter_mut().rev() {
            if *d == b'9' {
                *d = b'0';
            } else {
                *d += 1;
                carry = false;
                break;
            }
        }
        if carry {
            digits.insert(0, b'1');
            point += 1;
        }
    }
    let mut out = String::from(sign);
    for (i, d) in digits.iter().take(point).enumerate() {
        if i > 0 && (point - i) % 3 == 0 {
            out.push(',');
        }
        out.push(char::from(*d));
    }
    let tail: String = digits.iter().skip(point).map(|&d| char::from(d)).collect();
    let tail = tail.trim_end_matches('0');
    if !tail.is_empty() {
        out.push('.');
        out.push_str(tail);
    }
    out
}

/// `1.5e+21` as `1500000000000000000000`, and `1e-7` as `0.0000001`.
fn without_exponent(text: &str) -> String {
    let Some((mantissa, exponent)) = text.split_once('e') else {
        return text.to_owned();
    };
    let (whole, fraction) = mantissa.split_once('.').unwrap_or((mantissa, ""));
    let digits: String = whole.chars().chain(fraction.chars()).collect();
    let zeros = |n: usize| "0".repeat(n);
    match exponent.parse::<i32>().unwrap_or(0) {
        e @ 0.. => {
            let after = usize::try_from(e).unwrap_or(0);
            format!(
                "{digits}{}",
                zeros(after.saturating_sub(fraction.chars().count()))
            )
        }
        e => {
            let before = usize::try_from(-e).unwrap_or(1).saturating_sub(1);
            format!("0.{}{digits}", zeros(before))
        }
    }
}

/// `n.toString(radix)` for a whole number (`Date.now().toString(36)`).
pub fn to_radix_string(n: i64, radix: u32) -> Result<String, JsError> {
    if !(2..=36).contains(&radix) {
        return Err(range_error(
            "toString() radix argument must be between 2 and 36",
        ));
    }
    // V8's `DoubleToRadixCString`, in doubles as it computes: past 2^53 the low digits are
    // written as zeros and the rest are what the rounded divisions leave.
    if radix == 10 {
        return Ok(number_to_string(n as f64));
    }
    const FIRST_WITH_EXPONENT: f64 = 9_007_199_254_740_992.0;
    let base = f64::from(radix);
    let mut left = (n as f64).abs();
    let mut digits = Vec::new();
    while left / base >= FIRST_WITH_EXPONENT {
        left /= base;
        digits.push('0');
    }
    loop {
        let remainder = left % base;
        digits.push(char::from_digit(remainder as u32, radix).unwrap_or('0'));
        left = (left - remainder) / base;
        if left <= 0.0 {
            break;
        }
    }
    if n < 0 {
        digits.push('-');
    }
    Ok(digits.iter().rev().collect())
}

/// `Math.max(a, b)`: NaN wins, and `0` is above `-0`.
#[must_use]
pub fn js_max(a: f64, b: f64) -> f64 {
    if a.is_nan() || b.is_nan() {
        f64::NAN
    } else if a > b || (a == b && a.is_sign_positive()) {
        a
    } else {
        b
    }
}

/// `Math.min(a, b)`: NaN wins, and `-0` is below `0`.
#[must_use]
pub fn js_min(a: f64, b: f64) -> f64 {
    -js_max(-a, -b)
}

/// `Math.round`: halves toward positive infinity, `-0` for negatives that round to zero.
pub fn round(n: f64) -> f64 {
    if !n.is_finite() {
        return n;
    }
    let floor = n.floor();
    let out = if n - floor >= 0.5 { floor + 1.0 } else { floor };
    if out == 0.0 { 0.0_f64.copysign(n) } else { out }
}

fn sign_of(text: &str) -> (f64, &str) {
    match text.strip_prefix('-') {
        Some(rest) => (-1.0, rest),
        None => (1.0, text.strip_prefix('+').unwrap_or(text)),
    }
}

/// The digits after the point of `value.toString(36)` for `0 <= value < 1`, as V8 writes them
/// (`DoubleToRadixCString`).
pub fn fraction_digits_36(value: f64) -> String {
    const RADIX: f64 = 36.0;
    if !(value > 0.0 && value < 1.0) {
        return String::new();
    }
    let next = f64::from_bits(value.to_bits() + 1);
    // Half the distance to the next double, but never zero.
    let mut delta = (0.5 * (next - value)).max(f64::from_bits(1));
    let mut fraction = value;
    let mut digits: Vec<u32> = Vec::new();
    while fraction >= delta {
        fraction *= RADIX;
        delta *= RADIX;
        let digit = fraction as u32;
        digits.push(digit);
        fraction -= f64::from(digit);
        // Round to even.
        if (fraction > 0.5 || (fraction == 0.5 && digit & 1 == 1)) && fraction + delta > 1.0 {
            // Carry back over the digits already written.
            while let Some(last) = digits.pop() {
                if last + 1 < 36 {
                    digits.push(last + 1);
                    break;
                }
            }
            break;
        }
    }
    digits
        .into_iter()
        .filter_map(|d| char::from_digit(d, 36))
        .collect()
}

/// The value of digits in `radix` as V8 rounds it: correctly for 10 and the powers of two,
/// approximately past 2^53 for the rest.
fn whole_number(digits: &str, radix: u32) -> f64 {
    if radix == 10 {
        digits.parse().unwrap_or(f64::NAN)
    } else if radix.is_power_of_two() {
        power_of_two(digits, radix)
    } else {
        in_parts(digits, radix)
    }
}

/// V8's `InternalStringToIntDouble`: the first 53 bits, rounded half to even by all the rest.
fn power_of_two(digits: &str, radix: u32) -> f64 {
    let bits = radix.trailing_zeros();
    let mut digits = digits.chars().filter_map(|c| c.to_digit(radix));
    let mut number = 0_u64;
    while let Some(digit) = digits.next() {
        number = (number << bits) | u64::from(digit);
        let overflow = number >> 53;
        if overflow == 0 {
            continue;
        }
        let dropped = u64::BITS - overflow.leading_zeros();
        let rest = number & ((1 << dropped) - 1);
        let half = 1 << (dropped - 1);
        number >>= dropped;
        let mut exponent = dropped;
        let mut zero_tail = true;
        for digit in digits.by_ref() {
            zero_tail &= digit == 0;
            exponent = exponent.saturating_add(bits);
        }
        if rest > half || (rest == half && (number & 1 != 0 || !zero_tail)) {
            number += 1;
        }
        return number as f64 * 2_f64.powi(i32::try_from(exponent).unwrap_or(i32::MAX));
    }
    number as f64
}

/// V8's loop for the other radices: as many digits as fit 32 bits at a time, then one rounded
/// multiply and add in doubles.
fn in_parts(digits: &str, radix: u32) -> f64 {
    const LARGEST_MULTIPLIER: u32 = u32::MAX / 36;
    // Leading zeros are skipped first: they would move where the parts are cut.
    let mut digits = digits
        .trim_start_matches('0')
        .chars()
        .filter_map(|c| c.to_digit(radix))
        .peekable();
    let mut number = 0.0;
    while digits.peek().is_some() {
        let (mut part, mut multiplier) = (0, 1);
        while let Some(&digit) = digits.peek() {
            let next = multiplier * radix;
            if next > LARGEST_MULTIPLIER {
                break;
            }
            (part, multiplier) = (part * radix + digit, next);
            digits.next();
        }
        // One rounding, as V8's compiler fuses the two operations on arm64.
        number = f64::mul_add(number, f64::from(multiplier), f64::from(part));
    }
    number
}

/// `parseInt(text, radix)`; a `radix` of 0 is an absent one.
pub fn parse_int(text: &str, radix: u32) -> f64 {
    let (sign, mut rest) = sign_of(trim_start(text));
    let mut radix = radix;
    if (radix == 0 || radix == 16)
        && let Some(hex) = rest.strip_prefix("0x").or_else(|| rest.strip_prefix("0X"))
    {
        rest = hex;
        radix = 16;
    }
    if radix == 0 {
        radix = 10;
    }
    if !(2..=36).contains(&radix) {
        return f64::NAN;
    }
    let digits = rest
        .split(|c: char| !c.is_digit(radix))
        .next()
        .unwrap_or_default();
    if digits.is_empty() {
        f64::NAN
    } else {
        sign * whole_number(digits, radix)
    }
}

/// How many bytes of `text` are a `StrUnsignedDecimalLiteral`.
#[allow(clippy::disallowed_methods)]
fn decimal_prefix(text: &str) -> usize {
    if text.starts_with("Infinity") {
        return "Infinity".len();
    }
    let bytes = text.as_bytes();
    let digits_from = |at: usize| {
        bytes
            .iter()
            .skip(at)
            .take_while(|b| b.is_ascii_digit())
            .count()
    };
    let whole = digits_from(0);
    let mut end = whole;
    let mut fraction = 0;
    if bytes.get(end) == Some(&b'.') {
        fraction = digits_from(end + 1);
        end += 1 + fraction;
    }
    if whole == 0 && fraction == 0 {
        return 0;
    }
    if matches!(bytes.get(end), Some(b'e' | b'E')) {
        let signed = usize::from(matches!(bytes.get(end + 1), Some(b'+' | b'-')));
        let exponent = digits_from(end + 1 + signed);
        if exponent > 0 {
            end += 1 + signed + exponent;
        }
    }
    end
}

/// `parseFloat(text)`.
pub fn parse_float(text: &str) -> f64 {
    let (sign, rest) = sign_of(trim_start(text));
    match rest.get(..decimal_prefix(rest)) {
        Some(literal) if !literal.is_empty() => sign * literal.parse().unwrap_or(f64::NAN),
        _ => f64::NAN,
    }
}

/// `Number(text)`.
pub fn to_number(text: &str) -> f64 {
    let text = trim(text);
    if text.is_empty() {
        return 0.0;
    }
    for (prefix, radix) in [("0x", 16), ("0o", 8), ("0b", 2)] {
        let body = text
            .get(..2)
            .filter(|head| head.eq_ignore_ascii_case(prefix))
            .and_then(|_| text.get(2..));
        if let Some(body) = body {
            return if !body.is_empty() && body.chars().all(|c| c.is_digit(radix)) {
                whole_number(body, radix)
            } else {
                f64::NAN
            };
        }
    }
    let (sign, rest) = sign_of(text);
    match rest.get(decimal_prefix(rest)..) {
        Some("") if !rest.is_empty() => sign * rest.parse().unwrap_or(f64::NAN),
        _ => f64::NAN,
    }
}
