//! `src/budget/unified-budget-manager.reservations.test.ts`. `RESERVATION_MAX_AGE_MS` and
//! `chargeReservation` are left out of the crate; the constant is written out.

#![allow(clippy::unwrap_used)]

mod common;

use std::rc::Rc;

use common::mock_storage::MockStorage;
use common::{Bus, advance, close_to, env_of, no_env, on_virtual_time};
use sb_budget::budget::budget_config_store::{BudgetConfigUpdate, EnvLookup};
use sb_budget::budget::budget_types::{BudgetSource, CostMetadata};
use sb_budget::budget::unified_budget_manager::{
    BudgetGateOptions, BudgetProcessOptions, OutstandingFilter, UnifiedBudgetManager,
};

use BudgetSource::{Agent, Chat, Daemon};

const RESERVATION_MAX_AGE_MS: f64 = 6.0 * 60.0 * 60.0 * 1000.0;
const HOUR: f64 = 60.0 * 60.0 * 1000.0;

fn manager_over(storage: Rc<MockStorage>, env: EnvLookup) -> UnifiedBudgetManager {
    UnifiedBudgetManager::new(
        storage,
        Rc::new(Bus::default()),
        Some(env),
        BudgetProcessOptions::default(),
    )
}

fn make_manager(config: &[(&str, &str)]) -> (Rc<MockStorage>, UnifiedBudgetManager) {
    let storage = MockStorage::reservations(config);
    let manager = manager_over(storage.clone(), no_env());
    (storage, manager)
}

fn outstanding(manager: &UnifiedBudgetManager) -> f64 {
    manager
        .outstanding_usd(OutstandingFilter::default())
        .unwrap()
}

fn can(manager: &UnifiedBudgetManager, usd: f64, source: BudgetSource) -> bool {
    manager
        .can_spend(usd, source, None, BudgetGateOptions::default())
        .unwrap()
}

fn can_agent(manager: &UnifiedBudgetManager, usd: f64, id: &str) -> bool {
    manager
        .can_spend(usd, Agent, Some(id), BudgetGateOptions::default())
        .unwrap()
}

fn spent(manager: &UnifiedBudgetManager, source: BudgetSource, id: Option<&str>) -> bool {
    manager
        .is_source_exceeded(source, id, BudgetGateOptions::default())
        .unwrap()
}

fn charge(reservation: &str) -> CostMetadata {
    CostMetadata {
        reservation_id: Some(reservation.to_owned()),
        ..CostMetadata::default()
    }
}

#[test]
fn a_two_0_60_checks_with_1_left_the_first_reserves_the_second_is_refused_until_release() {
    let (_, manager) = make_manager(&[("dailyLimitUsd", "1")]);

    assert!(can(&manager, 0.6, Chat));
    let first = manager.reserve(0.6, Chat, None).unwrap();

    assert!(!can(&manager, 0.6, Chat));
    close_to(outstanding(&manager), 0.6, 10);

    manager.release(&first);
    assert_eq!(outstanding(&manager), 0.0);
    assert!(can(&manager, 0.6, Chat));
}

#[test]
fn a_isglobalexceeded_counts_outstanding_reservations_and_a_runs_own_reservation_can_stand_aside() {
    let (_, manager) = make_manager(&[("dailyLimitUsd", "1")]);
    let own = manager.reserve(1.0, Chat, None).unwrap();
    let aside = BudgetGateOptions {
        ignore_reservation_id: Some(&own),
    };
    assert!(manager.is_global_exceeded(Default::default()).unwrap());
    assert!(!manager.is_global_exceeded(aside).unwrap());
    assert!(manager.can_spend(0.5, Chat, None, aside).unwrap());
    manager.release(&own);
    assert!(!manager.is_global_exceeded(Default::default()).unwrap());
}

#[test]
fn b_charging_a_reservation_shrinks_it_used_outstanding_stays_exact_never_double_counted() {
    let (storage, manager) = make_manager(&[("dailyLimitUsd", "1")]);
    let id = manager.reserve(0.5, Chat, None).unwrap();
    let used = || storage.total(0.0, |_| true);
    let committed = || used() + outstanding(&manager);
    let model = CostMetadata {
        model: Some("m".to_owned()),
        ..charge(&id)
    };
    let plain = CostMetadata {
        model: Some("m".to_owned()),
        ..CostMetadata::default()
    };

    close_to(committed(), 0.5, 10);
    manager.record_cost(0.2, Chat, &model).unwrap();
    close_to(used(), 0.2, 10);
    close_to(outstanding(&manager), 0.3, 10);
    close_to(committed(), 0.5, 10);

    // Overrunning the estimate leaves nothing outstanding (never negative).
    manager.record_cost(0.4, Chat, &model).unwrap();
    assert_eq!(outstanding(&manager), 0.0);
    close_to(committed(), 0.6, 10);

    // A cost booked WITHOUT the id is plain spend on top of the reservation.
    let other = manager.reserve(0.1, Chat, None).unwrap();
    manager.record_cost(0.1, Chat, &plain).unwrap();
    close_to(committed(), 0.8, 10);
    manager.release(&id);
    manager.release(&other);
    assert_eq!(manager.reservation_count(), 0);
}

