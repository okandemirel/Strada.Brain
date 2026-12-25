//! `metrics/parse-duration.ts`: the `--since` shorthand.

use crate::host::date_now;

/// The grammar [`parse_duration_to_timestamp`] accepts, for error messages.
pub const DURATION_FORMAT_HINT: &str = "<n>d, <n>h or <n>m — e.g. 7d, 12h, 30m";

/// A `--since` window the parser could read, and whether it had to be clamped.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DurationWindow {
    /// Lower bound in ms since epoch. Never negative.
    pub since: f64,
    /// The duration reaches back past the epoch, so `since` is 0.
    pub clamped_to_epoch: bool,
}

/// `None` when the token is outside the grammar, or too large to convert to milliseconds
/// exactly.
pub fn parse_duration_window(duration: &str) -> Option<DurationWindow> {
    // `/^(\d+)([dhm])$/`
    let (digits, factor) = match duration.as_bytes().split_last()? {
        (b'd', digits) => (digits, 86_400_000.0),
        (b'h', digits) => (digits, 3_600_000.0),
        (b'm', digits) => (digits, 60_000.0),
        _ => return None,
    };
    if digits.is_empty() || !digits.iter().all(u8::is_ascii_digit) {
        return None;
    }
    let value = sb_js::number::parse_int(duration.get(..digits.len())?, 10);
    let ms = value * factor;
    // `Number.isSafeInteger`.
    if !(ms.is_finite() && ms.fract() == 0.0 && ms.abs() <= 9_007_199_254_740_991.0) {
        return None;
    }
    let since = date_now() - ms;
    Some(if since >= 0.0 {
        DurationWindow {
            since,
            clamped_to_epoch: false,
        }
    } else {
        DurationWindow {
            since: 0.0,
            clamped_to_epoch: true,
        }
    })
}

/// The lower bound alone.
pub fn parse_duration_to_timestamp(duration: &str) -> Option<f64> {
    parse_duration_window(duration).map(|window| window.since)
}
