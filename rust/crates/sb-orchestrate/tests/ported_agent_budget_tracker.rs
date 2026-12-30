//! `agents/multi/agent-budget-tracker.test.ts`, case for case.
#![allow(clippy::unwrap_used)]

use std::rc::Rc;

use sb_contracts::agents::multi::agent_types::{AgentId, create_agent_id};
use sb_orchestrate::agents::multi::agent_budget_tracker::{AgentBudgetTracker, CostOptions};
use sb_records::daemon::daemon_storage::{BudgetEntryInsert, DaemonStorage};
use sb_rt::{date_now, pass_virtual_time};

const HOUR_MS: u64 = 60 * 60 * 1000;

struct Ctx {
    storage: Rc<DaemonStorage>,
    tracker: AgentBudgetTracker,
    a: AgentId,
    b: AgentId,
}

/// The `beforeEach` and `afterEach` around one case.
fn with_tracker(case: impl FnOnce(&Ctx) + 'static) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("daemon.db").to_string_lossy().into_owned();
    let home = dir.path().join("home").to_string_lossy().into_owned();
    sb_rt::run(async move {
        sb_rt::use_virtual_time();
        let db = sb_sqlite::Db::spawn().unwrap();
        let storage = Rc::new(DaemonStorage::new(db, path).with_strada_home(home));
        storage.initialize().unwrap();
        let tracker = AgentBudgetTracker::new(storage.clone());
        tracker.initialize().unwrap();
        let ctx = Ctx {
            storage,
            tracker,
            a: create_agent_id().unwrap(),
            b: create_agent_id().unwrap(),
        };
        case(&ctx);
        ctx.storage.close().unwrap();
    })
    .unwrap();
}

/// `toBeCloseTo(expected, digits)`.
#[track_caller]
fn close(actual: f64, expected: f64, digits: i32) {
    assert!(
        (actual - expected).abs() < 10f64.powi(-digits) / 2.0,
        "{actual} is not close to {expected}"
    );
}

impl Ctx {
    fn record(&self, agent: &AgentId, cost: f64) {
        self.tracker.record_cost(agent, cost, None).unwrap();
    }

    fn billed(&self, agent: &AgentId, cost: f64, reservation: &str) {
        let opts = CostOptions {
            reservation_id: Some(reservation.to_owned()),
            ..CostOptions::default()
        };
        self.tracker.record_cost(agent, cost, Some(&opts)).unwrap();
    }

    fn used(&self, agent: &AgentId, cap: Option<f64>) -> f64 {
        self.tracker.get_agent_usage(agent, cap).unwrap().used_usd
    }

    fn legacy(&self, cost_usd: f64) {
        self.storage
            .insert_budget_entry(&BudgetEntryInsert {
                cost_usd,
                timestamp: date_now(),
                ..BudgetEntryInsert::default()
            })
            .unwrap();
    }
}

fn total_of(usages: &[(AgentId, f64)], agent: &AgentId) -> f64 {
    usages.iter().find(|(id, _)| id == agent).unwrap().1
}

// ─── recordCost + getAgentUsage ──────────────────────────────────────────────

#[test]
fn stores_entry_with_agent_id_and_retrieves_per_agent_usage() {
    with_tracker(|c| {
        c.record(&c.a, 1.5);
        c.record(&c.a, 0.5);
        let usage = c.tracker.get_agent_usage(&c.a, Some(5.0)).unwrap();
        close(usage.used_usd, 2.0, 2);
        assert_eq!(usage.limit_usd, Some(5.0));
        close(usage.pct, 0.4, 2);
    });
}

#[test]
fn isolates_costs_between_agents() {
    with_tracker(|c| {
        c.record(&c.a, 3.0);
        c.record(&c.b, 1.0);
        close(c.used(&c.a, Some(5.0)), 3.0, 2);
        close(c.used(&c.b, Some(5.0)), 1.0, 2);
    });
}

#[test]
fn returns_zero_usage_for_agent_with_no_costs() {
    with_tracker(|c| {
        let usage = c.tracker.get_agent_usage(&c.a, Some(5.0)).unwrap();
        assert_eq!(usage.used_usd, 0.0);
        assert_eq!(usage.pct, 0.0);
    });
}

#[test]
fn returns_pct_0_when_no_cap_usd_provided() {
    with_tracker(|c| {
        c.record(&c.a, 2.0);
        let usage = c.tracker.get_agent_usage(&c.a, None).unwrap();
        close(usage.used_usd, 2.0, 2);
        assert_eq!(usage.pct, 0.0);
    });
}

