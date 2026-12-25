//! The cases of `src/daemon/daemon-storage.test.ts`.

// Helpers of a test file are test code, which may unwrap.
#![allow(clippy::unwrap_used)]

mod common;
mod rec1_common;
#[path = "rec1_common/storage.rs"]
mod storage;

use sb_contracts::daemon::daemon_types::{ApprovalEntry, ApprovalStatus, AuditEntry, CircuitState};
use sb_contracts::daemon::reporting::notification_types::{TriggerFireResult, UrgencyLevel};
use sb_js::JsString;
use sb_js::json::{Object, Value};
use sb_records::daemon::daemon_storage::{
    BudgetEntryInsert, BudgetReservation, BudgetReservationUpsert, BudgetTotal, BufferInsert,
    DaemonStorage, LedgerRetention, NotificationInsert, PrunedLedgers, SourcedBudgetEntry,
    TriggerFireInsert,
};
use sb_rt::date_now;
use storage::*;

const DAY: f64 = 86_400_000.0;

fn cost(cost_usd: f64, timestamp: f64) -> BudgetEntryInsert {
    BudgetEntryInsert {
        cost_usd,
        timestamp,
        ..Default::default()
    }
}

fn base_approval() -> ApprovalEntry {
    let mut params = Object::new();
    params.insert("path", "/test.txt");
    params.insert("content", "hello");
    ApprovalEntry {
        id: "appr-001".into(),
        tool_name: "file_write".into(),
        params,
        trigger_name: None,
        status: ApprovalStatus::Pending,
        created_at: date_now(),
        decided_at: None,
        decided_by: None,
        expires_at: date_now() + 30.0 * 60.0 * 1000.0,
    }
}

fn audit(tool: &str, decision: &str, timestamp: f64) -> AuditEntry {
    AuditEntry {
        id: 0.0,
        tool_name: tool.into(),
        params_summary: None,
        decision: decision.into(),
        decided_by: None,
        trigger_name: None,
        timestamp,
    }
}

fn buffered(urgency: UrgencyLevel, title: &str, created_at: f64) -> BufferInsert {
    BufferInsert {
        urgency,
        title: title.into(),
        message: "msg".into(),
        action_hint: None,
        source_event: None,
        created_at,
        chat_id: None,
        channel_type: None,
    }
}

fn notification(
    urgency: UrgencyLevel,
    title: &str,
    delivered_to: &[&str],
    created_at: f64,
) -> NotificationInsert {
    NotificationInsert {
        urgency,
        title: title.into(),
        message: "msg".into(),
        delivered_to: delivered_to.iter().map(|s| (*s).to_owned()).collect(),
        created_at,
    }
}

fn fire(trigger: &str, result: TriggerFireResult, timestamp: f64) -> TriggerFireInsert {
    TriggerFireInsert {
        trigger_name: trigger.into(),
        result,
        duration_ms: None,
        task_id: None,
        timestamp,
    }
}

fn titles(storage: &DaemonStorage) -> Vec<JsString> {
    storage
        .get_notification_history(10.0, None)
        .unwrap()
        .into_iter()
        .map(|n| n.title)
        .collect()
}

#[test]
fn creates_all_5_tables() {
    let t = fresh();
    let tables = tables(&t.file);
    for name in [
        "budget_entries",
        "approval_queue",
        "audit_log",
        "circuit_breaker_state",
        "daemon_state",
    ] {
        assert!(tables.iter().any(|t| t == name), "{name}");
    }
}

#[test]
fn insert_budget_entry_and_sum_budget_since_returns_correct_rolling_total() {
    let t = fresh();
    let now = date_now();
    t.storage
        .insert_budget_entry(&cost(1.50, now - 1000.0))
        .unwrap();
    t.storage
        .insert_budget_entry(&cost(2.25, now - 500.0))
        .unwrap();
    assert!((t.storage.sum_budget_since(now - 2000.0).unwrap() - 3.75).abs() < 0.005);
}

#[test]
fn sum_budget_since_excludes_entries_older_than_the_window() {
    let t = fresh();
    let now = date_now();
    t.storage
        .insert_budget_entry(&cost(5.0, now - DAY - 1000.0))
        .unwrap();
    t.storage
        .insert_budget_entry(&cost(2.0, now - 1000.0))
        .unwrap();
    assert!((t.storage.sum_budget_since(now - DAY).unwrap() - 2.0).abs() < 0.005);
}

/// The original reads them back through `getRecentBudgetEntries`, which is left out.
#[test]
fn stores_optional_fields_model_tokens_and_trigger_name() {
    let t = fresh();
    t.storage
        .insert_budget_entry(&BudgetEntryInsert {
            cost_usd: 0.05,
            model: Some("claude-3-haiku".into()),
            tokens_in: Some(100.0),
            tokens_out: Some(200.0),
            trigger_name: Some("morning-check".into()),
            timestamp: date_now(),
        })
        .unwrap();
    let rows = query(&t.file, "SELECT * FROM budget_entries");
    let row = &rows[0];
    let text = |name: &str| {
        row.get(name)
            .and_then(|v| v.as_str())
            .unwrap()
            .to_string_lossy()
    };
    let number = |name: &str| row.get(name).and_then(Value::as_number).unwrap();
    assert_eq!(text("model"), "claude-3-haiku");
    assert_eq!(number("tokens_in"), 100.0);
    assert_eq!(number("tokens_out"), 200.0);
    assert_eq!(text("trigger_name"), "morning-check");
}

