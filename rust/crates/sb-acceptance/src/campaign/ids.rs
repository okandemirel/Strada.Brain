//! `campaign/types.ts`: `generateCampaignId`. The clock and `Math.random` are passed in.

use std::cell::Cell;

thread_local! {
    static CAMPAIGN_COUNTER: Cell<u64> = const { Cell::new(0) };
}

/// `campaign_<Date.now()>_<counter><random>`.
pub fn generate_campaign_id(now_ms: f64, random: impl FnOnce() -> f64) -> String {
    let counter = CAMPAIGN_COUNTER.with(|c| {
        c.set(c.get() + 1);
        c.get()
    });
    format!(
        "campaign_{}_{}{}",
        sb_js::number::number_to_string(now_ms),
        sb_js::number::to_radix_string(i64::try_from(counter).unwrap_or(i64::MAX), 36)
            .unwrap_or_default(),
        random_suffix(random())
    )
}

/// `Math.random().toString(36).slice(2, 6)`.
pub fn random_suffix(value: f64) -> String {
    fraction_digits_36(value).chars().take(4).collect()
}

/// The digits after the point of `value.toString(36)` for `0 <= value < 1`, as V8 writes them
/// (`DoubleToRadixCString`).
fn fraction_digits_36(value: f64) -> String {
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