#[test]
fn accepts_optional_model_tokens_in_tokens_out_trigger_name() {
    with_tracker(|c| {
        let opts = CostOptions {
            model: Some("claude-3-haiku".to_owned()),
            tokens_in: Some(100.0),
            tokens_out: Some(200.0),
            trigger_name: Some("test-trigger".to_owned()),
            reservation_id: None,
        };
        c.tracker.record_cost(&c.a, 0.5, Some(&opts)).unwrap();
        close(c.used(&c.a, Some(5.0)), 0.5, 2);
    });
}

#[test]
fn books_an_agents_spend_as_agent_spend_never_against_the_daemons_sub_limit() {
    with_tracker(|c| {
        c.storage.migrate_budget_source().unwrap();
        c.record(&c.a, 1.25);
        let since = date_now() - 60_000.0;
        close(
            c.storage.sum_budget_for_source("agent", since).unwrap(),
            1.25,
            2,
        );
        assert_eq!(
            c.storage.sum_budget_for_source("daemon", since).unwrap(),
            0.0
        );
        close(c.used(&c.a, None), 1.25, 2);
    });
}

// ─── getGlobalUsage ──────────────────────────────────────────────────────────

#[test]
fn includes_all_agents_in_global_usage() {
    with_tracker(|c| {
        c.record(&c.a, 2.0);
        c.record(&c.b, 1.5);
        let global = c.tracker.get_global_usage(Some(10.0)).unwrap();
        close(global.used_usd, 3.5, 2);
        close(global.pct, 0.35, 2);
    });
}

#[test]
fn includes_legacy_null_agent_id_entries_in_global_usage() {
    with_tracker(|c| {
        c.legacy(1.0);
        c.record(&c.a, 2.0);
        let global = c.tracker.get_global_usage(Some(10.0)).unwrap();
        close(global.used_usd, 3.0, 2);
    });
}

#[test]
fn returns_pct_0_when_no_global_cap_usd_provided() {
    with_tracker(|c| {
        c.record(&c.a, 5.0);
        let global = c.tracker.get_global_usage(None).unwrap();
        close(global.used_usd, 5.0, 2);
        assert_eq!(global.pct, 0.0);
    });
}

// ─── isAgentExceeded ─────────────────────────────────────────────────────────

#[test]
fn returns_false_when_under_cap() {
    with_tracker(|c| {
        c.record(&c.a, 3.0);
        assert!(!c.tracker.is_agent_exceeded(&c.a, 5.0).unwrap());
    });
}

#[test]
fn returns_true_when_usage_cap() {
    with_tracker(|c| {
        c.record(&c.a, 5.0);
        assert!(c.tracker.is_agent_exceeded(&c.a, 5.0).unwrap());
    });
}

#[test]
fn returns_true_when_usage_exceeds_cap() {
    with_tracker(|c| {
        c.record(&c.a, 7.0);
        assert!(c.tracker.is_agent_exceeded(&c.a, 5.0).unwrap());
    });
}

#[test]
fn returns_false_for_agent_with_no_costs() {
    with_tracker(|c| {
        assert!(!c.tracker.is_agent_exceeded(&c.a, 5.0).unwrap());
    });
}

// ─── legacy entry isolation ──────────────────────────────────────────────────

#[test]
fn legacy_entries_do_not_appear_in_per_agent_queries() {
    with_tracker(|c| {
        c.legacy(10.0);
        assert_eq!(c.used(&c.a, Some(5.0)), 0.0);
    });
}

#[test]
fn legacy_entries_do_appear_in_global_queries() {
    with_tracker(|c| {
        c.legacy(2.5);
        let global = c.tracker.get_global_usage(Some(10.0)).unwrap();
        close(global.used_usd, 2.5, 2);
    });
}

// ─── rolling 24h window ──────────────────────────────────────────────────────

#[test]
fn excludes_entries_older_than_24h_from_per_agent_usage() {
    with_tracker(|c| {
        // Virtual time only moves forward: the first entry is 25 h old at the check.
        c.record(&c.a, 3.0);
        pass_virtual_time(24 * HOUR_MS);
        c.record(&c.a, 1.0);
        pass_virtual_time(HOUR_MS);
        close(c.used(&c.a, Some(5.0)), 1.0, 2);
    });
}

// ─── getAllAgentUsages ───────────────────────────────────────────────────────

