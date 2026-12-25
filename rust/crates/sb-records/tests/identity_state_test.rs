//! The cases of `src/identity/identity-state.test.ts`.

// Helpers of a test file are test code, which may unwrap.
#![allow(clippy::unwrap_used)]

mod common;
mod rec1_common;

use common::TempDir;
use rec1_common::db;
use sb_js::JsString;
use sb_records::host::test_hooks::set_now;
use sb_records::identity::identity_state::IdentityStateManager;

fn open(dir: &TempDir, name: Option<&str>) -> IdentityStateManager {
    let mut manager =
        IdentityStateManager::new(db(), dir.join("identity.db"), name.map(str::to_owned))
            .with_strada_home(dir.join("home"));
    manager.initialize().unwrap();
    manager
}

fn booted(dir: &TempDir) -> IdentityStateManager {
    let mut manager = open(dir, None);
    manager.record_boot().unwrap();
    manager
}

#[test]
fn first_boot_generates_uuid_and_counts_one_boot() {
    let dir = TempDir::new();
    let mut manager = booted(&dir);
    let state = manager.get_state();
    let groups: Vec<&str> = state.agent_uuid.split('-').collect();
    let lengths: Vec<usize> = groups.iter().map(|g| sb_js::len16(g)).collect();
    assert_eq!(lengths, [8, 4, 4, 4, 12]);
    assert!(
        groups
            .concat()
            .chars()
            .all(|c| "0123456789abcdef".contains(c))
    );
    assert_eq!(state.boot_count, 1.0);
    assert!(state.first_boot_ts > 0.0);
    assert!(!state.clean_shutdown);
    manager.close().unwrap();
}

#[test]
fn second_boot_preserves_uuid_and_increments_boot_count() {
    let dir = TempDir::new();
    let mut first = booted(&dir);
    let one = first.get_state();
    first.record_shutdown().unwrap();
    first.close().unwrap();
    let mut second = booted(&dir);
    let two = second.get_state();
    assert_eq!(two.agent_uuid, one.agent_uuid);
    assert_eq!(two.boot_count, 2.0);
    assert_eq!(two.first_boot_ts, one.first_boot_ts);
    second.close().unwrap();
}

#[test]
fn update_uptime_accumulates() {
    let dir = TempDir::new();
    let mut manager = booted(&dir);
    manager.update_uptime(1000.0);
    manager.update_uptime(2000.0);
    assert_eq!(manager.get_state().cumulative_uptime_ms, 3000.0);
    manager.close().unwrap();
}

#[test]
fn record_activity_updates_last_activity_to_now() {
    let dir = TempDir::new();
    let mut manager = booted(&dir);
    let before = sb_rt::date_now();
    manager.record_activity();
    let after = sb_rt::date_now();
    let at = manager.get_state().last_activity_ts;
    assert!(at >= before && at <= after);
    manager.close().unwrap();
}

#[test]
fn increment_messages_and_tasks_increment_their_counters() {
    let dir = TempDir::new();
    let mut manager = booted(&dir);
    manager.increment_messages();
    manager.increment_messages();
    manager.increment_tasks();
    let state = manager.get_state();
    assert_eq!(state.total_messages, 2.0);
    assert_eq!(state.total_tasks, 1.0);
    manager.close().unwrap();
}

#[test]
fn record_shutdown_sets_clean_shutdown_and_flushes_uptime() {
    let dir = TempDir::new();
    let mut manager = booted(&dir);
    manager.update_uptime(500.0);
    manager.record_shutdown().unwrap();
    let state = manager.get_state();
    assert!(state.clean_shutdown);
    assert!(state.cumulative_uptime_ms >= 500.0);
    manager.close().unwrap();
}

#[test]
fn all_state_persists_across_close_and_reopen() {
    let dir = TempDir::new();
    let mut first = booted(&dir);
    first.update_uptime(5000.0);
    first.increment_messages();
    first.increment_messages();
    first.increment_tasks();
    first.set_project_context("/projects/MyGame");
    first.record_shutdown().unwrap();
    let one = first.get_state();
    first.close().unwrap();
    let mut second = open(&dir, None);
    let two = second.get_state();
    assert_eq!(two.agent_uuid, one.agent_uuid);
    assert_eq!(two.first_boot_ts, one.first_boot_ts);
    assert!(two.cumulative_uptime_ms >= 5000.0);
    assert_eq!(two.total_messages, 2.0);
    assert_eq!(two.total_tasks, 1.0);
    assert_eq!(two.project_context, JsString::from("/projects/MyGame"));
    assert!(two.clean_shutdown);
    second.close().unwrap();
}

#[test]
fn agent_name_defaults_to_strada_brain_and_respects_the_constructor_param() {
    let dir = TempDir::new();
    let mut manager = booted(&dir);
    assert_eq!(manager.get_state().agent_name, "Strada Brain");
    manager.close().unwrap();
    let custom = TempDir::new();
    let mut manager = open(&custom, Some("MyBot"));
    manager.record_boot().unwrap();
    assert_eq!(manager.get_state().agent_name, "MyBot");
    manager.close().unwrap();
}

#[test]
fn counts_a_sessions_uptime_once_across_periodic_updates_and_shutdown() {
    // Date.UTC(2026, 0, 1, 12, 0, 0)
    let t0 = 1_767_268_800_000.0;
    set_now(Some(t0));
    let dir = TempDir::new();
    let mut manager = booted(&dir);
    set_now(Some(t0 + 600_000.0));
    manager.update_uptime(600_000.0);
    set_now(Some(t0 + 630_000.0));
    manager.record_shutdown().unwrap();
    assert_eq!(manager.get_state().cumulative_uptime_ms, 630_000.0);
    manager.close().unwrap();
    set_now(None);
}

#[test]
fn was_crash_is_true_only_after_a_boot_without_shutdown() {
    let dir = TempDir::new();
    booted(&dir).close().unwrap();
    let mut second = booted(&dir);
    assert!(second.was_crash());
    second.record_shutdown().unwrap();
    second.close().unwrap();
    let mut third = booted(&dir);
    assert!(!third.was_crash());
    third.close().unwrap();
}

/// The original reads a value with `?? <default>`, so a NULL counts as a key that is not there.
/// Its own table refuses NULL; one made without that constraint does not.
#[test]
fn a_null_value_reads_as_the_default_of_its_key() {
    let dir = TempDir::new();
    let file = sb_sqlite::open_database(&dir.join("identity.db")).unwrap();
    sb_sqlite::exec(
        &file,
        "CREATE TABLE identity_state (key TEXT PRIMARY KEY, value TEXT, updated_at TEXT);
         INSERT INTO identity_state (key, value) VALUES
         ('agent_uuid', 'u'), ('agent_name', NULL), ('boot_count', NULL), ('total_messages', NULL)",
    )
    .unwrap();
    drop(file);
    let mut manager = open(&dir, None);
    let state = manager.get_state();
    assert_eq!(state.agent_uuid, "u");
    assert_eq!(state.agent_name, "Strada Brain");
    assert_eq!(state.boot_count, 0.0);
    manager.increment_messages();
    assert_eq!(manager.get_state().total_messages, 1.0);
    manager.close().unwrap();
}