#[test]
fn insert_approval_and_get_pending_returns_only_pending_entries() {
    let t = fresh();
    t.storage.insert_approval(&base_approval()).unwrap();
    t.storage
        .insert_approval(&ApprovalEntry {
            id: "appr-002".into(),
            status: ApprovalStatus::Approved,
            ..base_approval()
        })
        .unwrap();
    let pending = t.storage.get_pending().unwrap();
    assert_eq!(pending.len(), 1);
    assert_eq!(pending[0].id, "appr-001");
}

#[test]
fn update_approval_decision_changes_status_and_sets_decided_at_and_by() {
    let t = fresh();
    t.storage.insert_approval(&base_approval()).unwrap();
    t.storage
        .update_approval_decision("appr-001", ApprovalStatus::Approved, Some("user123"))
        .unwrap();
    let entry = t.storage.get_approval_by_id("appr-001").unwrap().unwrap();
    assert_eq!(entry.status, ApprovalStatus::Approved);
    assert_eq!(entry.decided_by.as_deref(), Some("user123"));
    assert!(entry.decided_at.unwrap() > 0.0);
}

#[test]
fn get_expired_approvals_returns_pending_entries_past_expires_at() {
    let t = fresh();
    let now = date_now();
    for (id, status, expires_at) in [
        ("appr-expired", ApprovalStatus::Pending, now - 1000.0),
        ("appr-valid", ApprovalStatus::Pending, now + 60_000.0),
        ("appr-approved", ApprovalStatus::Approved, now - 1000.0),
    ] {
        t.storage
            .insert_approval(&ApprovalEntry {
                id: id.into(),
                status,
                expires_at,
                ..base_approval()
            })
            .unwrap();
    }
    let expired = t.storage.get_expired_approvals(now).unwrap();
    assert_eq!(expired.len(), 1);
    assert_eq!(expired[0].id, "appr-expired");
}

#[test]
fn get_approval_by_id_returns_nothing_for_a_missing_id() {
    let t = fresh();
    assert!(
        t.storage
            .get_approval_by_id("non-existent")
            .unwrap()
            .is_none()
    );
}

