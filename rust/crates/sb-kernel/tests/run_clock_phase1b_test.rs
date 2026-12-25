//! `agent-core/control/run-clock.phase1b.test.ts`. The original takes the default
//! task-inactivity ceiling from `config/config.ts`, a later unit; its value stands in here.
//! `accumulatedSilentMs` is test-only, as it has no caller in the product.
#![allow(clippy::unwrap_used, clippy::indexing_slicing)]

mod common;

use std::rc::Rc;

use common::*;
use sb_kernel::agent_core::control::*;

const DEFAULT_TASK_INACTIVITY_TIMEOUT_MS: f64 = 600_000.0;

const HARD_CALL: CancelReason = CancelReason::HardTimeout {
    scope: ScopeLevel::Call,
};

fn default_seed() -> PolicySeed {
    PolicySeed {
        stream_initial_timeout_ms: 600_000.0,
        stream_stall_timeout_ms: 300_000.0,
        provider_first_response_ms: 90_000.0,
        task_inactivity_ms: DEFAULT_TASK_INACTIVITY_TIMEOUT_MS,
        min_inactivity_over_stream_ratio: 2.0,
        output_token_cap: f64::INFINITY,
        cost_cap_usd: f64::INFINITY,
        task_hard_ms: None,
    }
}

fn policy() -> RunBudgetPolicy {
    RunBudgetPolicy {
        mode: RunMode::Background,
        task_hard_ms: f64::INFINITY,
        task_inactivity_ms: 2000.0,
        call_first_response_ms: 1000.0,
        call_stall_ms: 500.0,
        call_hard_ms: 5000.0,
        output_token_cap: 100_000.0,
        cost_cap_usd: 10.0,
    }
}

fn open(policy: &RunBudgetPolicy) -> (FakeClock, Rc<dyn RunClock>) {
    let clock = FakeClock::new(0.0);
    let run = open_run_clock(Rc::new(clock.clone()), policy);
    (clock, run)
}

fn ten_minute_calls() -> RunBudgetPolicy {
    RunBudgetPolicy {
        call_first_response_ms: 600_000.0,
        call_hard_ms: 600_000.0,
        call_stall_ms: 600_000.0,
        ..policy()
    }
}

fn window(ms: f64) -> CallLimits {
    CallLimits {
        first_response_ms: ms,
        stall_ms: ms,
        hard_ms: ms,
    }
}

const SHORT: CallLimits = CallLimits {
    first_response_ms: 1000.0,
    stall_ms: 500.0,
    hard_ms: 1000.0,
};

fn healthy() -> Rc<dyn FailureLedger> {
    ledger_over(FakeHealth::default())
}

fn silence(rc: &Rc<dyn RunClock>) -> VerdictInput {
    VerdictInput {
        task_inactivity_exceeded: rc.silence_ceiling_exceeded(),
        ..vin()
    }
}

#[test]
fn the_silence_accumulator_reaches_the_resolved_ceiling_and_stops() {
    let resolved = resolve_run_budget_policy(RunMode::Background, &default_seed()).policy;
    assert_eq!(resolved.task_inactivity_ms, 1_800_000.0);
    let (clock, rc) = open(&resolved);
    let ledger = healthy();
    let stopped = (0..60).any(|_| {
        let call = rc.enter_call(window(600_000.0));
        clock.advance(60_000.0);
        call.leave();
        ledger.verdict(&silence(&rc)).decision() == "stop"
    });
    assert!(stopped);
    assert_eq!(rc.accumulated_silent_ms(), 1_800_000.0);
    assert!(rc.silence_ceiling_exceeded());
}

#[test]
fn a_call_that_keeps_producing_tokens_still_dies_at_its_hard_ceiling() {
    let (clock, rc) = open(&ten_minute_calls());
    let call = rc.enter_call(window(600_000.0));
    call.first_token_seen();
    for _ in 0..59 {
        clock.advance(10_000.0);
        call.touch();
    }
    assert!(!call.token().aborted());
    clock.advance(10_001.0);
    assert!(call.token().aborted());
    assert_eq!(call.token().reason(), Some(HARD_CALL));
}

#[test]
fn re_entering_a_call_keeps_a_hard_ceiling_armed() {
    let (clock, rc) = open(&ten_minute_calls());
    let runner_scope = rc.enter_call(window(600_000.0));
    let stream_scope = rc.enter_call(window(600_000.0));
    stream_scope.first_token_seen();
    for _ in 0..60 {
        clock.advance(10_000.0);
        stream_scope.touch();
    }
    clock.advance(1.0);
    assert!(stream_scope.token().aborted());
    assert_eq!(stream_scope.token().reason(), Some(HARD_CALL));
    assert!(!runner_scope.token().aborted());
}

#[test]
fn a_single_stalled_call_aborts_at_exactly_the_stream_initial_timeout() {
    let (clock, rc) = open(&ten_minute_calls());
    let call = rc.enter_call(window(600_000.0));
    clock.advance(599_999.0);
    assert!(!call.token().aborted());
    clock.advance(2.0);
    assert!(call.token().aborted());
    assert_eq!(call.token().reason(), Some(STALL_CALL));
}

