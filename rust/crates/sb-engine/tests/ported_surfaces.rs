//! `engine/budget.test.ts`, `runner/flags.test.ts`, `runner/runner-factory.test.ts` and
//! `agents/orchestrator-supervisor-budget.test.ts`.

#![allow(clippy::unwrap_used)]

#[allow(dead_code)]
mod ported_integration_support;

use std::rc::Rc;

use ported_integration_support::{DEFAULT_TASK_CONFIG, TaskConfig, idle_port};
use sb_contracts::AppError;
use sb_engine::agent_core::engine::budget::{
    BudgetDeps, BudgetManagerSource, BudgetManagerView, BudgetSnapshotLike, EstimateTotals,
    UsageWindow, build_policy_seed, can_auto_continue_background_epoch,
    can_auto_continue_interactive_epoch, resolve_live_cost_cap_usd,
    resolve_unreserved_cost_cap_usd,
};
use sb_engine::agent_core::runner::agent_runner::RunnerMode;
use sb_engine::agent_core::runner::flags::{
    LEGAL_FLAG_SETS, PRODUCTION_DEFAULT_FLAG_SET_ID, resolve_flag_set_by_id,
};
use sb_engine::agent_core::runner::runner_factory::{
    AgentCoreHooks, AgentCorePort, RunnerHostOrchestrator, select_agent_runner,
};
use sb_engine::agent_core::runner::v2_agent_runner::V2AgentRunner;
use sb_engine::agents::orchestrator_supervisor_budget::supervisor_run_budget;
use sb_rt::agent_core::control::clock::{Clock, FakeClock};

// ── budget ──────────────────────────────────────────────────────────────────────────────────

struct Manager(BudgetSnapshotLike);

impl BudgetManagerView for Manager {
    fn snapshot(&self) -> Result<Option<BudgetSnapshotLike>, AppError> {
        Ok(Some(self.0))
    }
}

fn source(snapshot: Option<BudgetSnapshotLike>) -> BudgetManagerSource {
    Rc::new(move || snapshot.map(|s| Rc::new(Manager(s)) as Rc<dyn BudgetManagerView>))
}

fn snap(daily_used: f64, daily_limit: f64, used: f64, limit: f64) -> BudgetSnapshotLike {
    BudgetSnapshotLike {
        daily: UsageWindow {
            used_usd: daily_used,
            limit_usd: daily_limit,
        },
        monthly: UsageWindow {
            used_usd: used,
            limit_usd: limit,
        },
        estimates: None,
    }
}

fn deps(task_config: TaskConfig, manager: BudgetManagerSource) -> BudgetDeps {
    BudgetDeps {
        unified_budget_manager: manager,
        task_config,
        max_iterations: None,
        stream_initial_timeout_ms: 0.0,
        stream_stall_timeout_ms: 0.0,
    }
}

fn switches(interactive_auto_continue: bool, background_max_epochs: f64) -> BudgetDeps {
    let task_config = TaskConfig {
        interactive_auto_continue,
        background_auto_continue: true,
        background_max_epochs,
        ..DEFAULT_TASK_CONFIG
    };
    deps(task_config, source(None))
}

fn cap(snapshot: Option<BudgetSnapshotLike>) -> f64 {
    resolve_live_cost_cap_usd(&source(snapshot)).unwrap()
}

fn close(actual: f64, expected: f64) {
    assert!((actual - expected).abs() < 0.005, "{actual} != {expected}");
}

#[test]
fn does_not_continue_unless_switched_on() {
    assert!(!can_auto_continue_interactive_epoch(
        &switches(false, 0.0),
        1.0
    ));
}

#[test]
fn continues_when_it_was() {
    assert!(can_auto_continue_interactive_epoch(
        &switches(true, 0.0),
        1.0
    ));
}

#[test]
fn still_honours_the_epoch_cap() {
    assert!(can_auto_continue_interactive_epoch(
        &switches(true, 3.0),
        2.0
    ));
    assert!(!can_auto_continue_interactive_epoch(
        &switches(true, 3.0),
        3.0
    ));
}

#[test]
fn treats_a_cap_of_zero_as_no_cap() {
    assert!(can_auto_continue_interactive_epoch(
        &switches(true, 0.0),
        9999.0
    ));
}