#[test]
fn stores_and_retrieves_params_as_json() {
    let t = fresh();
    let params = sb_js::json::parse(r#"{"path":"/test.txt","nested":{"key":"value"}}"#).unwrap();
    let params = params.as_object().unwrap().clone();
    t.storage
        .insert_approval(&ApprovalEntry {
            params: params.clone(),
            ..base_approval()
        })
        .unwrap();
    let entry = t.storage.get_approval_by_id("appr-001").unwrap().unwrap();
    assert_eq!(entry.params, params);
}

#[test]
fn insert_audit_entry_and_get_recent_audit_returns_newest_first() {
    let t = fresh();
    let now = date_now();
    for (tool, decision, at) in [
        ("file_read", "allowed", now - 2000.0),
        ("file_write", "denied", now - 1000.0),
        ("git_status", "allowed", now),
    ] {
        t.storage
            .insert_audit_entry(&audit(tool, decision, at))
            .unwrap();
    }
    let entries = t.storage.get_recent_audit(Some(3.0)).unwrap();
    let names: Vec<_> = entries.iter().map(|e| e.tool_name.as_str()).collect();
    assert_eq!(names, ["git_status", "file_write", "file_read"]);
}

#[test]
fn stores_optional_fields_params_summary_decided_by_trigger_name() {
    let t = fresh();
    t.storage
        .insert_audit_entry(&AuditEntry {
            params_summary: Some("path=/test.txt".into()),
            decided_by: Some("user123".into()),
            trigger_name: Some("morning-check".into()),
            ..audit("file_write", "approved", date_now())
        })
        .unwrap();
    let entry = &t.storage.get_recent_audit(Some(1.0)).unwrap()[0];
    assert_eq!(entry.params_summary, Some("path=/test.txt".into()));
    assert_eq!(entry.decided_by.as_deref(), Some("user123"));
    assert_eq!(entry.trigger_name.as_deref(), Some("morning-check"));
}

#[test]
fn get_recent_audit_respects_limit() {
    let t = fresh();
    for i in 0..10 {
        let entry = audit(&format!("tool_{i}"), "allowed", date_now() + f64::from(i));
        t.storage.insert_audit_entry(&entry).unwrap();
    }
    assert_eq!(t.storage.get_recent_audit(Some(5.0)).unwrap().len(), 5);
}

/// `getCircuitState` is left out: the original's reads go through `getAllCircuitStates`.
fn circuit(
    storage: &DaemonStorage,
    name: &str,
) -> Option<sb_records::daemon::daemon_storage::CircuitSnapshot> {
    let all = storage.get_all_circuit_states().unwrap();
    all.into_iter().find(|(n, _)| n == name).map(|(_, s)| s)
}

#[test]
fn upsert_circuit_state_and_get_circuit_state_round_trips() {
    let t = fresh();
    t.storage
        .upsert_circuit_state(
            "daily-check",
            CircuitState::Open,
            3.0,
            Some(date_now()),
            120_000.0,
        )
        .unwrap();
    let state = circuit(&t.storage, "daily-check").unwrap();
    assert_eq!(state.state, CircuitState::Open);
    assert_eq!(state.consecutive_failures, 3.0);
    assert_eq!(state.cooldown_ms, 120_000.0);
    assert!(state.last_failure_time.unwrap() > 0.0);
}

#[test]
fn upsert_overwrites_existing_state() {
    let t = fresh();
    t.storage
        .upsert_circuit_state("trigger-a", CircuitState::Closed, 0.0, None, 60_000.0)
        .unwrap();
    t.storage
        .upsert_circuit_state(
            "trigger-a",
            CircuitState::Open,
            3.0,
            Some(date_now()),
            120_000.0,
        )
        .unwrap();
    let state = circuit(&t.storage, "trigger-a").unwrap();
    assert_eq!(state.state, CircuitState::Open);
    assert_eq!(state.consecutive_failures, 3.0);
}

#[test]
fn get_all_circuit_states_returns_all_states() {
    let t = fresh();
    t.storage
        .upsert_circuit_state("trigger-a", CircuitState::Closed, 0.0, None, 60_000.0)
        .unwrap();
    t.storage
        .upsert_circuit_state(
            "trigger-b",
            CircuitState::Open,
            5.0,
            Some(date_now()),
            240_000.0,
        )
        .unwrap();
    assert_eq!(t.storage.get_all_circuit_states().unwrap().len(), 2);
    let of = |name| circuit(&t.storage, name).unwrap().state;
    assert_eq!(of("trigger-a"), CircuitState::Closed);
    assert_eq!(of("trigger-b"), CircuitState::Open);
}

#[test]
fn set_and_get_daemon_state_round_trips() {
    let t = fresh();
    t.storage
        .set_daemon_state("last_tick", "2026-03-08T10:00:00Z")
        .unwrap();
    let value = t.storage.get_daemon_state("last_tick").unwrap();
    assert_eq!(value.as_deref(), Some("2026-03-08T10:00:00Z"));
}

#[test]
fn set_daemon_state_overwrites_an_existing_key() {
    let t = fresh();
    t.storage.set_daemon_state("running", "true").unwrap();
    t.storage.set_daemon_state("running", "false").unwrap();
    let value = t.storage.get_daemon_state("running").unwrap();
    assert_eq!(value.as_deref(), Some("false"));
}

#[test]
fn get_daemon_state_returns_nothing_for_a_missing_key() {
    let t = fresh();
    assert_eq!(t.storage.get_daemon_state("non-existent").unwrap(), None);
}

/// `digest_state` is left out with `getTableNames`; the three live tables are checked.
#[test]
fn creates_the_phase_18_tables() {
    let t = fresh();
    let tables = tables(&t.file);
    for name in [
        "notification_buffer",
        "notification_history",
        "trigger_fire_history",
    ] {
        assert!(tables.iter().any(|t| t == name), "{name}");
    }
}

#[test]
fn insert_notification_buffer_persists_a_row() {
    let t = fresh();
    let now = date_now();
    t.storage
        .insert_notification_buffer(&BufferInsert {
            message: "Budget at 80%".into(),
            action_hint: Some("Run: strata daemon budget reset".into()),
            source_event: Some("daemon:budget_warning".into()),
            ..buffered(UrgencyLevel::Medium, "Budget warning", now)
        })
        .unwrap();
    let rows = t.storage.get_buffered_notifications().unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].urgency, UrgencyLevel::Medium);
    assert_eq!(rows[0].title, JsString::from("Budget warning"));
    assert_eq!(rows[0].message, JsString::from("Budget at 80%"));
    assert_eq!(
        rows[0].action_hint,
        Some("Run: strata daemon budget reset".into())
    );
    assert_eq!(
        rows[0].source_event.as_deref(),
        Some("daemon:budget_warning")
    );
    assert_eq!(rows[0].created_at, now);
}

#[test]
fn clear_notification_buffer_removes_all_rows() {
    let t = fresh();
    for (urgency, title) in [
        (UrgencyLevel::Low, "Test 1"),
        (UrgencyLevel::High, "Test 2"),
    ] {
        t.storage
            .insert_notification_buffer(&buffered(urgency, title, date_now()))
            .unwrap();
    }
    t.storage.clear_notification_buffer().unwrap();
    assert!(t.storage.get_buffered_notifications().unwrap().is_empty());
}

