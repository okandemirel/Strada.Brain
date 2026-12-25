//! `src/channels/channel-messages.interface.test.ts`.

use sb_contracts::channels::channel_messages_interface::{
    INBOUND_TEXT_KEEP_LENGTH, MAX_INCOMING_TEXT_LENGTH, limit_incoming_text,
};
use sb_js::JsString;

fn limited(text: &str) -> String {
    limit_incoming_text(&text.into()).to_string_lossy()
}

#[test]
fn returns_short_text_unchanged() {
    assert_eq!(limited("hello"), "hello");
}

#[test]
fn returns_text_exactly_at_the_cap_unchanged_no_marker_when_nothing_was_dropped() {
    let exact = "a".repeat(MAX_INCOMING_TEXT_LENGTH);
    assert_eq!(limited(&exact), exact);
}

#[test]
fn discloses_truncation_in_band_with_the_exact_dropped_count_and_stays_within_the_cap_audited_2026_09_02()
 {
    let out = limit_incoming_text(&JsString::from("a".repeat(40_000).as_str()));
    assert!(out.len() <= MAX_INCOMING_TEXT_LENGTH);
    let out = out.to_string_lossy();
    assert!(out.starts_with(&"a".repeat(INBOUND_TEXT_KEEP_LENGTH)));
    let dropped = 40_000 - INBOUND_TEXT_KEEP_LENGTH;
    assert!(out.contains(&format!(
        "[TRUNCATED: {dropped} characters dropped by the {MAX_INCOMING_TEXT_LENGTH}-char inbound \
         limit"
    )));
    let body = sb_js::slice16(&out, 0, Some(INBOUND_TEXT_KEEP_LENGTH as i64));
    assert_eq!(sb_js::len16(&body) + dropped, 40_000);
}

#[test]
fn does_not_leave_a_lone_high_surrogate_when_the_cap_splits_a_surrogate_pair() {
    let head = "a".repeat(INBOUND_TEXT_KEEP_LENGTH - 1);
    let long = format!("{head}😀{}", "b".repeat(300));
    let out = limit_incoming_text(&long.as_str().into());
    let text = out.to_string_lossy();
    assert!(text.starts_with(&head));
    let at = |i: usize| out.units().get(i).copied().unwrap_or_default();
    let boundary = at(sb_js::len16(&head) - 1);
    assert!(!(0xd800..=0xdbff).contains(&boundary));
    assert_eq!(at(sb_js::len16(&head)), u16::from(b'\n'));
    let dropped = sb_js::len16(&long) - sb_js::len16(&head);
    assert!(text.contains(&format!("[TRUNCATED: {dropped} characters dropped")));
}

#[test]
fn keeps_a_complete_surrogate_pair_that_ends_exactly_at_the_kept_length() {
    let head = "a".repeat(INBOUND_TEXT_KEEP_LENGTH - 2);
    let out = limited(&format!("{head}😀{}", "b".repeat(300)));
    assert!(out.starts_with(&format!("{head}😀")));
    assert!(out.contains("[TRUNCATED: 300 characters dropped"));
}
