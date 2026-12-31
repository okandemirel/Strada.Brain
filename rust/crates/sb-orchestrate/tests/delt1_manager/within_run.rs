//! A timed-out delegation and its lease, a budget that expires at the lease, and a delegation
//! inside its calling run.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use sb_contracts::agent_core::control::budget::{Budget, BudgetSlice, TokenUsage};
use sb_contracts::agent_core::control::run_clock::RunClockView;
use sb_contracts::agents::tools::tool_core_interface::IToolBase;
use sb_contracts::traits::ParentRun;
use sb_js::json::parse;
use sb_kernel::agent_core::control::budget::create_budget;
use sb_kernel::agent_core::control::control_plane::{ControlPlaneDeps, create_control_plane};
use sb_kernel::agent_core::control::failure_ledger::HealthCore;
use sb_kernel::agent_core::control::policy::{PolicySeed, RunMode};
use sb_rt::agent_core::control::clock::FakeClock;
use sb_rt::{AbortController, AbortSignal, sleep, start};

use super::leases::{FakeLeases, commits};
use super::*;
use sb_orchestrate::agents::multi::delegation::delegation_manager::DELEGATION_ABORT_GRACE_MS;
use sb_orchestrate::agents::multi::delegation::delegation_tool::DelegationParent;
use sb_orchestrate::agents::multi::delegation::swarm_tool::SwarmTool;

fn verify() -> DelegationRequest {
    request("code_review", "Verify Telescope.cs")
}

fn leases(acquire_ms: f64) -> Rc<FakeLeases> {
    FakeLeases::at(
        "/test/project",
        "/tmp/leases",
        "/tmp/leases/lease-1",
        acquire_ms,
        commits(clean_commit()),
    )
}

#[test]
fn waits_for_the_aborted_run_to_settle_bounded_before_commit_and_release() {
    run(async || {
        let w = world();
        let leases = leases(0.0);
        let order = leases.order.clone();
        w.run_with(script(move |call| {
            let order = order.clone();
            async move {
                // The tool keeps running 2 s past the abort, then the run settles.
                call.aborted().await;
                sleep(2_000.0).await;
                order.borrow_mut().push("run-settled");
                let mut result = answer(TerminalStatus::Failed, "");
                result.final_summary = "aborted".into();
                result.reason = Some("aborted".to_owned());
                Ok(result)
            }
        }));
        assert!(w.leased(&leases).delegate(verify()).await.is_err());
        assert_eq!(*leases.order.borrow(), ["run-settled", "commit", "release"]);
        assert_eq!(leases.releases.get(), 1);
    });
}

#[test]
fn does_not_wait_forever_after_the_grace_the_lease_is_released_anyway() {
    run(async || {
        let w = world();
        let leases = leases(0.0);
        w.run_with(script(|_| std::future::pending()));
        let pending = start(w.leased(&leases).delegate(verify()));
        sleep(60_000.0 + 5.0).await;
        assert_eq!(leases.releases.get(), 0);
        sleep(DELEGATION_ABORT_GRACE_MS + 5.0).await;
        assert!(pending.await.is_err());
        assert_eq!(leases.releases.get(), 1);
    });
}

#[test]
fn never_starts_the_sub_agent_run_and_is_recorded_as_a_timeout() {
    run(async || {
        let w = world();
        // Acquisition waits past the 60 s budget.
        let leases = leases(61_000.0);
        let error = refused(w.leased(&leases).delegate(verify()).await);
        assert!(error.contains("timed out"), "{error}");
        assert_eq!(w.runs.get(), 0);
        assert_eq!(w.history()[0].status, "timeout");
        assert_eq!(leases.releases.get(), 1);
    });
}

// ─── a delegation runs inside its calling run ────────────────────────────────

struct Clock;

impl RunClockView for Clock {
    fn now(&self) -> f64 {
        0.0
    }
    fn remaining_task_ms(&self) -> f64 {
        f64::INFINITY
    }
}

