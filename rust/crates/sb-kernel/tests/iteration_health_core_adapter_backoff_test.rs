//! `agent-core/control/iteration-health-core-adapter.backoff.test.ts`. The tracker's
//! `getBackoffMs` is test-only here, as it has no caller in the product.
#![allow(clippy::indexing_slicing)]

use std::rc::Rc;

use sb_kernel::agent_core::control::*;
use sb_kernel::agents::iteration_health_tracker::*;

fn wired() -> (Rc<IterationHealthTracker>, IterationHealthCoreAdapter) {
    let tracker = Rc::new(IterationHealthTracker::new());
    let adapter = IterationHealthCoreAdapter::new(tracker.clone(), "p");
    (tracker, adapter)
}

#[test]
fn backoff_over_the_pre_abort_failures_is_the_applied_schedule() {
    let (_, adapter) = wired();
    let seen: Vec<f64> = (0..4)
        .map(|_| {
            adapter.record_failure();
            adapter.backoff_ms()
        })
        .collect();
    assert_eq!(seen, BACKOFF_SCHEDULE_MS[..4]);
}

#[test]
fn serves_0_backoff_on_the_aborting_failure() {
    let (tracker, adapter) = wired();
    for _ in 0..5 {
        adapter.record_failure();
    }
    assert!(tracker.should_abort());
    assert_eq!(adapter.backoff_ms(), 0.0);
}

#[test]
fn pins_the_delta_the_naive_bind_would_introduce() {
    let (tracker, _) = wired();
    let mut correct = Vec::new();
    let mut naive = Vec::new();
    for _ in 0..4 {
        correct.push(match tracker.record_failure("p") {
            FailureAction::Abort { .. } => 0.0,
            FailureAction::Retry { backoff_ms } | FailureAction::AskUser { backoff_ms } => {
                backoff_ms
            }
        });
        naive.push(tracker.get_backoff_ms());
    }
    assert_eq!(correct, [0.0, 10_000.0, 30_000.0, 60_000.0]);
    assert_eq!(naive, [10_000.0, 30_000.0, 60_000.0, 120_000.0]);
    assert_ne!(naive, correct);
}

#[test]
fn record_success_resets_the_served_backoff_to_0() {
    let (_, adapter) = wired();
    adapter.record_failure();
    adapter.record_failure();
    adapter.record_success();
    adapter.record_failure();
    assert_eq!(adapter.backoff_ms(), 0.0);
}

#[test]
fn backoff_is_0_before_any_failure() {
    let (_, adapter) = wired();
    assert_eq!(adapter.backoff_ms(), 0.0);
}
