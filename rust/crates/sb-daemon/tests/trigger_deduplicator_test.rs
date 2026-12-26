//! `daemon/dedup/trigger-deduplicator.test.ts`, case by case.

use sb_daemon::daemon::dedup::trigger_deduplicator::{SuppressionReason, TriggerDeduplicator};
use sb_rt::date_now;

fn dedup() -> TriggerDeduplicator {
    TriggerDeduplicator::new(300_000.0)
}

fn suppress(d: &TriggerDeduplicator, name: &str, content: &str, now: f64, cooldown: f64) -> bool {
    d.should_suppress(name, &content.into(), now, cooldown)
}

fn record(d: &TriggerDeduplicator, name: &str, content: &str, now: f64) {
    d.record_fired(name, &content.into(), now, 0.0);
}

const COOLDOWN: Option<SuppressionReason> = Some(SuppressionReason::Cooldown);
const DUPLICATE: Option<SuppressionReason> = Some(SuppressionReason::ContentDuplicate);

#[test]
fn does_not_suppress_the_first_call_for_a_trigger() {
    let d = dedup();
    assert!(!suppress(
        &d,
        "trigger-a",
        "action-content",
        date_now(),
        60_000.0
    ));
}

#[test]
fn suppresses_same_trigger_within_cooldown_with_reason_cooldown() {
    let d = dedup();
    let now = date_now();
    record(&d, "trigger-a", "content-1", now);
    assert!(suppress(
        &d,
        "trigger-a",
        "content-2",
        now + 30_000.0,
        60_000.0
    ));
    assert_eq!(d.get_suppression_reason(), COOLDOWN);
}

#[test]
fn record_fired_stores_the_hash_of_the_content_it_is_given_not_of_the_last_checked_content() {
    let d = dedup();
    let now = date_now();
    assert!(!suppress(&d, "t", "pre-fire description", now, 0.0));
    record(&d, "t", "post-fire summary", now);

    assert!(suppress(&d, "t", "post-fire summary", now + 1_000.0, 0.0));
    assert_eq!(d.get_suppression_reason(), DUPLICATE);
    assert!(!suppress(
        &d,
        "t",
        "pre-fire description",
        now + 1_000.0,
        0.0
    ));
}

#[test]
fn another_triggers_cleanup_pass_cannot_evict_a_longer_per_trigger_cooldown() {
    let d = dedup();
    let t0 = 1_000_000.0;
    d.record_fired("report", &"report-content".into(), t0, 3_600_000.0);
    d.record_fired("health-check", &"health-content".into(), t0, 300_000.0);

    assert!(!suppress(
        &d,
        "health-check",
        "health-content-2",
        t0 + 300_001.0,
        300_000.0
    ));

    assert!(suppress(
        &d,
        "report",
        "report-content-2",
        t0 + 600_000.0,
        3_600_000.0
    ));
    assert_eq!(d.get_suppression_reason(), COOLDOWN);

    assert!(!suppress(
        &d,
        "report",
        "report-content-3",
        t0 + 3_600_001.0,
        3_600_000.0
    ));
}

#[test]
fn does_not_suppress_same_trigger_after_cooldown_expires() {
    let d = dedup();
    let now = date_now();
    record(&d, "trigger-a", "content-1", now);
    assert!(!suppress(
        &d,
        "trigger-a",
        "content-2",
        now + 61_000.0,
        60_000.0
    ));
}

#[test]
fn does_not_suppress_different_trigger_even_if_within_cooldown_period() {
    let d = dedup();
    let now = date_now();
    record(&d, "trigger-a", "content-1", now);
    assert!(!suppress(
        &d,
        "trigger-b",
        "content-different",
        now + 10_000.0,
        60_000.0
    ));
}

#[test]
fn suppresses_different_trigger_with_same_content_within_global_window() {
    let d = dedup();
    let now = date_now();
    record(&d, "trigger-a", "same-content", now);
    assert!(suppress(
        &d,
        "trigger-b",
        "same-content",
        now + 10_000.0,
        60_000.0
    ));
    assert_eq!(d.get_suppression_reason(), DUPLICATE);
}