#[test]
fn is_independent_of_the_background_switch() {
    let only_background = switches(false, 0.0);
    assert!(!can_auto_continue_interactive_epoch(&only_background, 1.0));
    assert!(can_auto_continue_background_epoch(&only_background, 1.0));
}

#[test]
fn unbounded_when_no_manager() {
    assert_eq!(cap(None), f64::INFINITY);
}

#[test]
fn unbounded_when_no_global_limits() {
    assert_eq!(cap(Some(snap(5.0, 0.0, 50.0, 0.0))), f64::INFINITY);
}

#[test]
fn remaining_headroom_of_the_binding_window() {
    close(cap(Some(snap(3.0, 10.0, 40.0, 100.0))), 7.0);
}

#[test]
fn takes_the_tighter_of_daily_and_monthly() {
    close(cap(Some(snap(3.0, 10.0, 98.0, 100.0))), 2.0);
}

#[test]
fn floors_at_zero_once_exceeded() {
    assert_eq!(cap(Some(snap(12.0, 10.0, 0.0, 0.0))), 0.0);
}

#[test]
fn seeds_the_control_plane_with_the_headroom() {
    let task_config = TaskConfig {
        interactive_token_budget: -1.0,
        ..DEFAULT_TASK_CONFIG
    };
    let manager = source(Some(snap(9.0, 10.0, 0.0, 0.0)));
    let seed = build_policy_seed(&deps(task_config, manager)).unwrap();
    close(seed.cost_cap_usd, 1.0);
}

#[test]
fn unreserved_headroom_subtracts_live_reservations() {
    let unreserved = |snapshot| resolve_unreserved_cost_cap_usd(&source(Some(snapshot))).unwrap();
    let with_estimates = |outstanding_usd, reconciled_usd| BudgetSnapshotLike {
        estimates: Some(EstimateTotals {
            outstanding_usd,
            reconciled_usd: Some(reconciled_usd),
        }),
        ..snap(3.0, 10.0, 0.0, 0.0)
    };
    close(unreserved(with_estimates(2.0, 0.0)), 5.0);
    close(unreserved(with_estimates(2.0, 1.5)), 6.5);
    assert_eq!(unreserved(with_estimates(20.0, 0.0)), 0.0);
    assert_eq!(unreserved(snap(3.0, 0.0, 0.0, 0.0)), f64::INFINITY);
}

// ── flags ───────────────────────────────────────────────────────────────────────────────────

fn id_of(id: Option<&str>) -> &'static str {
    resolve_flag_set_by_id(id).unwrap().id
}

fn refusal(id: &str) -> String {
    resolve_flag_set_by_id(Some(id)).unwrap_err().to_string()
}

#[test]
fn the_production_default_id() {
    assert_eq!(
        PRODUCTION_DEFAULT_FLAG_SET_ID,
        "v2-all-routes+full-control-plane"
    );
    assert!(
        LEGAL_FLAG_SETS
            .iter()
            .any(|s| s.id == PRODUCTION_DEFAULT_FLAG_SET_ID)
    );
    assert_eq!(
        id_of(Some(PRODUCTION_DEFAULT_FLAG_SET_ID)),
        PRODUCTION_DEFAULT_FLAG_SET_ID
    );
}

#[test]
fn has_unique_set_ids() {
    let mut ids: Vec<_> = LEGAL_FLAG_SETS.iter().map(|s| s.id).collect();
    ids.sort_unstable();
    ids.dedup();
    assert_eq!(ids.len(), LEGAL_FLAG_SETS.len());
}

#[test]
fn every_catalogued_set_resolves_to_itself() {
    for set in LEGAL_FLAG_SETS {
        assert_eq!(resolve_flag_set_by_id(Some(set.id)).unwrap(), set);
    }
}

#[test]
fn streaming_only_on_top_of_the_capability_registry() {
    assert!(LEGAL_FLAG_SETS.iter().any(|s| s.stream_visible_tokens));
    for set in LEGAL_FLAG_SETS {
        if set.stream_visible_tokens {
            assert!(set.capability_registry);
        }
    }
}

#[test]
fn the_refusal_enumerates_the_legal_ids() {
    let message = refusal("no-such-set");
    for set in LEGAL_FLAG_SETS {
        assert!(message.contains(set.id), "{message}");
    }
}

#[test]
fn a_blank_id_is_the_production_default() {
    for id in [None, Some(""), Some("   ")] {
        assert_eq!(id_of(id), PRODUCTION_DEFAULT_FLAG_SET_ID);
    }
}

