//! `Date.parse` of the times .NET writes with `ToString('o')`, which is how the start of a
//! process is asked for on Windows. The answers are Node 26's.

use sb_js::date::parse;

#[test]
fn digits_past_the_millisecond_are_dropped() {
    for (text, ms) in [
        ("2026-01-02T03:04:05.1234567Z", 1_767_323_045_123.0),
        ("2026-01-02T03:04:05.1239999Z", 1_767_323_045_123.0),
        ("2026-01-02T03:04:05.9999999Z", 1_767_323_045_999.0),
        ("2026-01-02T03:04:05.1234567+03:00", 1_767_312_245_123.0),
        ("2026-01-02T03:04:05.1Z", 1_767_323_045_100.0),
    ] {
        assert_eq!(parse(text), ms, "{text}");
    }
}
