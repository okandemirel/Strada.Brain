//! `src/budget/unified-budget-manager.test.ts`, over its mock storage and event bus.
//! `resetWarningFlags` is left out of the crate. Where the TS reads `process.env`, these hand
//! the manager an empty environment.

#![allow(clippy::unwrap_used)]

mod common;

use std::rc::Rc;

use common::mock_storage::{MockStorage, Reservations, iso_day};
use common::{Bus, advance, close_to, no_env, on_virtual_time};
use sb_budget::budget::budget_config_store::{BudgetConfigUpdate, SubLimitsUpdate};
use sb_budget::budget::budget_types::{BudgetSnapshot, BudgetSource, CostMetadata};
use sb_budget::budget::unified_budget_manager::{
    BudgetEvent, BudgetGateOptions, BudgetProcessOptions, OutstandingFilter,
    ReservationReconciliation, UnifiedBudgetManager,
};

use BudgetSource::{Agent, Chat, Daemon, Verification};

const HOUR: f64 = 60.0 * 60.0 * 1000.0;
const DEAD_PID: f64 = 99_999_999.0;
const NOTHING: ReservationReconciliation = ReservationReconciliation {
    orphans: 0,
    booked_usd: 0.0,
    estimated_usd: None,
};

struct Fixture {
    storage: Rc<MockStorage>,
    bus: Rc<Bus>,
    mgr: UnifiedBudgetManager,
}

fn over(storage: Rc<MockStorage>) -> Fixture {
    let bus = Rc::new(Bus::default());
    let mgr = UnifiedBudgetManager::new(
        storage.clone(),
        bus.clone(),
        Some(no_env()),
        BudgetProcessOptions::default(),
    );
    Fixture { storage, bus, mgr }
}

fn fixture() -> Fixture {
    over(MockStorage::unified(&[]))
}

fn manager_with(config: &[(&str, &str)]) -> UnifiedBudgetManager {
    over(MockStorage::unified(config)).mgr
}

fn record(mgr: &UnifiedBudgetManager, amount: f64, source: BudgetSource) {
    mgr.record_cost(amount, source, &CostMetadata::default())
        .unwrap();
}

fn record_agent(mgr: &UnifiedBudgetManager, amount: f64, agent: &str) {
    mgr.record_cost(
        amount,
        Agent,
        &CostMetadata {
            agent_id: Some(agent.to_owned()),
            ..CostMetadata::default()
        },
    )
    .unwrap();
}

fn with_model(model: &str) -> CostMetadata {
    CostMetadata {
        model: Some(model.to_owned()),
        ..CostMetadata::default()
    }
}

fn can(mgr: &UnifiedBudgetManager, usd: f64, source: BudgetSource) -> bool {
    mgr.can_spend(usd, source, None, BudgetGateOptions::default())
        .unwrap()
}

fn global(mgr: &UnifiedBudgetManager) -> bool {
    mgr.is_global_exceeded(BudgetGateOptions::default())
        .unwrap()
}

fn source_exceeded(mgr: &UnifiedBudgetManager, source: BudgetSource, id: Option<&str>) -> bool {
    mgr.is_source_exceeded(source, id, BudgetGateOptions::default())
        .unwrap()
}

fn snapshot(mgr: &UnifiedBudgetManager) -> BudgetSnapshot {
    mgr.get_snapshot().unwrap()
}

fn reconciled(mgr: &UnifiedBudgetManager) -> f64 {
    snapshot(mgr).estimates.unwrap().reconciled_usd
}

fn daily(usd: f64) -> BudgetConfigUpdate {
    BudgetConfigUpdate {
        daily_limit_usd: Some(usd),
        ..BudgetConfigUpdate::default()
    }
}

fn daily_warn(usd: f64, warn: f64) -> BudgetConfigUpdate {
    BudgetConfigUpdate {
        warn_pct: Some(warn),
        ..daily(usd)
    }
}

