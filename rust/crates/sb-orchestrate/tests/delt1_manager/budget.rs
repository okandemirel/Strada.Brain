//! The budget gate, the reservations of concurrent delegations and the concurrency limit.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use sb_rt::{Task, start, yield_now};

use super::*;
use sb_orchestrate::agents::multi::agent_budget_tracker::CostOptions;

fn spend(w: &World, usd: f64) {
    w.tracker
        .record_cost(
            &PARENT.to_owned(),
            usd,
            Some(&CostOptions {
                model: Some("claude-opus-4-6-20250514".to_owned()),
                ..CostOptions::default()
            }),
        )
        .unwrap();
}

/// A cap resolver answering `cap`, and whom it was asked about.
fn cap(
    cap: Option<f64>,
) -> (
    sb_orchestrate::agents::multi::delegation::delegation_manager::AgentBudgetCap,
    Rc<RefCell<Vec<String>>>,
) {
    let asked: Rc<RefCell<Vec<String>>> = Rc::default();
    let seen = asked.clone();
    (
        Rc::new(move |agent: &str| {
            seen.borrow_mut().push(agent.to_owned());
            Ok(cap)
        }),
        asked,
    )
}

#[test]
fn rejects_delegation_before_spawn_when_the_parent_has_exceeded_its_cap() {
    run(async || {
        let w = world();
        spend(&w, 12.0);
        let (resolver, asked) = cap(Some(10.0));
        let manager = w.manager(|o| o.get_agent_budget_cap = Some(resolver));
        let error = refused(manager.delegate(review()).await);
        assert!(error.to_lowercase().contains("budget exceeded"), "{error}");
        assert_eq!(*asked.borrow(), [PARENT]);
        // Nothing but the seeded spend: the sub-agent was never spawned.
        assert_eq!(w.budget_rows().len(), 1);
        assert_eq!(w.runs.get(), 0);
    });
}

#[test]
fn allows_delegation_when_the_parent_is_under_its_cap() {
    run(async || {
        let w = world();
        let (resolver, asked) = cap(Some(10.0));
        let manager = w.manager(|o| o.get_agent_budget_cap = Some(resolver));
        let result = manager.delegate(review()).await.unwrap();
        assert_eq!(result.content, JsString::from(DONE));
        assert_eq!(*asked.borrow(), [PARENT]);
    });
}

#[test]
fn skips_the_budget_gate_no_op_when_no_cap_resolver_is_wired() {
    run(async || {
        let w = world();
        // Over any cap: the gate must not run.
        spend(&w, 1_000_000.0);
        let result = w.manager(|_| {}).delegate(review()).await.unwrap();
        assert_eq!(result.content, JsString::from(DONE));
    });
}

#[test]
fn skips_the_budget_gate_when_the_resolver_returns_undefined_unknown_agent() {
    run(async || {
        let w = world();
        spend(&w, 1_000_000.0);
        let (resolver, asked) = cap(None);
        let manager = w.manager(|o| o.get_agent_budget_cap = Some(resolver));
        let result = manager.delegate(review()).await.unwrap();
        assert_eq!(result.content, JsString::from(DONE));
        assert_eq!(*asked.borrow(), [PARENT]);
    });
}

#[test]
fn a_cap_that_cannot_be_read_refuses_the_delegation_with_its_own_error() {
    run(async || {
        let w = world();
        let manager = w.manager(|o| {
            o.get_agent_budget_cap = Some(Rc::new(|_: &str| {
                Err(AppError::new("no such table: agents"))
            }));
        });
        let error = refused(manager.delegate(review()).await);
        assert_eq!(error, "no such table: agents");
        assert_eq!(w.runs.get(), 0);
    });
}

/// Every sub-agent hangs until the gate opens; a fourth spawn opens it, so that a gate that
/// admits it fails the case instead of hanging it.
fn gated(w: &World) -> Task<()> {
    let gate: Task<()> = Task::pending();
    let spawns = Rc::new(Cell::new(0));
    let release = gate.clone();
    w.run_with(script(move |call| {
        spawns.set(spawns.get() + 1);
        if spawns.get() >= 4 {
            release.settle(());
        }
        let gate = release.clone();
        async move {
            gate.await;
            call.say(DONE).await;
            Ok(completed(DONE))
        }
    }));
    gate
}

/// $9.50 of a $10 cap already spent, and concurrency not what refuses.
fn nearly_spent() -> (Rc<World>, Rc<DelegationManager>) {
    let w = world();
    let (resolver, _) = cap(Some(10.0));
    let manager = w.manager(|o| {
        o.config.max_concurrent_per_parent = 12.0;
        o.get_agent_budget_cap = Some(resolver);
    });
    spend(&w, 9.5);
    (w, manager)
}

fn three(
    manager: &Rc<DelegationManager>,
    label: &str,
) -> Vec<Task<Result<DelegationResult, AppError>>> {
    (0..3)
        .map(|i| start(manager.delegate(request("premium_task", &format!("{label}-{i}")))))
        .collect()
}

#[test]
fn refuses_the_delegation_whose_in_flight_siblings_have_already_reserved_the_remaining_cap() {
    run(async || {
        let (w, manager) = nearly_spent();
        let gate = gated(&w);
        let in_flight = three(&manager, "concurrent");
        yield_now().await;
        let error = refused(
            manager
                .delegate(request("premium_task", "concurrent-4"))
                .await,
        );
        assert!(error.to_lowercase().contains("reserved"), "{error}");
        gate.settle(());
        for delegation in in_flight {
            delegation.await.unwrap();
        }
    });
}

#[test]
fn releases_the_reservation_when_a_delegation_settles_so_the_cap_is_not_permanently_shrunk() {
    run(async || {
        let (w, manager) = nearly_spent();
        let gate = gated(&w);
        let in_flight = three(&manager, "settling");
        yield_now().await;
        gate.settle(());
        for delegation in in_flight {
            delegation.await.unwrap();
        }
        assert_eq!(w.tracker.get_agent_reserved_usd(&PARENT.to_owned()), 0.0);
        manager
            .delegate(request("premium_task", "after-settle"))
            .await
            .unwrap();
    });
}

#[test]
fn enforces_max_concurrent_delegations_per_parent() {
    run(async || {
        let w = world();
        let manager = w.manager(|_| {});
        let first: Vec<_> = (0..3)
            .map(|i| start(manager.delegate(request("code_review", &format!("Task {i}")))))
            .collect();
        for delegation in first {
            delegation.await.unwrap();
        }
        manager
            .delegate(request("code_review", "Task 3"))
            .await
            .unwrap();
    });
}
