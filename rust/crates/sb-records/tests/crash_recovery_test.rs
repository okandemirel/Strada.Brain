//! The cases of `src/identity/crash-recovery.test.ts`.

// Helpers of a test file are test code, which may unwrap.
#![allow(clippy::unwrap_used)]

mod common;
mod rec1_common;

use common::TempDir;
use rec1_common::db;
use sb_contracts::goals::types::{GoalNode, GoalNodes, GoalStatus, GoalTree};
use sb_records::host::test_hooks::set_now;
use sb_records::identity::crash_recovery::{build_crash_recovery_context, format_downtime};
use sb_records::identity::identity_state::{IdentityState, IdentityStateManager};

fn identity(last_activity_ts: f64, clean_shutdown: bool) -> IdentityState {
    IdentityState {
        agent_uuid: "550e8400-e29b-41d4-a716-446655440000".into(),
        agent_name: "Strada Brain".into(),
        first_boot_ts: 1_709_856_000_000.0,
        boot_count: 5.0,
        cumulative_uptime_ms: 5_580_000.0,
        last_activity_ts,
        total_messages: 42.0,
        total_tasks: 10.0,
        project_context: "/projects/MyGame".into(),
        clean_shutdown,
        previous_session_activity_ts: None,
    }
}

fn tree(description: &str) -> GoalTree {
    let root = "goal_test_root";
    let mut nodes = GoalNodes::new();
    nodes.set(
        root.into(),
        GoalNode {
            id: root.into(),
            parent_id: None,
            task: description.into(),
            depends_on: Vec::new(),
            depth: 0.0,
            status: GoalStatus::Executing,
            result: None,
            error: None,
            created_at: sb_rt::date_now() - 600_000.0,
            updated_at: sb_rt::date_now() - 300_000.0,
            started_at: None,
            completed_at: None,
            retry_count: None,
            redecomposition_count: None,
            review_status: None,
            review_iterations: None,
        },
    );
    GoalTree {
        root_id: root.into(),
        session_id: "session-1".into(),
        task_description: description.into(),
        nodes,
        created_at: sb_rt::date_now() - 600_000.0,
        plan_summary: None,
    }
}

#[test]
fn returns_the_context_with_identity_state_and_interrupted_trees() {
    let state = identity(sb_rt::date_now() - 300_000.0, false);
    let trees = vec![tree("Build player system"), tree("Setup inventory")];
    let result = build_crash_recovery_context(true, &state, Some(trees)).unwrap();
    assert!(result.was_crash);
    assert!(result.downtime_ms >= 280_000.0 && result.downtime_ms <= 320_000.0);
    assert_eq!(result.last_activity_ts, state.last_activity_ts);
    assert_eq!(result.boot_count, 5.0);
    assert_eq!(result.interrupted_trees.len(), 2);
}

#[test]
fn returns_null_when_was_crash_is_false() {
    let state = identity(1_709_942_400_000.0, true);
    assert_eq!(
        build_crash_recovery_context(false, &state, Some(Vec::new())),
        None
    );
}

#[test]
fn returns_empty_interrupted_trees_when_there_are_none() {
    let state = identity(1_709_942_400_000.0, false);
    let result = build_crash_recovery_context(true, &state, Some(Vec::new())).unwrap();
    assert!(result.was_crash);
    assert!(result.interrupted_trees.is_empty());
    assert!(result.interrupted_trees_measured);
}

#[test]
fn marks_the_tree_count_unmeasured_when_detection_did_not_run() {
    let state = identity(1_709_942_400_000.0, false);
    let result = build_crash_recovery_context(true, &state, None).unwrap();
    assert!(result.interrupted_trees.is_empty());
    assert!(!result.interrupted_trees_measured);
}

macro_rules! downtime {
    ($($name:ident: $ms:literal => $text:literal,)*) => {$(
        #[test]
        fn $name() {
            assert_eq!(format_downtime($ms), $text);
        }
    )*};
}

downtime! {
    formats_300000ms_as_5_minutes: 300_000.0 => "5 minutes",
    formats_7200000ms_as_2_hours_0_minutes: 7_200_000.0 => "2 hours 0 minutes",
    formats_30000ms_as_less_than_a_minute: 30_000.0 => "less than a minute",
    formats_0ms_as_less_than_a_minute: 0.0 => "less than a minute",
    formats_60000ms_as_1_minute: 60_000.0 => "1 minute",
    formats_3600000ms_as_1_hour_0_minutes: 3_600_000.0 => "1 hour 0 minutes",
    formats_86400000ms_as_1_day_0_hours: 86_400_000.0 => "1 day 0 hours",
    formats_90060000ms_as_1_day_1_hour: 90_060_000.0 => "1 day 1 hour",
    formats_180000000ms_as_2_days_2_hours: 180_000_000.0 => "2 days 2 hours",
}

#[test]
fn reports_the_time_since_the_previous_sessions_last_activity() {
    let dir = TempDir::new();
    let manager = || {
        let mut manager = IdentityStateManager::new(db(), dir.join("identity.db"), None)
            .with_strada_home(dir.join("home"));
        manager.initialize().unwrap();
        manager
    };
    // Date.UTC(2026, 0, 1, 12, 0, 0)
    let t0 = 1_767_268_800_000.0;
    set_now(Some(t0));
    let mut before = manager();
    before.record_boot().unwrap();
    before.record_activity();
    before.flush().unwrap();
    before.close().unwrap(); // no record_shutdown: a crash
    set_now(Some(t0 + 5.0 * 3_600_000.0));
    let mut after = manager();
    after.record_boot().unwrap();
    let context =
        build_crash_recovery_context(after.was_crash(), &after.get_state(), Some(Vec::new()));
    after.close().unwrap();
    set_now(None);
    let context = context.unwrap();
    assert!(context.downtime_ms >= 5.0 * 3_600_000.0);
    assert_eq!(context.last_activity_ts, t0);
    assert_eq!(format_downtime(context.downtime_ms), "5 hours 0 minutes");
}
