//! `src/daemon/budget/budget-tracker.test.ts`, over the stand-in for `DaemonStorage`.
//! `isExceeded` and `isWarning` are left out of the crate.

#![allow(clippy::unwrap_used)]

mod common;

use std::rc::Rc;

use common::daemon_storage::DaemonStorage;
use common::{TempDir, advance, close_to, on_virtual_time};
use sb_budget::budget::unified_budget_manager::{BudgetEntry, BudgetStorage};
use sb_budget::daemon::budget::budget_tracker::{BudgetTracker, CostOptions, TrackerStorage};
use sb_contracts::config::subsystem_config_types::{DaemonBudgetConfig, DaemonBudgetScope};

const HOUR: f64 = 60.0 * 60.0 * 1000.0;

struct Fixture {
    storage: Rc<DaemonStorage>,
    tracker: BudgetTracker,
    _dir: TempDir,
}

fn config(
    daily_budget_usd: Option<f64>,
    limit_scope: Option<DaemonBudgetScope>,
) -> DaemonBudgetConfig {
    DaemonBudgetConfig {
        daily_budget_usd,
        warn_pct: 0.8,
        limit_scope,
    }
}

impl Fixture {
    fn new() -> Self {
        let dir = TempDir::new("budget-tracker-test");
        let db = dir.path().join("daemon.db");
        let storage = Rc::new(DaemonStorage::open(&db.to_string_lossy()));
        let tracker = BudgetTracker::new(storage.clone(), config(Some(5.0), None));
        Self {
            storage,
            tracker,
            _dir: dir,
        }
    }

    fn tracker(&self, config: DaemonBudgetConfig) -> BudgetTracker {
        BudgetTracker::new(self.storage.clone(), config)
    }

    fn insert(&self, cost_usd: f64, timestamp: f64, source: &str, campaign: Option<&str>) {
        self.storage
            .insert_budget_entry_with_source(BudgetEntry {
                cost_usd,
                model: None,
                tokens_in: None,
                tokens_out: None,
                trigger_name: None,
                timestamp,
                source: source.to_owned(),
                agent_id: None,
                task_id: None,
                campaign_id: campaign.map(str::to_owned),
            })
            .unwrap();
    }
}

fn record(tracker: &BudgetTracker, cost: f64) {
    tracker.record_cost(cost, None).unwrap();
}

#[test]
fn returns_zero_usage_when_no_entries_exist() {
    let f = Fixture::new();
    let usage = f.tracker.get_usage().unwrap();
    assert_eq!(usage.used_usd, 0.0);
    assert_eq!(usage.limit_usd, Some(5.0));
    assert_eq!(usage.pct, 0.0);
}

#[test]
fn reflects_a_single_recordcost_call() {
    let f = Fixture::new();
    record(&f.tracker, 1.5);
    let usage = f.tracker.get_usage().unwrap();
    close_to(usage.used_usd, 1.5, 2);
    assert_eq!(usage.limit_usd, Some(5.0));
    close_to(usage.pct, 0.3, 2);
}

#[test]
fn accumulates_multiple_recordcost_calls_correctly() {
    let f = Fixture::new();
    record(&f.tracker, 1.0);
    record(&f.tracker, 2.0);
    record(&f.tracker, 0.5);
    let usage = f.tracker.get_usage().unwrap();
    close_to(usage.used_usd, 3.5, 2);
    close_to(usage.pct, 0.7, 2);
}

#[test]
fn returns_correct_pct_as_ratio_0_0_to_1_0() {
    let f = Fixture::new();
    record(&f.tracker, 7.5);
    close_to(f.tracker.get_usage().unwrap().pct, 1.5, 2);
}

#[test]
fn returns_pct_0_when_dailybudgetusd_is_undefined_unlimited() {
    let f = Fixture::new();
    let unlimited = f.tracker(config(None, None));
    record(&unlimited, 100.0);
    let usage = unlimited.get_usage().unwrap();
    assert_eq!(usage.pct, 0.0);
    close_to(usage.used_usd, 100.0, 2);
}