struct Scope {
    signal: AbortSignal,
    budget: Rc<dyn Budget>,
    clock: Rc<Clock>,
}

#[async_trait::async_trait(?Send)]
impl ParentRun for Scope {
    fn signal(&self) -> AbortSignal {
        self.signal.clone()
    }
    fn budget(&self) -> Rc<dyn Budget> {
        self.budget.clone()
    }
    fn clock_view(&self) -> Rc<dyn RunClockView> {
        self.clock.clone()
    }
    fn metric_id(&self) -> Option<String> {
        None
    }
    fn instinct_user_id(&self) -> Option<String> {
        None
    }
}

fn scope(signal: &AbortSignal, budget: &Rc<dyn Budget>) -> Rc<Scope> {
    Rc::new(Scope {
        signal: signal.clone(),
        budget: budget.clone(),
        clock: Rc::new(Clock),
    })
}

fn dollar() -> Rc<dyn Budget> {
    create_budget(f64::INFINITY, 1.0, None)
}

fn within(context: &mut ToolContext, run: &Rc<Scope>) {
    context.signal = Some(run.signal.clone());
    context.parent_run = Some(run.clone());
}

#[test]
fn a_cancel_of_the_calling_run_stops_the_sub_agent_at_once_recorded_as_a_cancellation() {
    run(async || {
        let w = world();
        let cancelled: Rc<RefCell<Vec<bool>>> = Rc::default();
        let seen = cancelled.clone();
        w.run_with(script(move |call| {
            let seen = seen.clone();
            async move {
                call.aborted().await;
                seen.borrow_mut().push(true);
                Ok(completed("done"))
            }
        }));
        let manager = w.manager(|_| {});
        let parent = AbortController::new();
        let mut request = verify();
        within(
            &mut request.tool_context,
            &scope(parent.signal(), &dollar()),
        );
        let outcome = start(manager.delegate(request));
        sleep(1_000.0).await;

        // One second in; the type's budget is 60 s.
        parent.abort(sb_rt::AbortReason::Aborted);
        sleep(10.0).await;

        assert!(outcome.is_settled());
        assert!(outcome.await.is_err());
        assert_eq!(*cancelled.borrow(), [true]);
        assert_eq!(w.runs.get(), 1, "escalated to a pricier tier");
        assert_eq!(w.history()[0].status, "cancelled");
    });
}

#[test]
fn a_run_that_is_already_cancelled_starts_no_sub_agent_no_slot_no_reservation_no_run() {
    run(async || {
        let w = world();
        let asked: Rc<Cell<usize>> = Rc::default();
        let count = asked.clone();
        let manager = w.manager(|o| {
            o.get_agent_budget_cap = Some(Rc::new(move |_: &str| {
                count.set(count.get() + 1);
                Ok(Some(10.0))
            }));
        });
        let parent = AbortController::new();
        parent.abort(sb_rt::AbortReason::Aborted);
        let mut request = verify();
        within(
            &mut request.tool_context,
            &scope(parent.signal(), &dollar()),
        );

        let error = refused(manager.delegate(request).await);
        assert!(error.contains("not started"), "{error}");
        assert_eq!(w.runs.get(), 0);
        // The cap is asked for just before a reservation is made.
        assert_eq!(asked.get(), 0);
        assert!(manager.get_active_delegations(None).is_empty());
    });
}

fn close(a: f64, b: f64) {
    assert!((a - b).abs() < 0.005, "{a} is not close to {b}");
}

fn spend(budget: &Rc<dyn Budget>, output_tokens: f64, cost_usd: f64) {
    budget.debit(TokenUsage {
        input_tokens: 0.0,
        output_tokens,
        cost_usd: Some(cost_usd),
    });
}