fn monthly(usd: f64) -> BudgetConfigUpdate {
    BudgetConfigUpdate {
        monthly_limit_usd: Some(usd),
        ..BudgetConfigUpdate::default()
    }
}

fn subs(daemon: f64, agent: f64) -> BudgetConfigUpdate {
    BudgetConfigUpdate {
        sub_limits: Some(SubLimitsUpdate {
            daemon_daily_usd: Some(daemon),
            agent_default_usd: Some(agent),
            verification_pct: Some(0.15),
        }),
        ..BudgetConfigUpdate::default()
    }
}

fn set(mgr: &UnifiedBudgetManager, update: BudgetConfigUpdate) {
    mgr.update_config(&update).unwrap();
}

// ── a zero limit stops spending; -1 is no limit ──

#[test]
fn zero_refuses_every_spend_and_reads_as_exceeded() {
    let zero = manager_with(&[("dailyLimitUsd", "0")]);
    assert_eq!(zero.get_config().unwrap().daily_limit_usd, 0.0);
    assert!(!can(&zero, 0.01, Daemon));
    assert!(!can(&zero, 0.0, Daemon));
    assert!(global(&zero));
}

#[test]
fn minus_1_and_an_unset_config_allow_spending() {
    let none = manager_with(&[("dailyLimitUsd", "-1"), ("monthlyLimitUsd", "-1")]);
    assert!(can(&none, 1000.0, Daemon));
    assert!(!global(&none));
    let unset = manager_with(&[]);
    assert_eq!(unset.get_config().unwrap().daily_limit_usd, -1.0);
    assert!(can(&unset, 1000.0, Daemon));
    assert!(!global(&unset));
}

#[test]
fn a_monthly_zero_stops_spending_even_with_an_unlimited_day() {
    let zero = manager_with(&[("dailyLimitUsd", "-1"), ("monthlyLimitUsd", "0")]);
    assert!(!can(&zero, 0.01, Daemon));
    assert!(global(&zero));
}

#[test]
fn a_positive_limit_still_measures_what_was_spent() {
    let capped = manager_with(&[("dailyLimitUsd", "1")]);
    assert!(can(&capped, 0.5, Daemon));
    record(&capped, 0.9, Daemon);
    assert!(!can(&capped, 0.5, Daemon));
    close_to(snapshot(&capped).global.daily.pct, 0.9, 5);
}

#[test]
fn a_zero_limit_reads_as_fully_spent_once_anything_was_spent_and_0_before() {
    let zero = manager_with(&[("dailyLimitUsd", "0")]);
    assert_eq!(snapshot(&zero).global.daily.pct, 0.0);
    record(&zero, 0.01, Daemon);
    assert_eq!(snapshot(&zero).global.daily.pct, 1.0);
}

#[test]
fn the_config_store_takes_1_and_refuses_anything_below_it() {
    let mgr = manager_with(&[]);
    assert!(mgr.update_config(&daily(-1.0)).is_ok());
    assert!(mgr.update_config(&daily(0.0)).is_ok());
    for refused in [daily(-2.0), monthly(-2.0)] {
        let error = mgr.update_config(&refused).unwrap_err();
        assert!(error.to_string().contains("no limit"), "{error}");
    }
}

// ── recordCost ──

#[test]
fn calls_insertbudgetentrywithsource_for_daemon_source() {
    let f = fixture();
    f.mgr
        .record_cost(0.5, Daemon, &with_model("gpt-4o"))
        .unwrap();
    let entries = f.storage.entries.borrow();
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].cost_usd, 0.5);
    assert_eq!(entries[0].source, "daemon");
    assert_eq!(entries[0].model.as_deref(), Some("gpt-4o"));
}

#[test]
fn calls_insertbudgetentrywithsource_with_agentid_for_agent_source() {
    let f = fixture();
    let meta = CostMetadata {
        agent_id: Some("agent-123".to_owned()),
        ..with_model("claude-3")
    };
    f.mgr.record_cost(1.0, Agent, &meta).unwrap();
    let entries = f.storage.entries.borrow();
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].cost_usd, 1.0);
    assert_eq!(entries[0].source, "agent");
    assert_eq!(entries[0].agent_id.as_deref(), Some("agent-123"));
}

