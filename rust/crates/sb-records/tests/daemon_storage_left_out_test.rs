//! The cases of `src/daemon/daemon-storage.test.ts` that call a member the port leaves out and
//! check a kept one with it. The left-out call is made here by its own SQL.

// Helpers of a test file are test code, which may unwrap.
#![allow(clippy::unwrap_used, dead_code)]

mod common;
mod rec1_common;
#[path = "rec1_common/storage.rs"]
mod storage;

use sb_contracts::daemon::daemon_types::CircuitState;
use sb_contracts::daemon::reporting::notification_types::TriggerFireResult;
use sb_js::json::Value;
use sb_records::daemon::daemon_storage::{BudgetEntryInsert, TriggerFireInsert};
use sb_rt::date_now;
use storage::*;

fn spend(t: &Fresh, cost_usd: f64, timestamp: f64) {
    t.storage
        .insert_budget_entry(&BudgetEntryInsert {
            cost_usd,
            model: Some("claude-3".into()),
            timestamp,
            ..Default::default()
        })
        .unwrap();
}

/// `clearBudgetEntries removes all entries`: the sum of a ledger emptied of its rows is 0.
#[test]
fn an_emptied_budget_ledger_sums_to_0() {
    let t = fresh();
    spend(&t, 1.0, date_now());
    spend(&t, 2.0, date_now());
    assert_eq!(t.storage.sum_budget_since(0.0).unwrap(), 3.0);
    exec(&t.file, "DELETE FROM budget_entries");
    assert_eq!(t.storage.sum_budget_since(0.0).unwrap(), 0.0);
}

/// `getRecentBudgetEntries returns entries ordered by timestamp desc`: the cost and the time
/// that `insert_budget_entry` stored with each other.
#[test]
fn budget_entries_are_ordered_by_the_timestamp_they_were_given() {
    let t = fresh();
    let now = date_now();
    // Not in the order of time, so the row numbers cannot stand in for the timestamps.
    for (cost, age) in [(2.0, 1000.0), (3.0, 0.0), (1.0, 2000.0)] {
        spend(&t, cost, now - age);
    }
    let costs: Vec<f64> = query(
        &t.file,
        "SELECT cost_usd FROM budget_entries ORDER BY timestamp DESC LIMIT 2",
    )
    .iter()
    .filter_map(|row| row.get("cost_usd").and_then(Value::as_number))
    .collect();
    assert_eq!(costs, [3.0, 2.0]);
}

/// `deleteCircuitState removes a specific trigger's state`, and
/// `getCircuitState returns undefined for unknown trigger`.
#[test]
fn a_removed_or_unknown_trigger_has_no_circuit_state() {
    let t = fresh();
    assert!(t.storage.get_all_circuit_states().unwrap().is_empty());
    t.storage
        .upsert_circuit_state("trigger-a", CircuitState::Closed, 0.0, None, 60_000.0)
        .unwrap();
    t.storage
        .upsert_circuit_state(
            "trigger-b",
            CircuitState::Open,
            3.0,
            Some(date_now()),
            120_000.0,
        )
        .unwrap();
    exec(
        &t.file,
        "DELETE FROM circuit_breaker_state WHERE trigger_name = 'trigger-a'",
    );
    let left = t.storage.get_all_circuit_states().unwrap();
    let names: Vec<&str> = left.iter().map(|(name, _)| name.as_str()).collect();
    assert_eq!(names, ["trigger-b"]);
}

/// `trigger fire history auto-prunes entries beyond configured depth per trigger`: the most
/// recent rows are the ones read, before and after the older ones go.
#[test]
fn trigger_fire_history_reads_the_most_recent_rows() {
    let t = fresh();
    let now = date_now();
    for i in 0..10 {
        t.storage
            .insert_trigger_fire_history(&TriggerFireInsert {
                trigger_name: "auto-prune-test".into(),
                result: TriggerFireResult::Success,
                duration_ms: None,
                task_id: None,
                timestamp: now + f64::from(i) * 1000.0,
            })
            .unwrap();
    }
    let read = |limit: f64| -> Vec<f64> {
        let rows = t.storage.get_trigger_fire_history("auto-prune-test", limit);
        rows.unwrap().iter().map(|e| e.timestamp - now).collect()
    };
    let newest = [9000.0, 8000.0, 7000.0];
    assert_eq!(read(3.0), newest);
    exec(
        &t.file,
        "DELETE FROM trigger_fire_history WHERE id NOT IN
         (SELECT id FROM trigger_fire_history ORDER BY timestamp DESC LIMIT 3)",
    );
    assert_eq!(read(100.0), newest);
}