#[test]
fn notification_buffer_drops_oldest_low_urgency_and_never_high_or_critical() {
    let t = fresh();
    let add = |urgency, title: &str, at| {
        t.storage
            .insert_notification_buffer(&buffered(urgency, title, at))
            .unwrap();
    };
    for i in 0..3 {
        add(
            UrgencyLevel::Low,
            &format!("Low {i}"),
            date_now() + f64::from(i),
        );
    }
    add(UrgencyLevel::High, "High 1", date_now() + 10.0);
    add(UrgencyLevel::Critical, "Critical 1", date_now() + 20.0);
    t.storage
        .prune_notification_buffer(3.0, &[UrgencyLevel::High, UrgencyLevel::Critical])
        .unwrap();
    let remaining = t.storage.get_buffered_notifications().unwrap();
    assert_eq!(remaining.len(), 3);
    assert!(remaining.iter().any(|r| r.urgency == UrgencyLevel::High));
    assert!(
        remaining
            .iter()
            .any(|r| r.urgency == UrgencyLevel::Critical)
    );
}

#[test]
fn notification_history_is_returned_newest_first() {
    let t = fresh();
    let now = date_now();
    for entry in [
        notification(
            UrgencyLevel::Low,
            "Task complete",
            &["dashboard"],
            now - 1000.0,
        ),
        notification(
            UrgencyLevel::High,
            "Budget exceeded",
            &["chat", "dashboard"],
            now,
        ),
    ] {
        t.storage.insert_notification_history(&entry).unwrap();
    }
    let history = t.storage.get_notification_history(10.0, None).unwrap();
    assert_eq!(history.len(), 2);
    assert_eq!(history[0].title, JsString::from("Budget exceeded"));
    assert_eq!(history[0].delivered_to, ["chat", "dashboard"]);
    assert_eq!(history[1].title, JsString::from("Task complete"));
}

#[test]
fn get_notification_history_respects_the_level_filter() {
    let t = fresh();
    let now = date_now();
    for entry in [
        notification(UrgencyLevel::Low, "Low entry", &["dashboard"], now),
        notification(UrgencyLevel::High, "High entry", &["chat"], now + 1.0),
    ] {
        t.storage.insert_notification_history(&entry).unwrap();
    }
    let high = t
        .storage
        .get_notification_history(10.0, Some(UrgencyLevel::High))
        .unwrap();
    assert_eq!(high.len(), 1);
    assert_eq!(high[0].title, JsString::from("High entry"));
}

#[test]
fn trigger_fire_history_is_per_trigger_newest_first_with_a_limit() {
    let t = fresh();
    let now = date_now();
    for i in 0..5 {
        let result = if i % 2 == 0 {
            TriggerFireResult::Success
        } else {
            TriggerFireResult::Failure
        };
        t.storage
            .insert_trigger_fire_history(&TriggerFireInsert {
                duration_ms: Some(f64::from(100 + i * 10)),
                task_id: Some(format!("task-{i}")),
                ..fire("daily-check", result, now + f64::from(i) * 1000.0)
            })
            .unwrap();
    }
    t.storage
        .insert_trigger_fire_history(&fire(
            "morning-scan",
            TriggerFireResult::Success,
            now + 10_000.0,
        ))
        .unwrap();
    let daily = t
        .storage
        .get_trigger_fire_history("daily-check", 3.0)
        .unwrap();
    assert_eq!(daily.len(), 3);
    assert!(daily[0].timestamp > daily[1].timestamp);
    assert_eq!(daily[0].result, TriggerFireResult::Success);
    assert_eq!(daily[1].result, TriggerFireResult::Failure);
}

fn fired(storage: &DaemonStorage, trigger: &str) -> Vec<f64> {
    storage
        .get_trigger_fire_history(trigger, 100.0)
        .unwrap()
        .iter()
        .map(|e| e.timestamp)
        .collect()
}

use TriggerFireResult::{Failure, Success};

fn insert_fires(storage: &DaemonStorage, fires: &[(&str, TriggerFireResult, f64)]) {
    for (trigger, result, at) in fires {
        storage
            .insert_trigger_fire_history(&fire(trigger, *result, *at))
            .unwrap();
    }
}

#[test]
fn prune_by_age_deletes_entries_older_than_the_retention() {
    let t = fresh();
    let now = date_now();
    insert_fires(
        &t.storage,
        &[
            ("old-trigger", Success, now - 2.0 * DAY),
            ("old-trigger", Failure, now - 3.0 * DAY),
            ("old-trigger", Success, now - 1000.0),
        ],
    );
    assert_eq!(
        t.storage.prune_trigger_fire_history_by_age(DAY).unwrap(),
        2.0
    );
    assert_eq!(fired(&t.storage, "old-trigger"), [now - 1000.0]);
}

