//! `agent-core/control/control-plane.test.ts`. Its `CancelReason` and `CancelToken` cases are
//! `sb-rt`'s `cancel_token_test`.
#![allow(clippy::unwrap_used)]

mod common;

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use common::*;
use sb_kernel::agent_core::control::*;
use sb_kernel::agent_core::runner::v2_agent_runner::ControlPlane;

fn seed() -> PolicySeed {
    PolicySeed {
        stream_initial_timeout_ms: 600_000.0,
        stream_stall_timeout_ms: 300_000.0,
        provider_first_response_ms: 90_000.0,
        task_inactivity_ms: 600_000.0,
        min_inactivity_over_stream_ratio: 2.0,
        output_token_cap: 100_000.0,
        cost_cap_usd: 10.0,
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

fn limits(first_response_ms: f64, stall_ms: f64, hard_ms: f64) -> CallLimits {
    CallLimits {
        first_response_ms,
        stall_ms,
        hard_ms,
    }
}

fn long() -> CallLimits {
    limits(100_000.0, 100_000.0, 100_000.0)
}

fn spend(output_tokens: f64, cost_usd: f64) -> TokenUsage {
    TokenUsage {
        input_tokens: 0.0,
        output_tokens,
        cost_usd: Some(cost_usd),
    }
}

// ── FakeClock ───────────────────────────────────────────────────────────────

fn record(order: &Seen, name: &'static str) -> Box<dyn FnOnce()> {
    let order = order.clone();
    Box::new(move || order.borrow_mut().push(name.to_owned()))
}

#[test]
fn fires_timers_in_chronological_order_on_advance() {
    let c = FakeClock::new(0.0);
    let order = Seen::default();
    c.set_timer(300.0, record(&order, "b"));
    c.set_timer(100.0, record(&order, "a"));
    c.advance(500.0);
    assert_eq!(*order.borrow(), ["a", "b"]);
    assert_eq!(c.now(), 500.0);
}

#[test]
fn clear_timer_cancels_a_pending_timer() {
    let c = FakeClock::new(0.0);
    let order = Seen::default();
    let h = c.set_timer(100.0, record(&order, "cb"));
    c.clear_timer(h);
    c.advance(200.0);
    assert!(order.borrow().is_empty());
}

#[test]
fn fires_timers_scheduled_by_a_callback_within_the_same_window() {
    let c = FakeClock::new(0.0);
    let hits: Rc<RefCell<Vec<f64>>> = Rc::default();
    let (inner, seen) = (c.clone(), hits.clone());
    c.set_timer(
        100.0,
        Box::new(move || {
            seen.borrow_mut().push(inner.now());
            let (clock, seen) = (inner.clone(), seen.clone());
            inner.set_timer(50.0, Box::new(move || seen.borrow_mut().push(clock.now())));
        }),
    );
    c.advance(200.0);
    assert_eq!(*hits.borrow(), [100.0, 150.0]);
}

// ── Budget ──────────────────────────────────────────────────────────────────

#[test]
fn debits_output_and_cost_input_is_tracked_but_never_gates() {
    let b = create_budget(1000.0, 5.0, None);
    b.debit(TokenUsage {
        input_tokens: 10_000.0,
        output_tokens: 200.0,
        cost_usd: Some(1.0),
    });
    assert_eq!(b.remaining_output_tokens(), 800.0);
    assert_eq!(b.remaining_cost_usd(), 4.0);
    assert_eq!(b.input_tokens_seen(), 10_000.0);
}

#[test]
fn carve_child_returns_a_deterministic_fractional_slice() {
    let b = create_budget(1000.0, 10.0, None);
    let quarter = b.carve_child(1.0, 4.0);
    assert_eq!((quarter.output_tokens, quarter.cost_usd), (250.0, 2.5));
    let none = b.carve_child(0.0, 0.0);
    assert_eq!((none.output_tokens, none.cost_usd), (0.0, 0.0));
}

#[test]
fn raise_output_cap_adds_only_the_delta_to_the_live_remaining() {
    let b = create_budget(1000.0, 5.0, None);
    b.debit(spend(800.0, 0.0));
    assert!(b.raise_output_cap(3000.0));
    assert_eq!(b.remaining_output_tokens(), 2200.0);
    assert!(b.raise_output_cap(4000.0));
    assert_eq!(b.remaining_output_tokens(), 3200.0);
}

#[test]
fn raise_output_cap_is_raise_only_a_lower_or_equal_cap_is_ignored() {
    let b = create_budget(1000.0, 5.0, None);
    b.debit(spend(900.0, 0.0));
    assert!(!b.raise_output_cap(1000.0));
    assert!(!b.raise_output_cap(500.0));
    assert_eq!(b.remaining_output_tokens(), 100.0);
    assert!(b.raise_output_cap(f64::INFINITY));
    assert_eq!(b.remaining_output_tokens(), f64::INFINITY);
}

#[test]
fn a_childs_debits_propagate_up_to_its_parent() {
    let parent = create_budget(1000.0, 1.0, None);
    let child = create_budget(500.0, 0.5, Some(parent.clone()));
    child.debit(TokenUsage {
        input_tokens: 10.0,
        output_tokens: 100.0,
        cost_usd: Some(0.25),
    });
    assert_eq!(child.remaining_cost_usd(), 0.25);
    assert_eq!(parent.remaining_cost_usd(), 0.75);
    assert_eq!(parent.remaining_output_tokens(), 900.0);
}

// ── ControlPlane.openRun for a delegated child ──────────────────────────────

fn plane() -> Rc<dyn ControlPlane> {
    create_control_plane(ControlPlaneDeps {
        clock: Rc::new(FakeClock::new(0.0)),
        seed: PolicySeed {
            cost_cap_usd: 1.0,
            ..seed()
        },
        create_health_core: Box::new(|| Rc::new(FakeHealth::default())),
        learning: None,
        ring_capacity: None,
    })
}

fn child_of(parent: &Rc<dyn Budget>) -> Option<ChildBudget> {
    Some(ChildBudget {
        slice: parent.carve_child(1.0, 2.0),
        parent: parent.clone(),
    })
}

#[test]
fn gates_on_its_slice_not_the_whole_headroom_and_debits_its_spend_to_the_parent() {
    let parent = create_budget(f64::INFINITY, 1.0, None);
    let budget = plane()
        .open_run(RunMode::Delegate, None, child_of(&parent))
        .budget;
    assert_eq!(budget.remaining_cost_usd(), 0.5);
    budget.debit(spend(10.0, 0.6));
    assert!(budget.remaining_cost_usd() <= 0.0);
    close(parent.remaining_cost_usd(), 0.4);
}

#[test]
fn two_concurrent_children_against_one_dollar_of_headroom_spend_about_one_dollar() {
    let parent = create_budget(f64::INFINITY, 1.0, None);
    let cp = plane();
    let children: Vec<Rc<dyn Budget>> = (0..2)
        .map(|_| {
            cp.open_run(RunMode::Delegate, None, child_of(&parent))
                .budget
        })
        .collect();
    let mut spent = 0.0;
    for child in &children {
        while child.remaining_cost_usd() > 0.0 {
            child.debit(spend(10.0, 0.6));
            spent += 0.6;
        }
    }
    assert!(spent <= 1.0 + 2.0 * 0.6);
    close(spent, 1.2);
    close(parent.remaining_cost_usd(), 1.0 - spent);
}

struct ParentView;

impl RunClockView for ParentView {
    fn now(&self) -> f64 {
        0.0
    }
    fn remaining_task_ms(&self) -> f64 {
        30_000.0
    }
}

#[test]
fn never_outlives_its_parents_task_ceiling() {
    let run = plane().open_run(RunMode::Delegate, Some(Rc::new(ParentView)), None);
    assert_eq!(run.clock.remaining_task_ms(), 30_000.0);
}

#[test]
fn a_top_level_run_is_still_seeded_from_the_policy_alone() {
    let run = plane().open_run(RunMode::Background, None, None);
    assert_eq!(run.budget.remaining_cost_usd(), 1.0);
    assert_eq!(run.clock.remaining_task_ms(), f64::INFINITY);
}

// ── createChildBudgetPool ───────────────────────────────────────────────────

#[test]
fn children_open_at_once_never_hold_more_than_the_parent_has() {
    let parent = create_budget(f64::INFINITY, 1.0, None);
    let pool = create_child_budget_pool(parent, 3.0);
    let slices: Vec<f64> = (0..3)
        .map(|_| pool.open().child_budget.slice.cost_usd)
        .collect();
    for slice in &slices {
        close(*slice, 1.0 / 3.0);
    }
    assert!(slices.iter().sum::<f64>() <= 1.0 + 1e-9);
}

#[test]
fn carve_child_alone_would_promise_a_running_siblings_money_twice_the_pool_does_not() {
    let parent = create_budget(f64::INFINITY, 1.0, None);
    let pool = create_child_budget_pool(parent.clone(), 2.0);
    let first = pool.open();
    let second = pool.open();
    first.child_budget.parent.debit(spend(0.0, 0.5));
    first.close();
    close(parent.carve_child(1.0, 2.0).cost_usd, 0.25);
    assert_eq!(pool.open().child_budget.slice.cost_usd, 0.0);
    second.close();
}

#[test]
fn a_closed_childs_unspent_remainder_returns_to_the_pool_its_spend_stays_debited() {
    let parent = create_budget(f64::INFINITY, 1.0, None);
    let pool = create_child_budget_pool(parent.clone(), 2.0);
    let first = pool.open();
    first.child_budget.parent.debit(spend(0.0, 0.1));
    first.close();
    close(parent.remaining_cost_usd(), 0.9);
    close(pool.open().child_budget.slice.cost_usd, 0.45);
}

#[test]
fn an_unbounded_parent_hands_out_unbounded_slices() {
    let pool = create_child_budget_pool(create_budget(f64::INFINITY, f64::INFINITY, None), 4.0);
    let slice = pool.open().child_budget.slice;
    assert_eq!(slice.cost_usd, f64::INFINITY);
    assert_eq!(slice.output_tokens, f64::INFINITY);
}

// ── resolveRunBudgetPolicy ──────────────────────────────────────────────────

#[test]
fn maps_seed_to_policy_the_silence_ceiling_is_raised_and_says_so() {
    let r = resolve_run_budget_policy(RunMode::Interactive, &seed());
    assert_eq!(r.policy.call_stall_ms, 300_000.0);
    assert_eq!(r.policy.call_first_response_ms, 90_000.0);
    assert_eq!(r.policy.task_inactivity_ms, 1_800_000.0);
    assert_eq!(r.warnings.len(), 1);
    assert!(r.warnings[0].contains("slow-but-answering"));
    let above = PolicySeed {
        task_inactivity_ms: 2_000_000.0,
        ..seed()
    };
    assert!(
        resolve_run_budget_policy(RunMode::Interactive, &above)
            .warnings
            .is_empty()
    );
}

#[test]
fn raises_task_inactivity_to_three_times_the_first_response_allowance() {
    let r = resolve_run_budget_policy(RunMode::SupervisorNode, &seed());
    assert_eq!(r.policy.call_hard_ms, 600_000.0);
    assert_eq!(r.policy.task_inactivity_ms, 1_800_000.0);
    assert_eq!(r.warnings.len(), 1);
    assert!(r.warnings[0].contains("slow-but-answering"));
    let short = PolicySeed {
        stream_initial_timeout_ms: 100_000.0,
        stream_stall_timeout_ms: 50_000.0,
        ..seed()
    };
    assert_eq!(
        resolve_run_budget_policy(RunMode::Background, &short)
            .policy
            .task_inactivity_ms,
        600_000.0
    );
}

#[test]
fn clamps_task_inactivity_below_twice_call_stall_and_warns() {
    let low = PolicySeed {
        task_inactivity_ms: 100_000.0,
        ..seed()
    };
    let r = resolve_run_budget_policy(RunMode::Background, &low);
    assert_eq!(r.policy.task_inactivity_ms, 1_800_000.0);
    assert_eq!(r.warnings.len(), 2);
    assert!(r.warnings[0].contains("clamped"));
    assert!(r.warnings[1].contains("slow-but-answering"));
}

// ── RunClock ────────────────────────────────────────────────────────────────

#[test]
fn carves_call_hard_limit_subtractively_from_task_remaining() {
    let (clock, rc) = open(&RunBudgetPolicy {
        task_hard_ms: 3000.0,
        ..policy()
    });
    let _call = rc.enter_call(limits(10_000.0, 10_000.0, 5000.0));
    clock.advance(2999.0);
    assert!(!rc.task_token().aborted());
    clock.advance(2.0);
    assert!(rc.task_token().aborted());
    assert_eq!(rc.task_token().reason(), Some(HARD_TASK));
}

#[test]
fn call_first_response_timer_fires_provider_stall_when_no_token_arrives() {
    let (clock, rc) = open(&policy());
    let call = rc.enter_call(limits(1000.0, 500.0, 5000.0));
    clock.advance(1001.0);
    assert!(call.token().aborted());
    assert_eq!(call.token().reason(), Some(STALL_CALL));
}

#[test]
fn first_token_seen_flips_to_the_shorter_stall_window_touch_re_arms_it() {
    let (clock, rc) = open(&policy());
    let call = rc.enter_call(limits(1000.0, 500.0, 5000.0));
    clock.advance(200.0);
    call.first_token_seen();
    clock.advance(400.0);
    call.touch();
    clock.advance(400.0);
    assert!(!call.token().aborted());
    clock.advance(200.0);
    assert!(call.token().aborted());
    assert_eq!(call.token().reason(), Some(STALL_CALL));
}

fn silent_policy() -> RunBudgetPolicy {
    RunBudgetPolicy {
        call_first_response_ms: 100_000.0,
        call_hard_ms: 100_000.0,
        ..policy()
    }
}

#[test]
fn silence_accumulator_sums_silent_ms_across_fresh_calls() {
    let (clock, rc) = open(&silent_policy());
    for _ in 0..2 {
        let call = rc.enter_call(long());
        clock.advance(800.0);
        call.leave();
    }
    assert_eq!(rc.accumulated_silent_ms(), 1600.0);
    assert!(!rc.silence_ceiling_exceeded());
    let call = rc.enter_call(long());
    clock.advance(800.0);
    call.leave();
    assert_eq!(rc.accumulated_silent_ms(), 2400.0);
    assert!(rc.silence_ceiling_exceeded());
}

#[test]
fn a_left_call_scope_is_unlinked_from_the_task_token() {
    let (clock, rc) = open(&RunBudgetPolicy {
        call_stall_ms: 100_000.0,
        ..silent_policy()
    });
    let scopes: Vec<_> = (0..50)
        .map(|_| {
            let call = rc.enter_call(long());
            clock.advance(10.0);
            call.leave();
            call
        })
        .collect();
    let stalled = rc.enter_call(limits(100.0, 100.0, 100_000.0));
    clock.advance(101.0);
    assert_eq!(stalled.token().reason(), Some(STALL_CALL));
    stalled.leave();
    assert_eq!(stalled.token().reason(), Some(STALL_CALL));
    // A scope still linked to the task token would take its cancel.
    rc.task_token().cancel(CancelReason::UserCancel);
    for s in &scopes {
        assert_eq!(s.token().reason(), None);
    }
}

#[test]
fn a_productive_call_contributes_no_silent_ms() {
    let (clock, rc) = open(&RunBudgetPolicy {
        call_stall_ms: 100_000.0,
        ..silent_policy()
    });
    let call = rc.enter_call(long());
    call.first_token_seen();
    for _ in 0..10 {
        clock.advance(100.0);
        call.touch();
    }
    call.leave();
    assert_eq!(rc.accumulated_silent_ms(), 0.0);
}

#[test]
fn task_hard_timer_aborts_the_task_token_dispose_winds_down_cleanly() {
    let (clock, rc) = open(&RunBudgetPolicy {
        task_hard_ms: 5000.0,
        ..policy()
    });
    clock.advance(5001.0);
    assert!(rc.task_token().aborted());
    assert_eq!(rc.task_token().reason(), Some(HARD_TASK));

    let (_, rc2) = open(&policy());
    rc2.dispose();
    assert!(rc2.task_token().aborted());
    assert!(rc2.task_token().is_benign());
}

// ── FailureLedger verdict precedence ────────────────────────────────────────

fn healthy() -> Rc<dyn FailureLedger> {
    ledger_over(FakeHealth::default())
}

fn proposing_done() -> VerdictInput {
    VerdictInput {
        model_proposed_done: true,
        reflection_wants_extend: true,
        ..vin()
    }
}

#[test]
fn rule_1_benign_cancel_stops_gracefully() {
    let v = healthy().verdict(&VerdictInput {
        task_cancel_reason: Some(CancelReason::UserCancel),
        ..vin()
    });
    assert_eq!(v, graceful(CancelReason::UserCancel));
}

#[test]
fn rule_2_hard_timeout_stops_and_overrides_a_model_proposed_done_extend() {
    let v = healthy().verdict(&VerdictInput {
        hard_timeout_blown: true,
        ..proposing_done()
    });
    assert_eq!(v, graceful(HARD_TASK));
}

#[test]
fn rule_3_resource_exhausted_stops_gracefully() {
    let v = healthy().verdict(&VerdictInput {
        resource_exhausted: Some(TokenResource::Tokens),
        ..vin()
    });
    assert_eq!(
        v,
        graceful(CancelReason::BudgetExhausted {
            resource: TokenResource::Tokens
        })
    );
}

#[test]
fn rule_4_task_inactivity_ceiling_stops_gracefully() {
    let v = healthy().verdict(&VerdictInput {
        task_inactivity_exceeded: true,
        ..vin()
    });
    assert_eq!(v, graceful(CancelReason::TaskInactivity));
}

#[test]
fn rule_5_health_abort_stops_hard() {
    let v = ledger_over(FakeHealth {
        abort: true,
        ..Default::default()
    })
    .verdict(&vin());
    assert_eq!(
        v,
        RunVerdict::Stop {
            reason: CancelReason::VerdictStop {
                cause: VerdictCause::Health
            },
            finalize: Finalize::Hard,
        }
    );
}

#[test]
fn rule_7_health_ask_user_or_retry() {
    let ask = ledger_over(FakeHealth {
        ask: true,
        ..Default::default()
    });
    assert_eq!(ask.verdict(&vin()).decision(), "ask_user");
    let retry = ledger_over(FakeHealth {
        consecutive: 2.0,
        ..Default::default()
    });
    assert_eq!(retry.verdict(&vin()).decision(), "retry");
}

#[test]
fn rule_8_loop_detection_blocked_honors_done() {
    let v = healthy().verdict(&VerdictInput {
        loop_detection_blocked: true,
        ..proposing_done()
    });
    assert_eq!(v, RunVerdict::Done);
}

#[test]
fn rule_8_override_may_extend_a_healthy_in_budget_run() {
    assert_eq!(healthy().verdict(&proposing_done()).decision(), "continue");
    let v = healthy().verdict(&VerdictInput {
        reflection_wants_extend: false,
        ..proposing_done()
    });
    assert_eq!(v, RunVerdict::Done);
}

#[test]
fn rule_9_default_continues() {
    assert_eq!(healthy().verdict(&vin()).decision(), "continue");
}

#[test]
fn benign_record_failure_never_poisons_health_a_probe_success_resets_nothing() {
    let core = Rc::new(FakeHealth::default());
    let l = create_failure_ledger(core.clone());
    l.record_failure("opencode", true);
    assert_eq!(core.failures.get(), 0);
    l.record_failure("opencode", false);
    assert_eq!(core.failures.get(), 1);
    l.record_success("opencode", SuccessKind::Probe);
    assert_eq!(core.successes.get(), 0);
    l.record_success("opencode", SuccessKind::Real);
    assert_eq!(core.successes.get(), 1);
}

// ── Named-incident regressions ──────────────────────────────────────────────

#[test]
fn the_3h27m_runaway_cannot_recur() {
    let l = healthy();
    let v1 = l.verdict(&VerdictInput {
        hard_timeout_blown: true,
        ..proposing_done()
    });
    assert_eq!(v1.decision(), "stop");
    let v2 = l.verdict(&VerdictInput {
        loop_detection_blocked: true,
        ..proposing_done()
    });
    assert_eq!(v2.decision(), "done");
}

#[test]
fn the_70min_stall_livelock_cannot_recur() {
    let (clock, rc) = open(&silent_policy());
    let l = healthy();
    let stopped = Cell::new(false);
    for _ in 0..5 {
        if stopped.get() {
            break;
        }
        let call = rc.enter_call(long());
        clock.advance(700.0);
        call.leave();
        let v = l.verdict(&VerdictInput {
            task_inactivity_exceeded: rc.silence_ceiling_exceeded(),
            ..vin()
        });
        stopped.set(v.decision() == "stop");
    }
    assert!(stopped.get());
    assert!(rc.accumulated_silent_ms() >= 2000.0);
}

// ── review hardening (P-A) ──────────────────────────────────────────────────

#[test]
fn a_non_benign_task_token_abort_is_authoritative_even_if_the_mirror_boolean_lags() {
    let v = healthy().verdict(&VerdictInput {
        task_cancel_reason: Some(HARD_TASK),
        hard_timeout_blown: false,
        ..vin()
    });
    assert_eq!(v, graceful(HARD_TASK));
}

#[test]
fn a_stale_single_failure_does_not_preempt_a_model_proposed_done() {
    let one = || {
        ledger_over(FakeHealth {
            consecutive: 1.0,
            ..Default::default()
        })
    };
    let honored = one().verdict(&VerdictInput {
        reflection_wants_extend: false,
        ..proposing_done()
    });
    assert_eq!(honored, RunVerdict::Done);
    assert_eq!(one().verdict(&vin()).decision(), "retry");
}

#[test]
fn policy_clamps_call_stall_ms_above_call_hard_ms_and_warns() {
    let r = resolve_run_budget_policy(
        RunMode::Background,
        &PolicySeed {
            stream_initial_timeout_ms: 100_000.0,
            task_inactivity_ms: 10_000_000.0,
            output_token_cap: 1000.0,
            cost_cap_usd: 1.0,
            ..seed()
        },
    );
    assert_eq!(r.policy.call_stall_ms, 100_000.0);
    assert!(r.warnings.iter().any(|w| w.contains("clamped")));
}

#[test]
fn a_non_finite_call_window_arms_no_timer() {
    let (clock, rc) = open(&RunBudgetPolicy {
        task_hard_ms: f64::INFINITY,
        ..policy()
    });
    let _call = rc.enter_call(limits(f64::INFINITY, f64::INFINITY, f64::INFINITY));
    assert_eq!(clock.pending_timers(), 0);
    clock.advance(10_000_000.0);
    assert!(!rc.task_token().aborted());
}

#[test]
fn entering_a_fresh_call_flushes_an_abandoned_prior_calls_silent_contribution() {
    let (clock, rc) = open(&silent_policy());
    let _abandoned = rc.enter_call(long());
    clock.advance(500.0);
    let _next = rc.enter_call(long());
    assert_eq!(rc.accumulated_silent_ms(), 500.0);
}
