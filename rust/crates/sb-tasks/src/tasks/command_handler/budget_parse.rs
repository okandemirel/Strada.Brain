//! The token budget of `/token` and of a recovery sentence.

use sb_js::number::{parse_float, round};

/// Lower bound for `/token` budget input (absolute tokens).
pub(super) const TOKEN_BUDGET_MIN: f64 = 1_000.0;
/// Upper bound for `/token` budget input (absolute tokens).
pub(super) const TOKEN_BUDGET_MAX: f64 = 100_000_000.0;

/// The rounded value, or `None` when out of range or not finite; `-1` is unlimited.
pub(super) fn validate_token_budget(tokens: f64) -> Option<f64> {
    if !tokens.is_finite() || tokens < -1.0 {
        return None;
    }
    let rounded = round(tokens);
    if rounded > TOKEN_BUDGET_MAX {
        return None;
    }
    if rounded < TOKEN_BUDGET_MIN && rounded != -1.0 {
        return None;
    }
    Some(rounded)
}

fn digits(text: &str) -> bool {
    !text.is_empty() && text.bytes().all(|b| b.is_ascii_digit())
}

/// A value like `"500"`, `"500k"`, `"500_000"`, `"1,000,000"`, as tokens.
pub(super) fn parse_token_budget_input(raw: &str) -> Option<f64> {
    let cleaned = sb_js::to_lower_case(sb_js::trim(raw)).replace(['_', ','], "");
    if cleaned == "-1" || cleaned == "unlimited" {
        return Some(-1.0);
    }
    // `^(\d+(?:\.\d+)?)k$`
    if let Some(number) = cleaned.strip_suffix('k') {
        let decimal = match number.split_once('.') {
            Some((whole, fraction)) => digits(whole) && digits(fraction),
            None => digits(number),
        };
        if decimal {
            let n = parse_float(number);
            if !n.is_finite() || n < 0.0 {
                return None;
            }
            return Some(round(n * 1000.0));
        }
    }
    if digits(&cleaned) {
        // `parseInt` of digits alone is the number they spell.
        let n = parse_float(&cleaned);
        if !n.is_finite() || n < 0.0 {
            return None;
        }
        return Some(n);
    }
    None
}
