//! `daemon/triggers/trigger-utils.test.ts`, case by case.

#![allow(clippy::unwrap_used)]

use sb_daemon::croner::Cron;
use sb_daemon::daemon::triggers::trigger_utils::{
    CATCH_UP_WINDOW_MS, floor_to_minute, is_occurrence_due,
};

fn at(iso: &str) -> f64 {
    let ms = sb_js::date::parse(iso);
    assert!(ms.is_finite(), "{iso}");
    ms
}

fn minute(ms: f64) -> f64 {
    (ms / 60_000.0).floor()
}

#[test]
fn floor_to_minute_floors_a_date_at_the_start_of_a_minute_to_that_minute() {
    let date = at("2026-03-09T09:00:00.000Z");
    assert_eq!(floor_to_minute(date), minute(date));
}

#[test]
fn floor_to_minute_floors_a_date_mid_minute_to_the_start_of_that_minute() {
    let start = at("2026-03-09T09:00:00.000Z");
    assert_eq!(
        floor_to_minute(at("2026-03-09T09:00:30.000Z")),
        minute(start)
    );
}

#[test]
fn floor_to_minute_floors_a_date_at_59_999_seconds_to_the_same_minute() {
    let start = at("2026-03-09T09:00:00.000Z");
    assert_eq!(
        floor_to_minute(at("2026-03-09T09:00:59.999Z")),
        minute(start)
    );
}

#[test]
fn floor_to_minute_different_minutes_produce_different_floor_values() {
    assert_ne!(
        floor_to_minute(at("2026-03-09T09:00:30.000Z")),
        floor_to_minute(at("2026-03-09T09:01:00.000Z"))
    );
}

#[test]
fn floor_to_minute_same_minute_at_different_seconds_produce_the_same_floor_value() {
    assert_eq!(
        floor_to_minute(at("2026-03-09T09:05:01.000Z")),
        floor_to_minute(at("2026-03-09T09:05:59.000Z"))
    );
}

#[test]
fn floor_to_minute_returns_a_number_suitable_for_map_key_comparison() {
    let result = floor_to_minute(at("2026-03-09T09:00:00.000Z"));
    assert!(result.is_finite());
    assert_eq!(result.fract(), 0.0);
}

#[test]
fn floor_to_minute_handles_epoch_zero() {
    assert_eq!(floor_to_minute(0.0), 0.0);
}

#[test]
fn floor_to_minute_handles_dates_with_millisecond_precision() {
    assert_eq!(
        floor_to_minute(at("2026-03-09T09:00:00.001Z")),
        floor_to_minute(at("2026-03-09T09:00:00.999Z"))
    );
}

#[test]
fn floor_to_minute_consecutive_minutes_differ_by_exactly_1() {
    let a = floor_to_minute(at("2026-03-09T09:00:00.000Z"));
    let b = floor_to_minute(at("2026-03-09T09:01:00.000Z"));
    assert_eq!(b - a, 1.0);
}

fn daily9() -> Cron {
    Cron::new("0 9 * * *", Some("UTC")).unwrap()
}

fn due(cron: &Cron, last: &str, now: &str, window: f64) -> bool {
    is_occurrence_due(cron, at(last), at(now), window).unwrap()
}

#[test]
fn is_occurrence_due_finds_an_occurrence_between_two_looks_whatever_second_the_ticks_land_on() {
    let cron = daily9();
    let window = CATCH_UP_WINDOW_MS;
    assert!(!due(
        &cron,
        "2026-03-09T08:58:17Z",
        "2026-03-09T08:59:17Z",
        window
    ));
    assert!(due(
        &cron,
        "2026-03-09T08:59:17Z",
        "2026-03-09T09:00:17Z",
        window
    ));
    assert!(!due(
        &cron,
        "2026-03-09T09:00:17Z",
        "2026-03-09T09:01:17Z",
        window
    ));
}

#[test]
fn is_occurrence_due_treats_the_previous_look_as_exclusive_so_one_occurrence_is_due_exactly_once() {
    let cron = daily9();
    assert!(!due(
        &cron,
        "2026-03-09T09:00:00.400Z",
        "2026-03-09T09:00:30Z",
        CATCH_UP_WINDOW_MS
    ));
}

#[test]
fn is_occurrence_due_looks_back_no_further_than_the_window() {
    let cron = daily9();
    let window = 6.0 * 60.0 * 60_000.0;
    let last = "2026-03-01T00:00:00Z";
    assert!(due(&cron, last, "2026-03-09T12:00:00Z", window));
    assert!(!due(&cron, last, "2026-03-09T16:00:00Z", window));
}
