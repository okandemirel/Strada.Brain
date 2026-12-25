//! `agent-core/control/failure-ledger.verdict.phase1d.test.ts`. The original takes the default
//! task-inactivity ceiling from `config/config.ts`, a later unit; its value stands in here.

mod common;

use std::rc::Rc;

use common::*;
use sb_kernel::agent_core::control::*;

const DEFAULT_TASK_INACTIVITY_TIMEOUT_MS: f64 = 600_000.0;

fn healthy() -> Rc<dyn FailureLedger> {
    ledger_over(FakeHealth::default())
}

fn with_reason(reason: CancelReason) -> VerdictInput {
    VerdictInput {
        task_cancel_reason: Some(reason),
        ..vin()
    }
}

/// The field expression of the orchestrator's `buildPhase1bVerdictInput`.
fn gated_task_cancel_reason(flag: bool, task_reason: Option<CancelReason>) -> Option<CancelReason> {
    if flag { task_reason } else { None }
}

fn opened(task_hard_ms: Option<f64>) -> (FakeClock, Rc<dyn RunClock>) {
    let clock = FakeClock::new(0.0);
    let seed = PolicySeed {
        stream_initial_timeout_ms: 600_000.0,
        stream_stall_timeout_ms: 300_000.0,
        provider_first_response_ms: 90_000.0,
        task_inactivity_ms: DEFAULT_TASK_INACTIVITY_TIMEOUT_MS,
        min_inactivity_over_stream_ratio: 2.0,
        output_token_cap: f64::INFINITY,
        cost_cap_usd: f64::INFINITY,
        task_hard_ms: None,
    };
    let mut policy = resolve_run_budget_policy(RunMode::Background, &seed).policy;
    if let Some(ms) = task_hard_ms {
        policy.task_hard_ms = ms;
    }
    let run = open_run_clock(Rc::new(clock.clone()), &policy);
    (clock, run)
}

#[test]
fn rule_1_a_benign_task_abort_stops_gracefully_and_is_never_a_health_failure() {
    let reason = CancelReason::TaskWinddown;
    assert!(reason.is_benign());
    let v = healthy().verdict(&with_reason(reason.clone()));
    assert_eq!(v, graceful(reason));
}

#[test]
fn rule_1_user_cancel_and_first_success_satisfied_are_also_benign_stops() {
    let ledger = healthy();
    for reason in [
        CancelReason::UserCancel,
        CancelReason::FirstSuccessSatisfied,
    ] {
        assert_eq!(
            ledger.verdict(&with_reason(reason.clone())),
            graceful(reason)
        );
    }
}

#[test]
fn rule_1b_a_non_benign_task_abort_is_an_authoritative_graceful_stop() {
    assert!(!HARD_TASK.is_benign());
    assert_eq!(
        healthy().verdict(&with_reason(HARD_TASK)),
        graceful(HARD_TASK)
    );
}

#[test]
fn rule_1b_short_circuits_ahead_of_the_re_derived_booleans() {
    let v = healthy().verdict(&VerdictInput {
        hard_timeout_blown: false,
        task_inactivity_exceeded: false,
        ..with_reason(HARD_TASK)
    });
    assert_eq!(v, graceful(HARD_TASK));
}

#[test]
fn rule_1b_a_budget_exhausted_task_reason_stops_authoritatively_too() {
    let reason = CancelReason::BudgetExhausted {
        resource: TokenResource::Tokens,
    };
    assert_eq!(
        healthy().verdict(&with_reason(reason.clone())),
        graceful(reason)
    );
}

#[test]
fn rule_1_wins_over_the_health_terminators() {
    let ledger = ledger_over(FakeHealth {
        abort: true,
        consecutive: 5.0,
        ..Default::default()
    });
    let v = ledger.verdict(&with_reason(CancelReason::UserCancel));
    assert_eq!(v, graceful(CancelReason::UserCancel));
}

#[test]
fn a_null_task_cancel_reason_collapses_to_the_1c_surface() {
    assert_eq!(healthy().verdict(&vin()).decision(), "continue");
}

#[test]
fn with_the_field_null_the_stop_comes_from_the_other_rules() {
    let v = healthy().verdict(&VerdictInput {
        hard_timeout_blown: true,
        ..vin()
    });
    assert_eq!(v, graceful(HARD_TASK));
}

#[test]
fn flag_on_and_an_aborted_task_token_feeds_the_typed_reason() {
    let (clock, rc) = opened(Some(1000.0));
    clock.advance(1001.0);
    assert!(rc.task_token().aborted());
    assert_eq!(rc.task_token().reason(), Some(HARD_TASK));
    let fed = gated_task_cancel_reason(true, rc.task_token().reason());
    assert_eq!(fed, Some(HARD_TASK));
    let v = healthy().verdict(&VerdictInput {
        task_cancel_reason: fed,
        ..vin()
    });
    assert_eq!(v, graceful(HARD_TASK));
}

#[test]
fn flag_on_and_a_benign_winddown_token_stops_gracefully() {
    let (_clock, rc) = opened(None);
    rc.dispose();
    assert!(rc.task_token().aborted());
    assert_eq!(rc.task_token().reason(), Some(CancelReason::TaskWinddown));
    let v = healthy().verdict(&VerdictInput {
        task_cancel_reason: gated_task_cancel_reason(true, rc.task_token().reason()),
        ..vin()
    });
    assert_eq!(v, graceful(CancelReason::TaskWinddown));
}

#[test]
fn flag_off_and_the_same_aborted_token_feeds_null() {
    let (clock, rc) = opened(Some(1000.0));
    clock.advance(1001.0);
    assert!(rc.task_token().aborted());
    assert_eq!(rc.task_token().reason(), Some(HARD_TASK));
    let fed = gated_task_cancel_reason(false, rc.task_token().reason());
    assert_eq!(fed, None);
    let v = healthy().verdict(&VerdictInput {
        task_cancel_reason: fed,
        hard_timeout_blown: false,
        ..vin()
    });
    assert_eq!(v.decision(), "continue");
}

#[test]
fn the_gate_truth_table_is_total() {
    let reason = CancelReason::VerdictStop {
        cause: VerdictCause::LoopDetected,
    };
    assert_eq!(
        gated_task_cancel_reason(true, Some(reason.clone())),
        Some(reason.clone())
    );
    assert_eq!(gated_task_cancel_reason(true, None), None);
    assert_eq!(gated_task_cancel_reason(false, Some(reason)), None);
    assert_eq!(gated_task_cancel_reason(false, None), None);
}
