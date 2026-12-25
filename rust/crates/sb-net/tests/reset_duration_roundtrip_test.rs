//! `src/common/reset-duration-roundtrip.test.ts`.

use sb_net::common::fetch_with_retry::{format_reset_duration, parse_reset_duration_ms};

#[test]
fn reads_back_what_format_reset_duration_wrote() {
    for ms in [
        45_000.0,
        300_000.0,
        3_600_000.0,
        8.0 * 3_600_000.0,
        3.0 * 86_400_000.0,
    ] {
        let sentence = format!(
            "OpenAI usage quota exhausted (resets in {})",
            format_reset_duration(ms)
        );
        assert_eq!(parse_reset_duration_ms(&sentence), Some(ms), "for {ms}ms");
    }
}

#[test]
fn reads_the_live_sentence_that_caused_this() {
    assert_eq!(
        parse_reset_duration_ms(
            "OpenAI usage quota exhausted (resets in ~1h): The usage limit has been reached"
        ),
        Some(3_600_000.0)
    );
    assert_eq!(
        parse_reset_duration_ms("OpenCode (Zen/Go) usage quota exhausted (resets in ~17d): {...}"),
        Some(17.0 * 86_400_000.0)
    );
}

#[test]
fn says_hours_up_to_two_days_so_a_38_hour_bench_does_not_read_as_two_days() {
    assert_eq!(format_reset_duration(38.25 * 3_600_000.0), "~38h");
    assert_eq!(format_reset_duration(25.0 * 3_600_000.0), "~25h");
    assert_eq!(format_reset_duration(3.0 * 86_400_000.0), "~3d");
    for ms in [25.0 * 3_600_000.0, 38.0 * 3_600_000.0, 3.0 * 86_400_000.0] {
        let sentence = format!("quota exhausted (resets in {})", format_reset_duration(ms));
        assert_eq!(parse_reset_duration_ms(&sentence), Some(ms));
    }
}

#[test]
fn returns_undefined_rather_than_guessing() {
    assert_eq!(
        parse_reset_duration_ms("OpenAI rate-limited (HTTP 429)"),
        None
    );
    assert_eq!(parse_reset_duration_ms(""), None);
    assert_eq!(
        parse_reset_duration_ms("quota exhausted (resets in soon)"),
        None
    );
    assert_eq!(
        parse_reset_duration_ms("quota exhausted (resets in ~0h)"),
        None
    );
}