#[test]
fn calls_insertbudgetentrywithsource_for_agent_source_without_agentid() {
    let f = fixture();
    f.mgr
        .record_cost(0.3, Agent, &with_model("claude-3"))
        .unwrap();
    let entries = f.storage.entries.borrow();
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].cost_usd, 0.3);
    assert_eq!(entries[0].source, "agent");
    assert_eq!(entries[0].agent_id, None);
}

#[test]
fn calls_insertbudgetentrywithsource_for_chat_source() {
    let f = fixture();
    record(&f.mgr, 0.1, Chat);
    let entries = f.storage.entries.borrow();
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].cost_usd, 0.1);
    assert_eq!(entries[0].source, "chat");
}

#[test]
fn skips_zero_amount() {
    let f = fixture();
    record(&f.mgr, 0.0, Daemon);
    assert!(f.storage.entries.borrow().is_empty());
}

#[test]
fn skips_negative_amount() {
    let f = fixture();
    record(&f.mgr, -1.0, Daemon);
    assert!(f.storage.entries.borrow().is_empty());
}

#[test]
fn falls_back_to_insertbudgetentry_when_insertbudgetentrywithsource_is_absent() {
    let storage = MockStorage::unified(&[]);
    let mut operations = storage.capabilities.get();
    operations.insert_with_source = false;
    storage.capabilities.set(operations);
    let legacy = over(storage);
    record(&legacy.mgr, 0.2, Daemon);
    assert_eq!(legacy.storage.entries.borrow().len(), 1);
    assert_eq!(legacy.storage.entries.borrow()[0].cost_usd, 0.2);
    assert_eq!(
        *legacy.storage.inserted_by.borrow(),
        ["insert_budget_entry"]
    );
}

// ── isGlobalExceeded ──

#[test]
fn returns_false_when_no_daily_or_monthly_limit_is_set_0() {
    let f = fixture();
    record(&f.mgr, 100.0, Daemon);
    assert!(!global(&f.mgr));
}

fn exceeded_after(update: BudgetConfigUpdate, spend: f64) -> bool {
    let f = fixture();
    set(&f.mgr, update);
    record(&f.mgr, spend, Daemon);
    global(&f.mgr)
}

#[test]
fn returns_true_when_daily_limit_is_exceeded() {
    assert!(exceeded_after(daily(1.0), 1.5));
}

#[test]
fn returns_true_exactly_at_daily_limit_boundary() {
    assert!(exceeded_after(daily(1.0), 1.0));
}

#[test]
fn returns_false_when_under_daily_limit() {
    assert!(!exceeded_after(daily(10.0), 5.0));
}

#[test]
fn returns_true_when_monthly_limit_is_exceeded() {
    assert!(exceeded_after(monthly(2.0), 3.0));
}

// ── getSnapshot ──

#[test]
fn returns_complete_snapshot_with_correct_breakdown() {
    let f = fixture();
    set(
        &f.mgr,
        BudgetConfigUpdate {
            monthly_limit_usd: Some(100.0),
            ..daily(10.0)
        },
    );
    record(&f.mgr, 1.0, Daemon);
    record_agent(&f.mgr, 2.0, "a1");
    record(&f.mgr, 0.5, Chat);
    record(&f.mgr, 0.25, Verification);

    let snap = snapshot(&f.mgr);

    close_to(snap.global.daily.used_usd, 3.75, 2);
    assert_eq!(snap.global.daily.limit_usd, 10.0);
    assert_eq!(snap.global.monthly.limit_usd, 100.0);
    close_to(snap.breakdown.daemon, 1.0, 2);
    close_to(snap.breakdown.agents, 2.0, 2);
    close_to(snap.breakdown.chat, 0.5, 2);
    close_to(snap.breakdown.verification, 0.25, 2);
}