#[test]
fn prune_by_age_keeps_entries_newer_than_the_cutoff() {
    let t = fresh();
    let now = date_now();
    insert_fires(
        &t.storage,
        &[
            ("fresh", Success, now - 1000.0),
            ("fresh", Success, now - 2000.0),
        ],
    );
    assert_eq!(
        t.storage.prune_trigger_fire_history_by_age(DAY).unwrap(),
        0.0
    );
    assert_eq!(fired(&t.storage, "fresh").len(), 2);
}

#[test]
fn prune_by_age_returns_the_count_of_deleted_entries() {
    let t = fresh();
    let hour = 3_600_000.0;
    let old = ("count-test", Success, date_now() - 2.0 * hour);
    insert_fires(&t.storage, &[old; 5]);
    assert_eq!(
        t.storage.prune_trigger_fire_history_by_age(hour).unwrap(),
        5.0
    );
}

#[test]
fn prune_by_age_returns_0_when_there_is_nothing_to_prune() {
    let t = fresh();
    assert_eq!(
        t.storage.prune_trigger_fire_history_by_age(DAY).unwrap(),
        0.0
    );
}

#[test]
fn prune_by_age_deletes_across_all_triggers_in_one_call() {
    let t = fresh();
    let now = date_now();
    insert_fires(
        &t.storage,
        &[
            ("trigger-a", Success, now - 2.0 * DAY),
            ("trigger-b", Failure, now - 3.0 * DAY),
            ("trigger-c", Success, now - 5.0 * DAY),
            ("trigger-a", Success, now - 1000.0),
        ],
    );
    assert_eq!(
        t.storage.prune_trigger_fire_history_by_age(DAY).unwrap(),
        3.0
    );
    assert_eq!(fired(&t.storage, "trigger-a").len(), 1);
    assert!(fired(&t.storage, "trigger-b").is_empty());
    assert!(fired(&t.storage, "trigger-c").is_empty());
}

#[test]
fn digest_state_get_and_set_work_through_daemon_state() {
    let t = fresh();
    let s = &t.storage;
    s.set_daemon_state("digest:last_sent", &date_now().to_string())
        .unwrap();
    s.set_daemon_state("digest:trigger_count", "15").unwrap();
    s.set_daemon_state("digest:task_count", "8").unwrap();
    let get = |key| s.get_daemon_state(key).unwrap();
    assert!(get("digest:last_sent").is_some());
    assert_eq!(get("digest:trigger_count").as_deref(), Some("15"));
    assert_eq!(get("digest:task_count").as_deref(), Some("8"));
}

fn setting(storage: &DaemonStorage, key: &str, scope: Option<&str>) -> Option<String> {
    storage.get_settings_override(key, scope).unwrap()
}

fn set(storage: &DaemonStorage, key: &str, value: &str, scope: Option<&str>) {
    storage.set_settings_override(key, value, scope).unwrap();
}

#[test]
fn settings_override_round_trips_a_value() {
    let t = fresh();
    set(&t.storage, "rate_limit_messages_per_minute", "30", None);
    let value = setting(&t.storage, "rate_limit_messages_per_minute", None);
    assert_eq!(value.as_deref(), Some("30"));
}

#[test]
fn get_settings_override_returns_nothing_for_an_unset_key() {
    let t = fresh();
    assert_eq!(setting(&t.storage, "never_written", None), None);
}

#[test]
fn set_settings_override_overwrites_the_same_key_and_scope() {
    let t = fresh();
    set(&t.storage, "rate_limit_tokens_per_day", "1000", None);
    set(&t.storage, "rate_limit_tokens_per_day", "5000", None);
    let value = setting(&t.storage, "rate_limit_tokens_per_day", None);
    assert_eq!(value.as_deref(), Some("5000"));
}

#[test]
fn settings_override_defaults_to_the_global_scope() {
    let t = fresh();
    set(&t.storage, "voice_language", "en", None);
    let global = setting(&t.storage, "voice_language", Some("global"));
    assert_eq!(global.as_deref(), Some("en"));
    assert_eq!(
        setting(&t.storage, "voice_language", None).as_deref(),
        Some("en")
    );
}

#[test]
fn settings_override_isolates_values_per_scope() {
    let t = fresh();
    set(&t.storage, "voice_enabled", "true", Some("chat-alice"));
    set(&t.storage, "voice_enabled", "false", Some("chat-bob"));
    let get = |scope| setting(&t.storage, "voice_enabled", scope);
    assert_eq!(get(Some("chat-alice")).as_deref(), Some("true"));
    assert_eq!(get(Some("chat-bob")).as_deref(), Some("false"));
    assert_eq!(get(Some("chat-carol")), None);
    assert_eq!(get(None), None);
}

#[test]
fn overwriting_one_scope_does_not_affect_another() {
    let t = fresh();
    set(&t.storage, "voice_speed", "1.0", Some("chat-alice"));
    set(&t.storage, "voice_speed", "1.5", Some("chat-bob"));
    set(&t.storage, "voice_speed", "2.0", Some("chat-alice"));
    let get = |scope| setting(&t.storage, "voice_speed", Some(scope));
    assert_eq!(get("chat-alice").as_deref(), Some("2.0"));
    assert_eq!(get("chat-bob").as_deref(), Some("1.5"));
}

