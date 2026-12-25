//! `agent-core/control/failure-ledger.incident-regression.test.ts`. The loop action's verdict
//! notice is left out, so what those cases read off it is read off the verdict's decision.
#![allow(clippy::unwrap_used, clippy::indexing_slicing)]

mod common;

use std::cell::Cell;
use std::rc::Rc;

use common::*;
use sb_kernel::agent_core::control::*;
use sb_kernel::agents::iteration_health_tracker::*;

fn inert() -> VerdictInput {
    vin()
}

fn gate() -> VerdictInput {
    VerdictInput {
        last_step_failed: false,
        ..vin()
    }
}

fn wired() -> (
    Rc<IterationHealthTracker>,
    Rc<IterationHealthCoreAdapter>,
    Rc<dyn FailureLedger>,
) {
    let tracker = Rc::new(IterationHealthTracker::new());
    let adapter = Rc::new(IterationHealthCoreAdapter::new(tracker.clone(), "p"));
    let ledger = create_failure_ledger(adapter.clone());
    (tracker, adapter, ledger)
}

#[test]
fn crosses_to_ask_user_at_the_3rd_and_hard_aborts_at_the_5th_consecutive_empty_failure() {
    let (_, _, ledger) = wired();
    let decisions: Vec<&str> = (1..=ABORT_CONSECUTIVE as usize)
        .map(|_| {
            ledger.record_failure("p", false);
            ledger.verdict(&inert()).decision()
        })
        .collect();
    assert_eq!(decisions[ASK_USER_CONSECUTIVE as usize - 1], "ask_user");
    assert_eq!(decisions[ABORT_CONSECUTIVE as usize - 1], "stop");
    assert_eq!(
        decisions,
        ["retry", "retry", "ask_user", "ask_user", "stop"]
    );
}

#[test]
fn applies_the_bounded_backoff_schedule_and_a_loop_awaiting_it_stays_time_bounded() {
    let clock = FakeClock::new(0.0);
    let (_, _, ledger) = wired();
    let pre_abort = ABORT_CONSECUTIVE as usize - 1;
    let backoffs: Vec<f64> = (0..pre_abort)
        .map(|_| {
            ledger.record_failure("p", false);
            let v = ledger.verdict(&inert());
            assert_ne!(v.decision(), "stop");
            let action = map_verdict_to_loop_action(&v, AbortControl::Return);
            if action.backoff_ms > 0.0 {
                let fired = Rc::new(Cell::new(false));
                let seen = fired.clone();
                clock.set_timer(action.backoff_ms, Box::new(move || seen.set(true)));
                clock.advance(action.backoff_ms);
                assert!(fired.get());
            }
            action.backoff_ms
        })
        .collect();
    assert_eq!(backoffs, BACKOFF_SCHEDULE_MS[..pre_abort]);
    assert!(clock.now() <= BACKOFF_SCHEDULE_MS.iter().sum::<f64>());
    assert_eq!(clock.now(), 100_000.0);
}

fn aborting() -> RunVerdict {
    let (_, _, ledger) = wired();
    for _ in 0..ABORT_CONSECUTIVE as usize {
        ledger.record_failure("p", false);
    }
    ledger.verdict(&inert())
}

#[test]
fn a_health_abort_stop_maps_to_return_for_the_background_empty_site() {
    let v = aborting();
    assert_eq!(v.decision(), "stop");
    let action = map_verdict_to_loop_action(&v, AbortControl::Return);
    assert_eq!(action.control.as_str(), "return");
}

#[test]
fn a_health_abort_stop_maps_to_break_for_interactive_and_bg_throw_sites() {
    let v = aborting();
    assert_eq!(v.decision(), "stop");
    let action = map_verdict_to_loop_action(&v, AbortControl::Break);
    assert_eq!(action.control.as_str(), "break");
}

#[test]
fn retry_and_ask_user_always_map_to_continue() {
    let (_, _, ledger) = wired();
    ledger.record_failure("p", false);
    let retry = ledger.verdict(&inert());
    let action = map_verdict_to_loop_action(&retry, AbortControl::Return);
    assert_eq!(action.control.as_str(), "continue");
    ledger.record_failure("p", false);
    ledger.record_failure("p", false);
    let ask = ledger.verdict(&inert());
    let action = map_verdict_to_loop_action(&ask, AbortControl::Return);
    assert_eq!(action.control.as_str(), "continue");
    assert_eq!(ask.decision(), "ask_user");
}

fn ledger_after(sequence: &str) -> (Rc<IterationHealthCoreAdapter>, Rc<dyn FailureLedger>) {
    let (_, adapter, ledger) = wired();
    for r in sequence.chars() {
        if r == 'F' {
            ledger.record_failure("p", false);
        } else {
            ledger.record_success("p", SuccessKind::Real);
        }
    }
    (adapter, ledger)
}

#[test]
fn the_gate_tick_after_a_mixed_run_continues() {
    let (adapter, ledger) = ledger_after("FFSFS");
    assert!(
        adapter.should_ask_user(),
        "premise: the window rate is still >= 40%"
    );
    assert_eq!(ledger.verdict(&gate()).decision(), "continue");
}

#[test]
fn a_gate_tick_after_a_recovery_neither_asks_nor_replays_the_stale_backoff() {
    let (adapter, ledger) = ledger_after("FFFS");
    assert_eq!(adapter.backoff_ms(), 0.0);
    assert_eq!(ledger.verdict(&gate()), RunVerdict::Continue);
}

#[test]
fn the_gate_tick_right_after_a_failure_site_retry_does_not_retry_again() {
    let (_, ledger) = ledger_after("FF");
    let fail_site = ledger.verdict(&inert());
    assert!(
        matches!(fail_site, RunVerdict::Retry { backoff_ms, .. } if backoff_ms == 10_000.0),
        "{fail_site:?}"
    );
    assert_eq!(ledger.verdict(&gate()), RunVerdict::Continue);
}

#[test]
fn the_failure_site_verdict_still_asks_on_the_window_rate() {
    let (_, ledger) = ledger_after("FFSFSF");
    assert_eq!(ledger.verdict(&inert()).decision(), "ask_user");
}