#[test]
fn a_valid_id_resolves_to_that_set() {
    assert_eq!(
        id_of(Some("v2-all+scoring+capability")),
        "v2-all+scoring+capability"
    );
    let streaming = resolve_flag_set_by_id(Some("v2-all+scoring+capability+streaming")).unwrap();
    assert!(streaming.stream_visible_tokens);
}

#[test]
fn deprecated_ids_resolve_to_the_production_default() {
    for stale in [
        "all-v1",
        "v1-driver+full-control-plane",
        "v1-driver+failure-ledger-only",
        "v2-worker-only+full-control-plane",
        "v2-worker+background+full-control-plane",
    ] {
        assert_eq!(id_of(Some(stale)), PRODUCTION_DEFAULT_FLAG_SET_ID);
    }
}

#[test]
fn an_unknown_id_is_refused() {
    let message = refusal("v2-al-routes+full-control-plane");
    assert!(
        message.contains("Unknown agent-core flag set id"),
        "{message}"
    );
}

// ── runner factory ──────────────────────────────────────────────────────────────────────────

struct Hooks;

impl AgentCoreHooks for Hooks {
    fn get_agent_core_clock(&self) -> Result<Rc<dyn Clock>, AppError> {
        Ok(Rc::new(FakeClock::new(0.0)))
    }
    fn create_agent_core_port(&self) -> Result<AgentCorePort, AppError> {
        let (port, gateway, seed) = idle_port();
        Ok(AgentCorePort {
            port,
            gateway,
            seed,
            create_health_core: Box::new(|| panic!("no run is opened")),
        })
    }
}

struct Host(Option<Hooks>);

impl RunnerHostOrchestrator for Host {
    fn agent_core_hooks(&self) -> Option<&dyn AgentCoreHooks> {
        self.0.as_ref().map(|h| h as &dyn AgentCoreHooks)
    }
}

fn constructs(mode: RunnerMode) {
    let runner = select_agent_runner(&Host(Some(Hooks)), mode).unwrap();
    assert!(runner.as_any().is::<V2AgentRunner>());
}

#[test]
fn constructs_the_runner_for_worker() {
    constructs(RunnerMode::Worker);
}

#[test]
fn constructs_the_runner_for_supervisor_node() {
    constructs(RunnerMode::SupervisorNode);
}

#[test]
fn constructs_the_runner_for_background() {
    constructs(RunnerMode::Background);
}

#[test]
fn constructs_the_runner_for_interactive() {
    constructs(RunnerMode::Interactive);
}

fn refused(mode: RunnerMode) -> String {
    match select_agent_runner(&Host(None), mode) {
        Ok(_) => panic!("a host without the hooks was accepted"),
        Err(error) => error.message,
    }
}

#[test]
fn a_host_without_create_agent_core_port_is_refused() {
    let message = refused(RunnerMode::Worker);
    assert!(message.contains("wiring hooks"), "{message}");
    assert!(message.contains("Step 5"), "{message}");
}

#[test]
fn a_host_without_get_agent_core_clock_is_refused() {
    let message = refused(RunnerMode::Interactive);
    assert!(message.contains("wiring hooks"), "{message}");
}

#[test]
fn constructs_a_fresh_runner_per_call() {
    let host = Host(Some(Hooks));
    let a = select_agent_runner(&host, RunnerMode::Worker).unwrap();
    let b = select_agent_runner(&host, RunnerMode::Worker).unwrap();
    assert!(!Rc::ptr_eq(&a, &b));
}

// ── supervisor budget ───────────────────────────────────────────────────────────────────────

#[test]
fn the_supervisor_budget_is_the_unreserved_headroom() {
    // $10 a day, $3 spent, $2 held by live reservations, $1.5 of it left by a dead owner.
    let snapshot = BudgetSnapshotLike {
        estimates: Some(EstimateTotals {
            outstanding_usd: 3.5,
            reconciled_usd: Some(1.5),
        }),
        ..snap(3.0, 10.0, 0.0, 0.0)
    };
    let (cost, tokens) = supervisor_run_budget(source(Some(snapshot)))
        .within(|budget| {
            (
                budget.remaining_cost_usd(),
                budget.remaining_output_tokens(),
            )
        })
        .unwrap();
    close(cost, 5.0);
    assert_eq!(tokens, f64::INFINITY);
}
