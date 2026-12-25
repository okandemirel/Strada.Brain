//! `agent-core/control/iteration-health-core-adapter.equivalence.test.ts`. The ledger's `health`
//! is left out; the last case reads the same counters off the tracker under the adapter.

mod common;

use std::rc::Rc;

use common::{close, vin};
use sb_kernel::agent_core::control::*;
use sb_kernel::agents::iteration_health_tracker::*;

fn wired() -> (Rc<IterationHealthTracker>, Rc<dyn FailureLedger>) {
    let tracker = Rc::new(IterationHealthTracker::new());
    let adapter = IterationHealthCoreAdapter::new(tracker.clone(), "p");
    (tracker, create_failure_ledger(Rc::new(adapter)))
}

fn classify_verdict(v: &RunVerdict) -> &'static str {
    match v.decision() {
        "stop" => "abort",
        d @ ("ask_user" | "retry") => d,
        d => panic!("unexpected verdict for a failure step: {d}"),
    }
}

fn verdict_backoff(v: &RunVerdict) -> f64 {
    match v {
        RunVerdict::Retry { backoff_ms, .. } | RunVerdict::AskUser { backoff_ms, .. } => {
            *backoff_ms
        }
        _ => 0.0,
    }
}

#[test]
fn same_action_class_and_backoff_at_each_step_of_a_mixed_sequence() {
    let off = IterationHealthTracker::new();
    let (_, ledger) = wired();
    for step in "FFFSFFFFF".chars() {
        if step == 'S' {
            off.record_success();
            ledger.record_success("p", SuccessKind::Real);
            continue;
        }
        let off_action = off.record_failure("p");
        ledger.record_failure("p", false);
        let on = ledger.verdict(&vin());
        assert_eq!(classify_verdict(&on), off_action.kind());
        let off_backoff = match off_action {
            FailureAction::Abort { .. } => 0.0,
            FailureAction::Retry { backoff_ms } | FailureAction::AskUser { backoff_ms } => {
                backoff_ms
            }
        };
        assert_eq!(verdict_backoff(&on), off_backoff);
    }
}

#[test]
fn crosses_to_ask_user_at_the_3rd_consecutive_failure_in_both_arms() {
    let off = IterationHealthTracker::new();
    let (_, ledger) = wired();
    let mut off_classes = Vec::new();
    let mut on_classes = Vec::new();
    for _ in 0..3 {
        off_classes.push(off.record_failure("p").kind());
        ledger.record_failure("p", false);
        on_classes.push(classify_verdict(&ledger.verdict(&vin())));
    }
    assert_eq!(off_classes, ["retry", "retry", "ask_user"]);
    assert_eq!(on_classes, off_classes);
}

#[test]
fn all_throw_all_fail_both_abort_at_the_5th() {
    let (_, ledger) = wired();
    let aborted_at = (1..=5).find(|_| {
        ledger.record_failure("p", false);
        ledger.verdict(&vin()).decision() == "stop"
    });
    assert_eq!(aborted_at, Some(5));
}

#[test]
fn mixed_3_successes_then_5_fails_the_ledger_asks_and_does_not_abort() {
    let (tracker, ledger) = wired();
    for _ in 0..3 {
        ledger.record_success("p", SuccessKind::Real);
    }
    let mut last = "continue";
    for _ in 0..5 {
        ledger.record_failure("p", false);
        last = ledger.verdict(&vin()).decision();
    }
    close(tracker.get_failure_rate(), 5.0 / 8.0);
    assert_eq!(tracker.get_consecutive_failures(), 5.0);
    assert_ne!(last, "stop");
    assert_eq!(last, "ask_user");
}