#[test]
fn returns_zero_breakdown_for_empty_storage() {
    let snap = snapshot(&fixture().mgr);
    assert_eq!(snap.breakdown.daemon, 0.0);
    assert_eq!(snap.breakdown.agents, 0.0);
    assert_eq!(snap.breakdown.chat, 0.0);
    assert_eq!(snap.breakdown.verification, 0.0);
}

#[test]
fn reports_daemonexceeded_when_daemon_sub_limit_is_set_and_hit() {
    let f = fixture();
    set(&f.mgr, subs(1.0, 5.0));
    record(&f.mgr, 1.5, Daemon);
    assert!(snapshot(&f.mgr).sub_limit_status.daemon_exceeded);
}

#[test]
fn does_not_report_daemonexceeded_when_daemon_sub_limit_is_0() {
    let f = fixture();
    record(&f.mgr, 100.0, Daemon);
    assert!(!snapshot(&f.mgr).sub_limit_status.daemon_exceeded);
}

// ── checkAndEmitEvents ──

fn check(f: &Fixture) {
    f.mgr.check_and_emit_events().unwrap();
}

#[test]
fn emits_budget_warning_when_warnpct_crossed() {
    let f = fixture();
    set(&f.mgr, daily_warn(10.0, 0.8));
    record(&f.mgr, 8.5, Daemon);
    check(&f);

    assert_eq!(f.bus.warnings(), 1);
    let events = f.bus.events.borrow();
    assert!(
        events
            .iter()
            .any(|e| matches!(e, BudgetEvent::Warning(w) if w.source == "global"))
    );
}

#[test]
fn emits_budget_exceeded_when_daily_limit_hit() {
    let f = fixture();
    set(&f.mgr, daily(10.0));
    record(&f.mgr, 12.0, Daemon);
    check(&f);

    assert_eq!(f.bus.exceeded(), 1);
    let events = f.bus.events.borrow();
    assert!(
        events
            .iter()
            .any(|e| matches!(e, BudgetEvent::Exceeded(x) if x.source == "global" && x.is_global))
    );
}

#[test]
fn does_not_re_emit_budget_exceeded_on_subsequent_calls_dedup() {
    let f = fixture();
    set(&f.mgr, daily(5.0));
    record(&f.mgr, 6.0, Daemon);
    check(&f);
    check(&f);
    assert_eq!(f.bus.exceeded(), 1);
}

#[test]
fn does_not_re_emit_budget_warning_on_subsequent_calls_dedup() {
    let f = fixture();
    set(&f.mgr, daily_warn(10.0, 0.5));
    record(&f.mgr, 6.0, Daemon);
    check(&f);
    check(&f);
    assert_eq!(f.bus.warnings(), 1);
}

#[test]
fn does_nothing_when_dailylimitusd_is_0() {
    let f = fixture();
    record(&f.mgr, 100.0, Daemon);
    check(&f);
    assert!(f.bus.events.borrow().is_empty());
}

#[test]
fn emits_budget_exceeded_when_monthly_limit_is_exceeded_daily_unlimited() {
    let f = fixture();
    set(&f.mgr, monthly(20.0));
    record(&f.mgr, 25.0, Daemon);
    f.bus.events.borrow_mut().clear();
    check(&f);
    assert_eq!(f.bus.exceeded(), 1);
}

#[test]
fn resets_exceeded_warning_flags_when_budget_recovers_sum_drops_below_limit() {
    let f = fixture();
    set(&f.mgr, daily_warn(10.0, 0.8));
    record(&f.mgr, 12.0, Daemon);
    check(&f);
    assert!(f.bus.exceeded() > 0);

    f.storage.entries.borrow_mut().clear();
    check(&f);

    record(&f.mgr, 8.5, Daemon);
    check(&f);
    assert!(f.bus.warnings() >= 1);
}

