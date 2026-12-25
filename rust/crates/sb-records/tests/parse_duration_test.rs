//! Counterparts of `src/metrics/parse-duration.test.ts`.

use sb_records::host::test_hooks::set_now;
use sb_records::metrics::parse_duration::{
    DURATION_FORMAT_HINT, parse_duration_to_timestamp, parse_duration_window,
};

/// `new Date("2026-09-02T12:00:00Z")`.
const NOW: f64 = 1_788_350_400_000.0;

#[test]
fn returns_now_minus_the_duration_for_the_supported_units() {
    set_now(Some(NOW));
    assert_eq!(
        parse_duration_to_timestamp("7d"),
        Some(NOW - 7.0 * 86_400_000.0)
    );
    assert_eq!(
        parse_duration_to_timestamp("12h"),
        Some(NOW - 12.0 * 3_600_000.0)
    );
    assert_eq!(
        parse_duration_to_timestamp("30m"),
        Some(NOW - 30.0 * 60_000.0)
    );
    assert_eq!(parse_duration_to_timestamp("0d"), Some(NOW));
}

#[test]
fn returns_null_never_a_timestamp_for_a_token_it_cannot_parse() {
    for bad in [
        "1w", "7days", "2weeks", "24hr", "7", "1D", "1 d", "1.5d", "30s", "",
    ] {
        assert_eq!(parse_duration_to_timestamp(bad), None, "{bad}");
    }
}

#[test]
fn returns_null_for_a_duration_that_overflows() {
    assert_eq!(parse_duration_to_timestamp("999999999999d"), None);
}

#[test]
fn clamps_a_window_that_reaches_past_the_epoch() {
    set_now(Some(NOW));

    let window = parse_duration_window("30000d").expect("a window");
    assert_eq!(window.since, 0.0);
    assert!(window.clamped_to_epoch);

    let fits = parse_duration_window("7d").expect("a window");
    assert_eq!(fits.since, NOW - 7.0 * 86_400_000.0);
    assert!(!fits.clamped_to_epoch);

    assert_eq!(parse_duration_to_timestamp("30000d"), Some(0.0));
}

#[test]
fn publishes_the_accepted_grammar_for_error_messages() {
    // `/\d+d/`, `/\d+h/`, `/\d+m/`.
    for unit in ['d', 'h', 'm'] {
        let found = DURATION_FORMAT_HINT
            .chars()
            .zip(DURATION_FORMAT_HINT.chars().skip(1))
            .any(|(a, b)| a.is_ascii_digit() && b == unit);
        assert!(found, "{unit}");
    }
}