#[test]
fn settings_overrides_persist_across_close_and_reopen() {
    let t = fresh();
    set(&t.storage, "rate_limit_messages_per_minute", "42", None);
    set(&t.storage, "rate_limit_tokens_per_day", "123456", None);
    set(&t.storage, "voice_enabled", "true", Some("chat-alice"));
    set(&t.storage, "voice_language", "tr", Some("chat-alice"));
    t.storage.close().unwrap();
    let second = storage_at(&t.dir, &t.file);
    second.initialize().unwrap();
    let get = |key, scope| setting(&second, key, scope);
    assert_eq!(
        get("rate_limit_messages_per_minute", None).as_deref(),
        Some("42")
    );
    assert_eq!(
        get("rate_limit_tokens_per_day", None).as_deref(),
        Some("123456")
    );
    assert_eq!(
        get("voice_enabled", Some("chat-alice")).as_deref(),
        Some("true")
    );
    assert_eq!(
        get("voice_language", Some("chat-alice")).as_deref(),
        Some("tr")
    );
    assert_eq!(get("voice_enabled", None), None);
    second.close().unwrap();
}

fn reservation(
    id: &str,
    source: &str,
    estimate_usd: f64,
    created_at: f64,
) -> BudgetReservationUpsert {
    BudgetReservationUpsert {
        id: id.into(),
        source: source.into(),
        estimate_usd,
        owner_pid: 1.0,
        created_at,
        ..Default::default()
    }
}

#[test]
fn a_reservation_round_trips_is_charged_and_survives_a_restart() {
    let t = fresh();
    t.storage
        .upsert_budget_reservation(&BudgetReservationUpsert {
            source_id: Some("task-7".into()),
            owner_pid: 4242.0,
            ..reservation("res-1", "daemon", 0.6, 1000.0)
        })
        .unwrap();
    t.storage
        .charge_budget_reservation("res-1", 0.25, 2000.0)
        .unwrap();
    t.storage.close().unwrap();
    let second = storage_at(&t.dir, &t.file);
    second.initialize().unwrap();
    assert_eq!(
        second.list_budget_reservations().unwrap(),
        [BudgetReservation {
            id: "res-1".into(),
            source: "daemon".into(),
            source_id: Some("task-7".into()),
            estimate_usd: 0.6,
            charged_usd: 0.25,
            owner_host: None,
            claim_seq: Some(1.0),
            owner_pid: 4242.0,
            owner_generation: None,
            created_at: 1000.0,
            last_activity_at: Some(2000.0),
            reconciled_at: None,
        }]
    );
    second.delete_budget_reservation("res-1").unwrap();
    assert!(second.list_budget_reservations().unwrap().is_empty());
    second.close().unwrap();
}

#[test]
fn upserting_the_same_id_updates_it_and_rows_are_oldest_first() {
    let t = fresh();
    for row in [
        reservation("b", "agent", 1.0, 200.0),
        reservation("a", "daemon", 2.0, 100.0),
        BudgetReservationUpsert {
            charged_usd: 0.5,
            last_activity_at: Some(300.0),
            ..reservation("b", "agent", 1.0, 200.0)
        },
    ] {
        t.storage.upsert_budget_reservation(&row).unwrap();
    }
    let rows = t.storage.list_budget_reservations().unwrap();
    let ids: Vec<_> = rows.iter().map(|r| r.id.as_str()).collect();
    assert_eq!(ids, ["a", "b"]);
    assert_eq!(rows[1].charged_usd, 0.5);
    assert_eq!(rows[1].last_activity_at, Some(300.0));
    assert_eq!(rows[1].source_id, None);
}

fn sourced(cost_usd: f64, timestamp: f64, source: &str) -> SourcedBudgetEntry {
    SourcedBudgetEntry {
        cost_usd,
        timestamp,
        source: source.into(),
        ..Default::default()
    }
}

fn total(total_usd: f64, entries: f64) -> BudgetTotal {
    BudgetTotal { total_usd, entries }
}

#[test]
fn answers_for_one_task_and_one_campaign_and_says_when_nothing_was_attributed() {
    let t = fresh();
    let s = &t.storage;
    s.migrate_budget_source().unwrap();
    for entry in [
        SourcedBudgetEntry {
            task_id: Some("task_1".into()),
            campaign_id: Some("camp_1".into()),
            ..sourced(0.4, date_now(), "daemon")
        },
        SourcedBudgetEntry {
            agent_id: Some("alice".into()),
            task_id: Some("task_2".into()),
            campaign_id: Some("camp_1".into()),
            ..sourced(0.25, date_now(), "agent")
        },
        sourced(1.0, date_now(), "chat"),
    ] {
        s.insert_budget_entry_with_source(&entry).unwrap();
    }
    assert_eq!(s.sum_budget_for_task("task_1").unwrap(), total(0.4, 1.0));
    let camp = s.sum_budget_for_campaign("camp_1").unwrap();
    assert_eq!(camp.entries, 2.0);
    assert!((camp.total_usd - 0.65).abs() < 5e-7);
    assert_eq!(
        s.sum_budget_for_task("task_never").unwrap(),
        total(0.0, 0.0)
    );
    assert_eq!(
        s.sum_budget_for_campaign("camp_never").unwrap(),
        total(0.0, 0.0)
    );
    assert!((s.sum_budget_since(0.0).unwrap() - 1.65).abs() < 5e-7);
}

