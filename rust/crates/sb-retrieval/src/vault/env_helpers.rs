//! `vault/env-helpers.ts`.

use sb_js::number::parse_int;

/// `process.env[name]` as a positive integer, `default` when it is unset, blank, not a number or
/// not positive. A fraction is cut off (`"3.7"` is 3).
pub fn parse_positive_int_env(name: &str, default: f64) -> f64 {
    let raw = sb_log::runtime_paths::env_var_os(name);
    positive_int_or(
        raw.as_deref().map(|v| v.to_string_lossy()).as_deref(),
        default,
    )
}

/// The same for the variable's value, `None` when it is unset.
pub fn positive_int_or(raw: Option<&str>, default: f64) -> f64 {
    let Some(raw) = raw else {
        return default;
    };
    if sb_js::trim(raw).is_empty() {
        return default;
    }
    let parsed = parse_int(raw, 10);
    if !parsed.is_finite() || parsed <= 0.0 {
        return default;
    }
    parsed
}