#[test]
fn opens_the_sub_agent_on_the_runs_remaining_budget_and_clock_and_debits_its_spend_back() {
    run(async || {
        let w = world();
        let parent_budget = dollar();
        spend(&parent_budget, 0.0, 0.25);
        let parent = AbortController::new();
        let run = scope(parent.signal(), &parent_budget);
        let view: Rc<dyn RunClockView> = run.clock.clone();
        let seen: Rc<RefCell<Option<(BudgetSlice, bool)>>> = Rc::default();
        let record = seen.clone();
        w.run_with(script(move |call| {
            let grant = call.request.child_budget.as_ref().unwrap();
            let same_clock = call
                .request
                .parent_clock_view
                .as_ref()
                .is_some_and(|c| Rc::ptr_eq(c, &view));
            *record.borrow_mut() = Some((grant.slice, same_clock));
            // The child's run debits the Budget the control plane opens from its grant.
            let child = create_budget(
                grant.slice.output_tokens,
                grant.slice.cost_usd,
                Some(grant.parent.clone()),
            );
            spend(&child, 10.0, 0.5);
            async { Ok(completed("done")) }
        }));
        let mut request = verify();
        within(&mut request.tool_context, &run);
        w.manager(|_| {}).delegate(request).await.unwrap();

        let (slice, same_clock) = seen.take().unwrap();
        close(slice.cost_usd, 0.75);
        assert!(same_clock);
        close(parent_budget.remaining_cost_usd(), 0.25);
    });
}

struct Healthy;

impl HealthCore for Healthy {
    fn record_success(&self) {}
    fn record_failure(&self) {}
    fn should_abort(&self) -> bool {
        false
    }
    fn should_ask_user(&self) -> bool {
        false
    }
    fn backoff_ms(&self) -> f64 {
        0.0
    }
    fn consecutive(&self) -> f64 {
        0.0
    }
}

#[test]
fn two_concurrent_swarm_members_against_1_of_headroom_spend_about_1_together_not_1_each() {
    run(async || {
        let w = world();
        // The real control plane, seeded with $1 of global headroom.
        let plane = create_control_plane(ControlPlaneDeps {
            clock: Rc::new(FakeClock::new(0.0)),
            seed: PolicySeed {
                stream_initial_timeout_ms: 600_000.0,
                stream_stall_timeout_ms: 300_000.0,
                provider_first_response_ms: 90_000.0,
                task_inactivity_ms: 600_000.0,
                min_inactivity_over_stream_ratio: 2.0,
                output_token_cap: 100_000.0,
                cost_cap_usd: 1.0,
                task_hard_ms: None,
            },
            create_health_core: Box::new(|| Rc::new(Healthy)),
            learning: None,
            ring_capacity: None,
        });
        let spent: Rc<Cell<f64>> = Rc::default();
        let total = spent.clone();
        w.run_with(script(move |call| {
            let budget = plane
                .open_run(
                    RunMode::Delegate,
                    call.request.parent_clock_view.clone(),
                    call.request.child_budget,
                )
                .budget;
            // $0.60 a turn; the member takes turns while its gate shows headroom.
            while budget.remaining_cost_usd() > 0.0 {
                spend(&budget, 10.0, 0.6);
                total.set(total.get() + 0.6);
            }
            async { Ok(completed("done")) }
        }));
        let parent_budget = dollar();
        let parent = AbortController::new();
        let swarm = SwarmTool::new(
            test_types(),
            w.manager(|_| {}),
            DelegationParent::Id(PARENT.to_owned()),
            1.0,
            2.0,
        );
        let mut context = tool_context();
        within(&mut context, &scope(parent.signal(), &parent_budget));
        let input =
            parse(r#"{"tasks":[{"task":"Audit module A"},{"task":"Audit module B"}]}"#).unwrap();
        let input = input.as_object().unwrap().clone();

        swarm.execute(input, context).await.unwrap();

        // At most one turn over the run's headroom, and all of it on the run's books.
        assert_eq!(w.runs.get(), 2);
        assert!(spent.get() > 0.0);
        assert!(spent.get() <= 1.0 + 0.6, "{}", spent.get());
        close(parent_budget.remaining_cost_usd(), 1.0 - spent.get());
    });
}