#[test]
fn adds_the_columns_to_a_database_written_before_them() {
    let t = fresh();
    t.storage.migrate_budget_source().unwrap();
    t.storage
        .insert_budget_entry_with_source(&SourcedBudgetEntry {
            task_id: Some("task_old".into()),
            ..sourced(0.5, 1.0, "daemon")
        })
        .unwrap();
    t.storage.close().unwrap();
    let second = storage_at(&t.dir, &t.file);
    second.initialize().unwrap();
    second.migrate_budget_source().unwrap();
    assert_eq!(
        second.sum_budget_for_task("task_old").unwrap(),
        total(0.5, 1.0)
    );
    second.close().unwrap();
}

#[test]
fn an_unknown_arrival_stays_unknown_for_the_same_incarnation_and_a_new_one_is_stamped() {
    let t = fresh();
    exec(
        &t.file,
        &format!(
            "INSERT INTO budget_owners (owner_host, owner_pid, owner_generation, heartbeat_at, registered_at) VALUES ('some-host', 7777, 'gen-a', {}, NULL)",
            date_now() - 60_000.0
        ),
    );
    let owner = || {
        let all = t.storage.list_budget_owners().unwrap();
        all.into_iter().find(|r| r.owner_pid == 7777.0).unwrap()
    };
    t.storage
        .touch_budget_owner(7777.0, "gen-a", date_now(), Some("some-host"))
        .unwrap();
    assert_eq!(owner().registered_at, None);
    assert_eq!(owner().owner_host.as_deref(), Some("some-host"));
    let now = date_now();
    t.storage
        .touch_budget_owner(7777.0, "gen-b", now, Some("some-host"))
        .unwrap();
    assert_eq!(owner().registered_at, Some(now));
}

const PID_KEYED: &str = "CREATE TABLE budget_owners (owner_pid INTEGER PRIMARY KEY, owner_generation TEXT NOT NULL, heartbeat_at INTEGER NOT NULL)";
const V2_SHAPE: &str = "CREATE TABLE budget_owners_v2 (owner_host TEXT NOT NULL DEFAULT '', owner_pid INTEGER NOT NULL, owner_generation TEXT NOT NULL, heartbeat_at INTEGER NOT NULL, registered_seq INTEGER, registered_at INTEGER, PRIMARY KEY (owner_host, owner_pid))";
const OWNER_TABLES: &str =
    "SELECT name FROM sqlite_master WHERE type = 'table' AND name LIKE 'budget_owners%'";

fn legacy_owner(file: &str, generation: &str) {
    exec(file, PID_KEYED);
    exec(
        file,
        &format!(
            "INSERT INTO budget_owners VALUES (4242, '{generation}', {})",
            date_now()
        ),
    );
}

#[test]
fn opens_a_database_left_mid_rebuild_and_keeps_the_row() {
    let t = unopened();
    legacy_owner(&t.file, "legacy-gen");
    exec(&t.file, V2_SHAPE);
    t.storage.initialize().unwrap();
    let rows = t.storage.list_budget_owners().unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].owner_pid, 4242.0);
    assert_eq!(rows[0].owner_generation, "legacy-gen");
    assert_eq!(rows[0].owner_host, None);
    let info = query(&t.file, "PRAGMA table_info(budget_owners)");
    let host = info
        .iter()
        .find(|c| c.get("name").and_then(|v| v.as_str()) == Some(&"owner_host".into()))
        .unwrap();
    assert!(host.get("pk").and_then(Value::as_number).unwrap() > 0.0);
}

#[test]
fn two_initializers_on_one_database_both_get_the_migrated_table() {
    let t = unopened();
    legacy_owner(&t.file, "legacy-gen");
    let second = storage_at(&t.dir, &t.file);
    t.storage.initialize().unwrap();
    second.initialize().unwrap();
    for storage in [&t.storage, &second] {
        assert_eq!(storage.list_budget_owners().unwrap().len(), 1);
    }
    assert_eq!(column(&t.file, OWNER_TABLES, "name"), ["budget_owners"]);
    second.close().unwrap();
}

