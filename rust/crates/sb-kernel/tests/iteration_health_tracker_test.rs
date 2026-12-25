//! `agents/iteration-health-tracker.test.ts`. `getStatusLevel` and `getBackoffMs` are test-only
//! here; its `getTaskDurationMs` case exercises left-out code alone.

use sb_kernel::agents::iteration_health_tracker::*;

fn fail(tracker: &IterationHealthTracker, times: usize) {
    for _ in 0..times {
        tracker.record_failure("openai");
    }
}

#[test]
fn starts_with_ok_status_and_zero_backoff() {
    let tracker = IterationHealthTracker::new();
    assert_eq!(tracker.get_status_level(), StatusLevel::Ok);
    assert_eq!(tracker.get_backoff_ms(), 0.0);
    assert_eq!(tracker.get_consecutive_failures(), 0.0);
    assert_eq!(tracker.get_total_failures(), 0.0);
    assert_eq!(tracker.get_failure_rate(), 0.0);
}

#[test]
fn returns_retry_with_escalating_backoff_on_failures() {
    let tracker = IterationHealthTracker::new();
    let actions: Vec<FailureAction> = (0..5).map(|_| tracker.record_failure("openai")).collect();
    assert_eq!(
        actions.iter().take(4).cloned().collect::<Vec<_>>(),
        [
            FailureAction::Retry { backoff_ms: 0.0 },
            FailureAction::Retry {
                backoff_ms: 10_000.0
            },
            FailureAction::AskUser {
                backoff_ms: 30_000.0
            },
            FailureAction::AskUser {
                backoff_ms: 60_000.0
            },
        ]
    );
    assert_eq!(actions.last().map(FailureAction::kind), Some("abort"));
}

#[test]
fn resets_backoff_and_consecutive_count_on_success() {
    let tracker = IterationHealthTracker::new();
    fail(&tracker, 2);
    assert_eq!(tracker.get_consecutive_failures(), 2.0);
    tracker.record_success();
    assert_eq!(tracker.get_consecutive_failures(), 0.0);
    assert_eq!(tracker.get_backoff_ms(), 0.0);
    assert_eq!(
        tracker.record_failure("openai"),
        FailureAction::Retry { backoff_ms: 0.0 }
    );
    assert_eq!(tracker.get_total_failures(), 3.0);
}

#[test]
fn aborts_when_the_failure_rate_is_exceeded_with_consecutive_failures() {
    let tracker = IterationHealthTracker::new();
    fail(&tracker, 4);
    assert_eq!(tracker.get_consecutive_failures(), 4.0);
    assert_eq!(tracker.record_failure("openai").kind(), "abort");
}

#[test]
fn tracks_status_levels() {
    let tracker = IterationHealthTracker::new();
    assert_eq!(tracker.get_status_level(), StatusLevel::Ok);
    for expected in [
        StatusLevel::Degraded,
        StatusLevel::Degraded,
        StatusLevel::Critical,
    ] {
        fail(&tracker, 1);
        assert_eq!(tracker.get_status_level(), expected);
    }
    tracker.record_success();
    assert_eq!(tracker.get_status_level(), StatusLevel::Ok);
}

#[test]
fn get_failure_rate_returns_the_sliding_window_rate() {
    let tracker = IterationHealthTracker::new();
    tracker.record_failure("a");
    tracker.record_success();
    tracker.record_failure("b");
    tracker.record_success();
    tracker.record_failure("c");
    assert!((tracker.get_failure_rate() - 0.6).abs() < 5e-6);
    for _ in 0..5 {
        tracker.record_success();
    }
    assert!((tracker.get_failure_rate() - 0.3).abs() < 5e-6);
}

#[test]
fn ask_user_triggers_at_3_consecutive_failures() {
    let tracker = IterationHealthTracker::new();
    let kinds: Vec<&str> = (0..3)
        .map(|_| tracker.record_failure("openai").kind())
        .collect();
    assert_eq!(kinds, ["retry", "retry", "ask_user"]);
}

#[test]
fn backoff_caps_at_its_max_value() {
    let tracker = IterationHealthTracker::new();
    fail(&tracker, 3);
    tracker.record_success();
    fail(&tracker, 6);
    assert_eq!(tracker.get_backoff_ms(), 120_000.0);
}