#[test]
fn does_not_suppress_different_trigger_with_different_content() {
    let d = dedup();
    let now = date_now();
    record(&d, "trigger-a", "content-1", now);
    assert!(!suppress(
        &d,
        "trigger-b",
        "content-2",
        now + 10_000.0,
        60_000.0
    ));
}

#[test]
fn does_not_suppress_content_after_global_window_expires() {
    let d = dedup();
    let now = date_now();
    record(&d, "trigger-a", "same-content", now);
    assert!(!suppress(
        &d,
        "trigger-b",
        "same-content",
        now + 300_001.0,
        60_000.0
    ));
}

#[test]
fn with_zero_cooldown_only_content_dedup_applies() {
    let d = dedup();
    let now = date_now();
    record(&d, "trigger-a", "content-1", now);
    assert!(!suppress(
        &d,
        "trigger-a",
        "content-different",
        now + 100.0,
        0.0
    ));
    assert!(suppress(&d, "trigger-b", "content-1", now + 100.0, 0.0));
    assert_eq!(d.get_suppression_reason(), DUPLICATE);
}

#[test]
fn with_zero_global_window_only_cooldown_applies() {
    let d = TriggerDeduplicator::new(0.0);
    let now = date_now();
    record(&d, "trigger-a", "content-1", now);
    assert!(!suppress(
        &d,
        "trigger-b",
        "content-1",
        now + 100.0,
        60_000.0
    ));
    assert!(suppress(
        &d,
        "trigger-a",
        "content-2",
        now + 100.0,
        60_000.0
    ));
    assert_eq!(d.get_suppression_reason(), COOLDOWN);
}

#[test]
fn tracks_suppression_stats_correctly() {
    let d = dedup();
    let now = date_now();
    record(&d, "trigger-a", "content-1", now);
    suppress(&d, "trigger-a", "content-different", now + 100.0, 60_000.0);
    suppress(&d, "trigger-b", "content-1", now + 100.0, 60_000.0);

    let stats = d.get_stats();
    assert_eq!(stats.total_suppressed, 2);
    assert_eq!(stats.by_cooldown, 1);
    assert_eq!(stats.by_content_dupe, 1);
}

#[test]
fn does_not_count_non_suppressed_checks_in_stats() {
    let d = dedup();
    suppress(&d, "trigger-a", "content-1", date_now(), 60_000.0);
    assert_eq!(d.get_stats().total_suppressed, 0);
}

#[test]
fn lazy_cleanup_removes_expired_entries_from_both_maps() {
    let d = dedup();
    let now = date_now();
    for i in 0..50 {
        record(&d, &format!("trigger-{i}"), &format!("content-{i}"), now);
    }
    assert!(!suppress(
        &d,
        "trigger-0",
        "content-0",
        now + 400_000.0,
        60_000.0
    ));
}

#[test]
fn handles_100_entries_without_memory_leak_from_cleanup() {
    let d = dedup();
    let now = date_now();
    for i in 0..120 {
        record(
            &d,
            &format!("trigger-{i}"),
            &format!("unique-content-{i}"),
            now + f64::from(i),
        );
    }
    assert!(!suppress(
        &d,
        "trigger-new",
        "new-content",
        now + 400_000.0,
        60_000.0
    ));
    assert_eq!(d.get_stats().total_suppressed, 0);
}

#[test]
fn cooldown_check_runs_before_content_dedup() {
    let d = dedup();
    let now = date_now();
    record(&d, "trigger-a", "same-content", now);
    assert!(suppress(
        &d,
        "trigger-a",
        "same-content",
        now + 100.0,
        60_000.0
    ));
    assert_eq!(d.get_suppression_reason(), COOLDOWN);
}

#[test]
fn get_suppression_reason_returns_null_after_non_suppressed_check() {
    let d = dedup();
    suppress(&d, "trigger-a", "content", date_now(), 60_000.0);
    assert_eq!(d.get_suppression_reason(), None);
}