#[test]
fn keeps_a_row_that_exists_only_in_the_leftover_copy() {
    let t = unopened();
    legacy_owner(&t.file, "original-gen");
    exec(&t.file, V2_SHAPE);
    exec(
        &t.file,
        &format!(
            "INSERT INTO budget_owners_v2 VALUES ('other-host', 999, 'only-in-copy', {}, NULL, NULL)",
            date_now()
        ),
    );
    t.storage.initialize().unwrap();
    let owners = t.storage.list_budget_owners().unwrap();
    assert_eq!(owners.len(), 2);
    let of = |pid: f64| owners.iter().find(|o| o.owner_pid == pid).unwrap();
    assert_eq!(of(4242.0).owner_generation, "original-gen");
    assert_eq!(of(999.0).owner_generation, "only-in-copy");
    assert_eq!(of(999.0).owner_host.as_deref(), Some("other-host"));
    assert_eq!(column(&t.file, OWNER_TABLES, "name"), ["budget_owners"]);
}

#[test]
fn salvages_the_rows_when_the_crash_landed_after_the_original_was_dropped() {
    let t = unopened();
    exec(&t.file, V2_SHAPE);
    exec(
        &t.file,
        &format!(
            "INSERT INTO budget_owners_v2 VALUES ('', 4242, 'survivor-gen', {}, 7, 12345)",
            date_now()
        ),
    );
    t.storage.initialize().unwrap();
    let owners = t.storage.list_budget_owners().unwrap();
    assert_eq!(owners.len(), 1);
    assert_eq!(owners[0].owner_pid, 4242.0);
    assert_eq!(owners[0].owner_generation, "survivor-gen");
    assert_eq!(owners[0].registered_seq, Some(7.0));
    assert_eq!(owners[0].registered_at, Some(12_345.0));
    assert_eq!(column(&t.file, OWNER_TABLES, "name"), ["budget_owners"]);
}

#[test]
fn prefers_the_live_registry_over_the_stale_snapshot() {
    let t = unopened();
    legacy_owner(&t.file, "current-gen");
    exec(&t.file, V2_SHAPE);
    exec(
        &t.file,
        &format!(
            "INSERT INTO budget_owners_v2 VALUES ('', 4242, 'superseded-gen', {}, NULL, NULL)",
            date_now() - 60_000.0
        ),
    );
    t.storage.initialize().unwrap();
    let owners = t.storage.list_budget_owners().unwrap();
    assert_eq!(owners.len(), 1);
    assert_eq!(owners[0].owner_generation, "current-gen");
}

#[test]
fn leaves_nothing_to_reconcile_after_a_successful_rebuild() {
    let t = unopened();
    legacy_owner(&t.file, "legacy-gen");
    t.storage.initialize().unwrap();
    assert_eq!(column(&t.file, OWNER_TABLES, "name"), ["budget_owners"]);
    let staging = t
        .storage
        .db()
        .with(&t.storage.get_database().unwrap(), |c| {
            sb_sqlite::all(
                c,
                "SELECT name FROM temp.sqlite_master WHERE name LIKE 'owner_key_rebuild%'",
                &[],
            )
        })
        .unwrap();
    assert!(staging.is_empty());
}

#[test]
fn prunes_old_ledger_rows_and_keeps_recent_live_and_campaign_ones() {
    let t = fresh();
    let s = &t.storage;
    s.migrate_budget_source().unwrap();
    let now = date_now();
    let old = now - 200.0 * DAY;
    for (title, at) in [("old", old), ("new", now)] {
        s.insert_notification_history(&notification(UrgencyLevel::Low, title, &[], at))
            .unwrap();
    }
    for (id, at, status) in [
        ("old-done", old, "completed"),
        ("old-proposed", old, "proposed"),
        ("old-running", old, "executing"),
        ("new-done", now, "completed"),
    ] {
        exec(
            &t.file,
            &format!(
                "INSERT INTO deployment_log (id, proposed_at, status) VALUES ('{id}', {at}, '{status}')"
            ),
        );
    }
    for entry in [
        sourced(1.0, old, "daemon"),
        SourcedBudgetEntry {
            campaign_id: Some("camp-1".into()),
            ..sourced(2.0, old, "daemon")
        },
        sourced(3.0, now, "daemon"),
    ] {
        s.insert_budget_entry_with_source(&entry).unwrap();
    }
    let pruned = s
        .prune_ledgers(LedgerRetention {
            notification_retention_ms: 30.0 * DAY,
            deployment_retention_ms: 90.0 * DAY,
            budget_retention_ms: 90.0 * DAY,
            now: Some(now),
        })
        .unwrap();
    assert_eq!(
        pruned,
        PrunedLedgers {
            notifications: 1.0,
            deployments: 2.0,
            budget_entries: 1.0,
        }
    );
    assert_eq!(titles(s), [JsString::from("new")]);
    let deployments = column(&t.file, "SELECT id FROM deployment_log ORDER BY id", "id");
    assert_eq!(deployments, ["new-done", "old-running"]);
    assert_eq!(
        s.sum_budget_for_campaign("camp-1").unwrap(),
        total(2.0, 1.0)
    );
    assert_eq!(s.sum_budget_since(0.0).unwrap(), 5.0);
}