// ── isSourceExceeded ──

#[test]
fn returns_false_for_daemon_when_daemondailyusd_is_0() {
    let f = fixture();
    record(&f.mgr, 50.0, Daemon);
    assert!(!source_exceeded(&f.mgr, Daemon, None));
}

fn daemon_exceeded_after(limit: f64, spend: f64) -> bool {
    let f = fixture();
    set(&f.mgr, subs(limit, 5.0));
    record(&f.mgr, spend, Daemon);
    source_exceeded(&f.mgr, Daemon, None)
}

#[test]
fn returns_true_for_daemon_when_sub_limit_hit() {
    assert!(daemon_exceeded_after(2.0, 2.5));
}

#[test]
fn returns_false_for_daemon_when_under_sub_limit() {
    assert!(!daemon_exceeded_after(10.0, 3.0));
}

fn agent_exceeded_after(limit: f64, spend: f64, agent: &str) -> bool {
    let f = fixture();
    set(&f.mgr, subs(0.0, limit));
    record_agent(&f.mgr, spend, agent);
    source_exceeded(&f.mgr, Agent, Some(agent))
}

#[test]
fn returns_true_for_agent_when_per_agent_sub_limit_hit() {
    assert!(agent_exceeded_after(5.0, 6.0, "bot-1"));
}

#[test]
fn returns_false_for_agent_when_under_per_agent_sub_limit() {
    assert!(!agent_exceeded_after(5.0, 2.0, "bot-1"));
}

#[test]
fn returns_false_for_agent_when_agentdefaultusd_is_0() {
    assert!(!agent_exceeded_after(0.0, 50.0, "bot-2"));
}

#[test]
fn always_returns_false_for_chat_source() {
    let f = fixture();
    record(&f.mgr, 100.0, Chat);
    assert!(!source_exceeded(&f.mgr, Chat, None));
}

#[test]
fn always_returns_false_for_verification_source() {
    let f = fixture();
    record(&f.mgr, 100.0, Verification);
    assert!(!source_exceeded(&f.mgr, Verification, None));
}

// ── canSpend ──

#[test]
fn returns_true_when_no_limits_are_set() {
    assert!(can(&fixture().mgr, 1.0, Daemon));
}

#[test]
fn returns_false_when_global_daily_limit_exceeded() {
    let f = fixture();
    set(&f.mgr, daily(1.0));
    record(&f.mgr, 2.0, Daemon);
    assert!(!can(&f.mgr, 0.01, Daemon));
}

#[test]
fn returns_false_when_source_sub_limit_exceeded() {
    let f = fixture();
    set(&f.mgr, subs(1.0, 5.0));
    record(&f.mgr, 1.5, Daemon);
    assert!(!can(&f.mgr, 0.01, Daemon));
}

#[test]
fn returns_false_when_both_global_and_source_limits_exceeded() {
    let f = fixture();
    set(
        &f.mgr,
        BudgetConfigUpdate {
            daily_limit_usd: Some(1.0),
            ..subs(0.5, 5.0)
        },
    );
    record(&f.mgr, 2.0, Daemon);
    assert!(!can(&f.mgr, 0.01, Daemon));
}

#[test]
fn returns_true_for_chat_even_with_heavy_spend_no_sub_limit() {
    let f = fixture();
    record(&f.mgr, 10.0, Chat);
    assert!(can(&f.mgr, 1.0, Chat));
}

// ── getDailyHistory ──

#[test]
fn aggregates_raw_history_into_dailyhistoryentry_format() {
    // The clock stands still, so midnight cannot fall between the records.
    on_virtual_time(async {
        let f = fixture();
        let today = iso_day(sb_rt::date_now());
        record(&f.mgr, 1.0, Daemon);
        record_agent(&f.mgr, 2.0, "a1");
        record(&f.mgr, 0.5, Chat);

        let history = f.mgr.get_daily_history(7.0).unwrap();
        assert_eq!(history.len(), 1);
        assert_eq!(history[0].date, today);
        close_to(history[0].daemon, 1.0, 2);
        close_to(history[0].agents, 2.0, 2);
        close_to(history[0].chat, 0.5, 2);
        close_to(history[0].verification, 0.0, 2);
        close_to(history[0].total, 3.5, 2);
    });
}

