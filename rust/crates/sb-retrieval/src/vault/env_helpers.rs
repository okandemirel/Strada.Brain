//! `vault/env-helpers.ts`.

use sb_js::number::parse_int;

/// `process.env[name]` as a positive integer, `default` when it is unset, blank, not a number or
/// not positive. A fraction is cut off (`"3.7"` is 3).
pub fn parse_positive_int_env(name: &str, default: f64) -> f64 {
    let Some(raw) = std::env::var_os(name) else {
        return default;
    };
    let raw = raw.to_string_lossy();
    if sb_js::trim(&raw).is_empty() {
        return default;
    }
    let parsed = parse_int(&raw, 10);
    if !parsed.is_finite() || parsed <= 0.0 {
        return default;
    }
    parsed
}