#[test]
fn returns_per_agent_totals_grouped_by_agent_id() {
    with_tracker(|c| {
        c.record(&c.a, 2.0);
        c.record(&c.a, 1.0);
        c.record(&c.b, 0.5);
        let usages = c.tracker.get_all_agent_usages().unwrap();
        close(total_of(&usages, &c.a), 3.0, 2);
        close(total_of(&usages, &c.b), 0.5, 2);
    });
}

#[test]
fn does_not_include_legacy_null_agent_id_entries() {
    with_tracker(|c| {
        c.legacy(5.0);
        c.record(&c.a, 1.0);
        let usages = c.tracker.get_all_agent_usages().unwrap();
        assert_eq!(usages.len(), 1);
        close(total_of(&usages, &c.a), 1.0, 2);
    });
}

#[test]
fn returns_empty_map_when_no_agent_costs() {
    with_tracker(|c| {
        assert_eq!(c.tracker.get_all_agent_usages().unwrap().len(), 0);
    });
}

// ─── reservations ────────────────────────────────────────────────────────────

#[test]
fn makes_in_flight_work_visible_to_the_next_callers_cap_check() {
    with_tracker(|c| {
        c.record(&c.a, 9.5);
        let before = c.tracker.get_agent_commitment(&c.a, Some(10.0)).unwrap();
        close(before.committed_usd, 9.5, 4);

        c.tracker.reserve(&c.a, 0.4);
        c.tracker.reserve(&c.a, 0.4);

        let commitment = c.tracker.get_agent_commitment(&c.a, Some(10.0)).unwrap();
        close(commitment.used_usd, 9.5, 4);
        close(commitment.reserved_usd, 0.8, 4);
        close(commitment.committed_usd, 10.3, 4);
    });
}

#[test]
fn keeps_one_agents_reservations_out_of_anothers_commitment() {
    with_tracker(|c| {
        c.tracker.reserve(&c.a, 1.0);
        assert_eq!(c.tracker.get_agent_reserved_usd(&c.b), 0.0);
    });
}

#[test]
fn release_returns_the_headroom_without_charging_anything() {
    with_tracker(|c| {
        let id = c.tracker.reserve(&c.a, 1.0);
        c.tracker.release(&id);
        assert_eq!(c.tracker.get_agent_reserved_usd(&c.a), 0.0);
        assert_eq!(c.used(&c.a, None), 0.0);
    });
}

#[test]
fn settle_replaces_the_reservation_with_the_real_cost() {
    with_tracker(|c| {
        let id = c.tracker.reserve(&c.a, 1.0);
        let opts = CostOptions {
            model: Some("test-model".to_owned()),
            ..CostOptions::default()
        };
        c.tracker.settle(&id, &c.a, 0.25, Some(&opts)).unwrap();
        assert_eq!(c.tracker.get_agent_reserved_usd(&c.a), 0.0);
        close(c.used(&c.a, None), 0.25, 4);
    });
}

#[test]
fn settle_does_not_re_charge_costs_already_streamed_in_against_the_reservation() {
    with_tracker(|c| {
        let id = c.tracker.reserve(&c.a, 1.0);
        c.billed(&c.a, 0.1, &id);
        c.billed(&c.a, 0.15, &id);
        close(c.tracker.get_agent_reserved_usd(&c.a), 0.75, 4);

        c.tracker.settle(&id, &c.a, 0.25, None).unwrap();

        close(c.used(&c.a, None), 0.25, 4);
        assert_eq!(c.tracker.get_agent_reserved_usd(&c.a), 0.0);
    });
}

#[test]
fn settle_records_the_overrun_when_the_real_cost_beat_the_estimate() {
    with_tracker(|c| {
        let id = c.tracker.reserve(&c.a, 0.2);
        c.billed(&c.a, 0.2, &id);
        c.tracker.settle(&id, &c.a, 0.9, None).unwrap();
        close(c.used(&c.a, None), 0.9, 4);
    });
}

#[test]
fn drops_a_reservation_that_outlived_the_ceiling_instead_of_shrinking_the_cap_forever() {
    with_tracker(|c| {
        c.tracker.reserve(&c.a, 5.0);
        close(c.tracker.get_agent_reserved_usd(&c.a), 5.0, 4);

        pass_virtual_time(61 * 60 * 1000);

        assert_eq!(
            c.tracker.get_agent_reserved_usd(&c.a),
            0.0,
            "a leaked reservation kept holding headroom"
        );
    });
}

// ─── migration idempotency ───────────────────────────────────────────────────

#[test]
fn calling_initialize_multiple_times_does_not_throw() {
    with_tracker(|c| {
        c.tracker.initialize().unwrap();
        c.tracker.initialize().unwrap();
    });
}