#[test]
fn returns_empty_array_when_no_entries_exist() {
    assert!(fixture().mgr.get_daily_history(7.0).unwrap().is_empty());
}

// ── updateConfig ──

#[test]
fn delegates_to_config_store_and_reflects_new_values() {
    let f = fixture();
    set(&f.mgr, daily(20.0));
    assert_eq!(f.mgr.get_config().unwrap().daily_limit_usd, 20.0);
}

#[test]
fn emits_budget_config_updated_event() {
    let f = fixture();
    set(&f.mgr, daily(5.0));
    let events = f.bus.events.borrow();
    let updated = events.iter().find_map(|e| match e {
        BudgetEvent::ConfigUpdated(config) => Some(config.daily_limit_usd),
        _ => None,
    });
    assert_eq!(updated, Some(5.0));
}

#[test]
fn resets_warning_flags_after_update() {
    let f = fixture();
    set(&f.mgr, daily_warn(10.0, 0.5));
    record(&f.mgr, 6.0, Daemon);
    check(&f);
    assert!(f.bus.warnings() > 0);

    set(
        &f.mgr,
        BudgetConfigUpdate {
            warn_pct: Some(0.9),
            ..BudgetConfigUpdate::default()
        },
    );
    f.bus.events.borrow_mut().clear();
    check(&f);
    assert_eq!(f.bus.warnings(), 0);
}

// ── warning re-arms after usage drops back under warnPct ──

#[test]
fn fires_again_on_a_fresh_crossing_of_the_threshold_not_once_per_process() {
    on_virtual_time(async {
        let f = fixture();
        set(
            &f.mgr,
            BudgetConfigUpdate {
                monthly_limit_usd: Some(-1.0),
                ..daily_warn(10.0, 0.8)
            },
        );
        f.bus.events.borrow_mut().clear();

        // Day 1: 0.82, first warning.
        record(&f.mgr, 8.2, Daemon);
        check(&f);
        assert_eq!(f.bus.warnings(), 1);

        // Day 2: the entry ages out; the share falls to 0 without having reached 1.
        advance(25.0 * HOUR).await;
        check(&f);
        record(&f.mgr, 3.0, Daemon);
        check(&f);
        assert_eq!(f.bus.warnings(), 1);

        // Day 4: climbs to 0.95, a second warning.
        advance(25.0 * HOUR).await;
        record(&f.mgr, 9.5, Daemon);
        check(&f);
        assert_eq!(f.bus.warnings(), 2);
        assert_eq!(f.bus.exceeded(), 0);

        check(&f);
        assert_eq!(f.bus.warnings(), 2);
    });
}

// ── persisted reservations and orphan reconciliation (round 8 #2) ──

#[test]
fn writes_the_liability_before_work_and_a_later_boot_retains_the_uncertain_remainder() {
    let shared = Reservations::default();
    let crashed = over(MockStorage::unified_over(&shared));

    let id = crashed.mgr.reserve(0.6, Daemon, Some("task-1")).unwrap();
    let row = crashed.storage.row(&id).unwrap();
    assert_eq!(row.estimate_usd, 0.6);
    assert_eq!(row.charged_usd, 0.0);
    assert_eq!(row.source, "daemon");
    assert_eq!(row.source_id.as_deref(), Some("task-1"));

    // It got $0.20 booked, then the process died.
    let meta = CostMetadata {
        reservation_id: Some(id.clone()),
        ..CostMetadata::default()
    };
    crashed.mgr.record_cost(0.2, Daemon, &meta).unwrap();
    let mut row = crashed.storage.row(&id).unwrap();
    close_to(row.charged_usd, 0.2, 6);
    row.owner_pid = DEAD_PID;
    crashed.storage.set_row(row);

    let fresh = over(MockStorage::unified_over(&shared));
    let result = fresh.mgr.reconcile_orphaned_reservations().unwrap();
    assert_eq!(result.orphans, 1);
    assert_eq!(result.booked_usd, 0.0);
    close_to(result.estimated_usd.unwrap(), 0.4, 6);
    assert!(fresh.storage.entries.borrow().is_empty());
    close_to(reconciled(&fresh.mgr), 0.4, 6);
    assert_eq!(shared.borrow().len(), 1);
    assert_eq!(
        fresh.mgr.reconcile_orphaned_reservations().unwrap(),
        NOTHING
    );
}