#[test]
fn only_includes_entries_within_24h_rolling_window_older_entries_excluded() {
    on_virtual_time(async {
        let f = Fixture::new();
        // 25 hours before "now".
        record(&f.tracker, 3.0);
        advance(24.0 * HOUR).await;
        // 1 hour before "now".
        record(&f.tracker, 1.5);
        advance(HOUR).await;
        close_to(f.tracker.get_usage().unwrap().used_usd, 1.5, 2);
    });
}

#[test]
fn a_dedicated_daemon_limit_measures_daemon_only_spend_so_chat_spend_cannot_exhaust_it() {
    let f = Fixture::new();
    f.insert(6.0, sb_rt::date_now(), "chat", None);

    let dedicated = f.tracker(config(Some(5.0), Some(DaemonBudgetScope::Daemon)));
    let usage = dedicated.get_usage().unwrap();
    assert_eq!(usage.scope, DaemonBudgetScope::Daemon);
    assert_eq!(usage.used_usd, 0.0);
    assert_eq!(usage.pct, 0.0);

    record(&dedicated, 5.0);
    close_to(dedicated.get_usage().unwrap().used_usd, 5.0, 2);
}

#[test]
fn a_system_scoped_limit_the_shared_wallet_measures_every_source() {
    let f = Fixture::new();
    f.insert(6.0, sb_rt::date_now(), "chat", None);

    let shared = f.tracker(config(Some(50.0), Some(DaemonBudgetScope::System)));
    let usage = shared.get_usage().unwrap();
    assert_eq!(usage.scope, DaemonBudgetScope::System);
    close_to(usage.used_usd, 6.0, 2);
}

#[test]
fn resets_the_daemons_counter_to_zero() {
    let f = Fixture::new();
    record(&f.tracker, 3.0);
    record(&f.tracker, 1.5);
    close_to(f.tracker.get_usage().unwrap().used_usd, 4.5, 2);

    f.tracker.reset_budget().unwrap();

    let usage = f.tracker.get_usage().unwrap();
    assert_eq!(usage.used_usd, 0.0);
    assert_eq!(usage.pct, 0.0);
}

#[test]
fn leaves_the_shared_ledger_alone_other_sources_and_campaign_costs_survive() {
    on_virtual_time(async {
        let f = Fixture::new();
        let at = sb_rt::date_now();
        f.insert(2.0, at, "chat", Some("camp_1"));
        f.insert(1.0, at, "daemon", None);
        close_to(f.tracker.get_usage().unwrap().used_usd, 3.0, 2);

        advance(1_000.0).await;
        f.tracker.reset_budget().unwrap();

        let storage: &DaemonStorage = &f.storage;
        assert_eq!(f.tracker.get_usage().unwrap().used_usd, 0.0);
        close_to(
            TrackerStorage::sum_budget_since(storage, at).unwrap(),
            3.0,
            2,
        );
        close_to(
            TrackerStorage::sum_budget_for_source(storage, "chat", at).unwrap(),
            2.0,
            2,
        );
        close_to(storage.sum_for("campaign_id", "camp_1").0, 2.0, 2);

        // Spend after the reset counts again, and the reset outlives the tracker.
        advance(1_000.0).await;
        record(&f.tracker, 0.5);
        close_to(f.tracker.get_usage().unwrap().used_usd, 0.5, 2);
        let again = f.tracker(config(Some(5.0), None));
        close_to(again.get_usage().unwrap().used_usd, 0.5, 2);
    });
}

#[test]
fn accepts_optional_model_tokensin_tokensout_triggername() {
    let f = Fixture::new();
    let opts = CostOptions {
        model: Some("gpt-4".to_owned()),
        tokens_in: Some(100.0),
        tokens_out: Some(200.0),
        trigger_name: Some("my-trigger".to_owned()),
    };
    f.tracker.record_cost(0.5, Some(opts)).unwrap();
    close_to(f.tracker.get_usage().unwrap().used_usd, 0.5, 2);
}

#[test]
fn budget_persists_across_budgettracker_re_instantiation_read_from_same_storage() {
    let f = Fixture::new();
    record(&f.tracker, 2.5);
    close_to(f.tracker.get_usage().unwrap().used_usd, 2.5, 2);

    let second = f.tracker(config(Some(5.0), None));
    close_to(second.get_usage().unwrap().used_usd, 2.5, 2);
}