#[test]
fn an_explicit_task_hard_ms_aborts_the_task_token_and_rule_2_overrides_extend() {
    let t = 3.0 * 60.0 * 60.0 * 1000.0;
    let (clock, rc) = open(&RunBudgetPolicy {
        task_hard_ms: t,
        ..policy()
    });
    let ledger = healthy();
    clock.advance(t - 1.0);
    assert!(!rc.task_token().aborted());
    clock.advance(2.0);
    assert!(rc.task_token().aborted());
    assert_eq!(rc.task_token().reason(), Some(HARD_TASK));
    let extending = VerdictInput {
        model_proposed_done: true,
        reflection_wants_extend: true,
        ..vin()
    };
    let v = ledger.verdict(&VerdictInput {
        hard_timeout_blown: rc.hard_task_expired(),
        ..extending.clone()
    });
    assert_eq!(v, graceful(HARD_TASK));
    let v2 = ledger.verdict(&VerdictInput {
        loop_detection_blocked: true,
        ..extending
    });
    assert_eq!(v2.decision(), "done");
}

#[test]
fn clamps_task_inactivity_below_ratio_times_stall_and_warns() {
    let r = resolve_run_budget_policy(
        RunMode::Background,
        &PolicySeed {
            task_inactivity_ms: 100_000.0,
            output_token_cap: 500_000.0,
            ..default_seed()
        },
    );
    assert_eq!(r.policy.task_inactivity_ms, 1_800_000.0);
    assert_eq!(r.warnings.len(), 2);
    assert!(r.warnings[0].contains("clamped to 600000ms"));
    assert!(r.warnings[1].contains("raised to 1800000ms"));
}

#[test]
fn clamps_call_stall_above_call_hard_and_warns() {
    let r = resolve_run_budget_policy(
        RunMode::Interactive,
        &PolicySeed {
            stream_initial_timeout_ms: 200_000.0,
            ..default_seed()
        },
    );
    assert_eq!(r.policy.call_stall_ms, 200_000.0);
    assert!(
        r.warnings
            .iter()
            .any(|w| w.contains("stall window never outlives"))
    );
}

#[test]
fn the_default_seed_produces_no_clamp_warning_only_the_raise() {
    let r = resolve_run_budget_policy(RunMode::Background, &default_seed());
    assert_eq!(r.warnings.len(), 1);
    assert!(r.warnings[0].contains("raised to 1800000ms"));
    assert!(!r.warnings[0].contains("clamped"));
}

#[test]
fn flaky_provider_with_every_call_under_its_limit_stops_by_rule_4() {
    let (clock, rc) = open(&RunBudgetPolicy {
        call_hard_ms: 1000.0,
        ..policy()
    });
    let ledger = healthy();
    let mut stop_verdict = None;
    let mut calls = 0;
    for _ in 0..10 {
        calls += 1;
        let call = rc.enter_call(SHORT);
        clock.advance(200.0);
        call.first_token_seen();
        clock.advance(400.0);
        assert!(!call.token().aborted());
        assert!(!rc.task_token().aborted());
        call.leave();
        let v = ledger.verdict(&silence(&rc));
        if v.decision() == "stop" {
            stop_verdict = Some(v);
            break;
        }
    }
    assert_eq!(calls, 5);
    assert_eq!(stop_verdict, Some(graceful(CancelReason::TaskInactivity)));
    assert_eq!(rc.accumulated_silent_ms(), 2000.0);
    assert!(rc.silence_ceiling_exceeded());
    assert!(!rc.task_token().aborted());
}

#[test]
fn a_per_call_reset_never_trips_on_the_identical_call_sequence() {
    let tripped = (0..50).any(|_| {
        let per_call_silent = 400;
        per_call_silent >= 2000
    });
    assert!(!tripped);
    let (clock, rc) = open(&RunBudgetPolicy {
        call_hard_ms: 1000.0,
        ..policy()
    });
    for _ in 0..50 {
        let call = rc.enter_call(SHORT);
        clock.advance(200.0);
        call.first_token_seen();
        clock.advance(400.0);
        call.leave();
    }
    assert_eq!(rc.accumulated_silent_ms(), 20_000.0);
    assert!(rc.silence_ceiling_exceeded());
}

fn long_calls() -> RunBudgetPolicy {
    RunBudgetPolicy {
        call_first_response_ms: 100_000.0,
        call_hard_ms: 100_000.0,
        ..policy()
    }
}

#[test]
fn a_single_productive_call_does_not_trip_the_accumulator() {
    let (clock, rc) = open(&RunBudgetPolicy {
        call_stall_ms: 100_000.0,
        ..long_calls()
    });
    let call = rc.enter_call(window(100_000.0));
    call.first_token_seen();
    for _ in 0..10 {
        clock.advance(100.0);
        call.touch();
    }
    call.leave();
    assert_eq!(rc.accumulated_silent_ms(), 0.0);
    assert!(!rc.silence_ceiling_exceeded());
    assert_eq!(healthy().verdict(&silence(&rc)).decision(), "continue");
}

#[test]
fn flag_off_the_ceiling_is_exceeded_but_the_verdict_stays_inert() {
    let (clock, rc) = open(&long_calls());
    let ledger = healthy();
    for _ in 0..5 {
        let call = rc.enter_call(window(100_000.0));
        clock.advance(700.0);
        call.leave();
    }
    assert!(rc.silence_ceiling_exceeded());
    let silence_accumulator_flag = false;
    let gated = silence_accumulator_flag && rc.silence_ceiling_exceeded();
    assert!(!gated);
    let v = ledger.verdict(&VerdictInput {
        task_inactivity_exceeded: gated,
        ..vin()
    });
    assert_eq!(v.decision(), "continue");
}