#[test]
fn retains_old_uncertainty_without_assigning_it_a_provider_charge_timestamp() {
    let f = fixture();
    let id = f.mgr.reserve(1.0, Agent, None).unwrap();
    let mut row = f.storage.row(&id).unwrap();
    row.owner_pid = DEAD_PID;
    row.created_at = sb_rt::date_now() - 40.0 * 24.0 * HOUR;
    row.last_activity_at = None;
    f.storage.set_row(row);

    assert_eq!(
        f.mgr.reconcile_orphaned_reservations().unwrap(),
        ReservationReconciliation {
            orphans: 1,
            booked_usd: 0.0,
            estimated_usd: Some(1.0),
        }
    );
    assert!(f.storage.entries.borrow().is_empty());
    assert_eq!(reconciled(&f.mgr), 1.0);
    assert_eq!(snapshot(&f.mgr).global.daily.used_usd, 0.0);
}

#[test]
fn leaves_a_live_owners_reservation_alone_and_forgets_a_released_one_guard() {
    let f = fixture();
    let reconcile = || f.mgr.reconcile_orphaned_reservations().unwrap();

    let mine = f.mgr.reserve(0.5, Daemon, None).unwrap();
    assert_eq!(reconcile(), NOTHING);
    assert!(f.storage.row(&mine).is_some());
    assert!(f.storage.entries.borrow().is_empty());

    let theirs = f.mgr.reserve(0.7, Agent, None).unwrap();
    let mut row = f.storage.row(&theirs).unwrap();
    row.owner_pid = f64::from(std::process::id());
    f.storage.set_row(row);
    assert_eq!(reconcile(), NOTHING);
    assert!(f.storage.row(&theirs).is_some());
    assert!(f.storage.entries.borrow().is_empty());
    f.mgr.release(&theirs);

    f.mgr.release(&mine);
    assert!(f.storage.reservations.borrow().is_empty());
    assert_eq!(reconcile(), NOTHING);
    assert!(f.storage.entries.borrow().is_empty());

    // A zero estimate still records durable admission, but holds no dollars.
    f.mgr.reserve(0.0, Daemon, None).unwrap();
    assert_eq!(f.storage.reservations.borrow().len(), 1);
    assert_eq!(
        f.mgr.outstanding_usd(OutstandingFilter::default()).unwrap(),
        0.0
    );
}

#[test]
fn refuses_admission_with_a_storage_that_cannot_persist_reservations_guard() {
    let storage = MockStorage::unified(&[]);
    let mut operations = storage.capabilities.get();
    operations.upsert = false;
    operations.list = false;
    operations.delete = false;
    storage.capabilities.set(operations);
    let f = over(storage);
    assert_eq!(f.mgr.reserve_if_affordable(0.3, Daemon, None), None);
    let refused = f.mgr.reserve(0.3, Daemon, None).unwrap_err();
    assert!(
        refused
            .to_string()
            .contains("Durable budget reservations are unavailable")
    );
    assert_eq!(
        f.mgr.outstanding_usd(OutstandingFilter::default()).unwrap(),
        0.0
    );
    assert_eq!(f.mgr.reconcile_orphaned_reservations().unwrap(), NOTHING);
}