#[test]
fn b_chargereservation_on_an_unknown_id_is_a_no_op_and_a_non_positive_estimate_reserves_nothing_but_returns_an_id()
 {
    let (_, manager) = make_manager(&[("dailyLimitUsd", "1")]);
    let id = manager.reserve(0.0, Daemon, None).unwrap();
    assert!(!id.is_empty());
    assert_eq!(outstanding(&manager), 0.0);
    assert_eq!(manager.reservation_count(), 1);
    manager.release(&id);
    manager.release(&id);
    assert_eq!(manager.reservation_count(), 0);
}

#[test]
fn source_sub_limits_count_the_reserving_sources_outstanding_work() {
    let (_, manager) = make_manager(&[
        ("dailyLimitUsd", "-1"),
        ("subLimits.daemonDailyUsd", "1"),
        ("subLimits.agentDefaultUsd", "1"),
    ]);
    let daemon = manager.reserve(1.0, Daemon, None).unwrap();
    assert!(spent(&manager, Daemon, None));
    assert!(!can(&manager, 0.1, Daemon));
    assert!(can(&manager, 0.1, Chat));
    manager.release(&daemon);
    assert!(!spent(&manager, Daemon, None));

    let agent = manager.reserve(1.0, Agent, Some("agent_1")).unwrap();
    assert!(spent(&manager, Agent, Some("agent_1")));
    assert!(!can_agent(&manager, 0.2, "agent_1"));
    assert!(can_agent(&manager, 0.2, "agent_2"));
    manager.release(&agent);
}

#[test]
fn d_an_idle_reservation_remains_liability_until_explicitly_released() {
    on_virtual_time(async {
        let (_, manager) = make_manager(&[("dailyLimitUsd", "1")]);
        manager.reserve(0.9, Chat, None).unwrap();
        assert!(!can(&manager, 0.5, Chat));

        advance(RESERVATION_MAX_AGE_MS + 1.0).await;
        assert_eq!(outstanding(&manager), 0.9);
        assert_eq!(manager.reservation_count(), 1);
        assert!(!can(&manager, 0.5, Chat));
    });
}

#[test]
fn gettaskreservationusd_config_then_env_then_the_0_25_default_0_disables() {
    let (_, unset) = make_manager(&[]);
    assert_eq!(unset.get_task_reservation_usd().unwrap(), 0.25);
    let via_env = manager_over(
        MockStorage::reservations(&[]),
        env_of(&[("STRADA_BUDGET_TASK_RESERVATION_USD", "0.5")]),
    );
    assert_eq!(via_env.get_task_reservation_usd().unwrap(), 0.5);
    let (_, disabled) = make_manager(&[("taskReservationUsd", "0")]);
    assert_eq!(disabled.get_task_reservation_usd().unwrap(), 0.0);
}

// ── reservations gate admission and survive a working run (round 8) ──

#[test]
fn reserveifaffordable_refuses_the_second_run_on_the_same_dollar() {
    let (_, manager) = make_manager(&[("dailyLimitUsd", "1")]);
    let first = manager.reserve_if_affordable(0.6, Daemon, None).unwrap();
    assert_eq!(manager.reserve_if_affordable(0.6, Daemon, None), None);
    manager.release(&first);
    assert!(manager.reserve_if_affordable(0.6, Daemon, None).is_some());
}

#[test]
fn a_charge_refreshes_the_lease_so_a_long_working_run_keeps_its_headroom() {
    on_virtual_time(async {
        let (_, manager) = make_manager(&[("dailyLimitUsd", "10")]);
        let id = manager.reserve(1.0, Daemon, None).unwrap();
        // Five hours in, it books cost.
        advance(5.0 * HOUR).await;
        manager.record_cost(0.1, Daemon, &charge(&id)).unwrap();
        // Two hours later the original age is past the six-hour ceiling.
        advance(2.0 * HOUR).await;
        close_to(outstanding(&manager), 0.9, 5);
        assert_eq!(manager.reservation_count(), 1);
        advance(7.0 * HOUR).await;
        close_to(outstanding(&manager), 0.9, 5);
        assert_eq!(manager.reservation_count(), 1);
    });
}

#[test]
fn a_cost_that_could_not_be_written_does_not_shrink_the_reservation() {
    let (storage, manager) = make_manager(&[("dailyLimitUsd", "10")]);
    let id = manager.reserve(1.0, Daemon, None).unwrap();
    storage.fail_inserts.set(true);
    assert!(manager.record_cost(0.4, Daemon, &charge(&id)).is_err());
    close_to(outstanding(&manager), 1.0, 5);
    storage.fail_inserts.set(false);
    manager.record_cost(0.4, Daemon, &charge(&id)).unwrap();
    close_to(outstanding(&manager), 0.6, 5);
}

#[test]
fn the_configured_reservation_size_is_what_a_run_reserves() {
    let (_, manager) = make_manager(&[("taskReservationUsd", "0.9")]);
    let size = |usd| BudgetConfigUpdate {
        task_reservation_usd: Some(usd),
        ..BudgetConfigUpdate::default()
    };
    assert_eq!(manager.get_task_reservation_usd().unwrap(), 0.9);
    manager.update_config(&size(0.0)).unwrap();
    assert_eq!(manager.get_task_reservation_usd().unwrap(), 0.0);
    assert_eq!(
        manager.get_config().unwrap().task_reservation_usd,
        Some(0.0)
    );
    let refused = manager.update_config(&size(-1.0)).unwrap_err();
    assert!(refused.to_string().contains(">= 0"));
}
