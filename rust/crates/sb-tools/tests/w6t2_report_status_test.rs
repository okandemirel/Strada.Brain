//! `agent-status.test.ts`, `learning-stats.test.ts` and `introspection-helpers.test.ts`.

#![allow(clippy::unwrap_used)]

#[path = "w6t2_git_support/real.rs"]
mod real;

use std::rc::Rc;

use real::{Answer, context, execute};
use sb_contracts::AppError;
use sb_contracts::agents::tools::tool_core_interface::IToolBase;
use sb_contracts::daemon::daemon_types::{DaemonBudgetUsage, DaemonStatusSnapshot};
use sb_js::JsString;
use sb_js::json::Object;
use sb_learning::learning::storage::learning_storage::LearningStats;
use sb_records::dashboard::metrics::{DashboardSnapshot, MemoryStats, TotalTokens};
use sb_records::identity::identity_state::IdentityState;
use sb_records::metrics::metrics_types::MetricsAggregation;
use sb_tools::agents::tools::agent_status::{AgentStatusTool, Getter, SnapshotSource};
use sb_tools::agents::tools::introspection_helpers::{
    build_section, check_tool_rate_limit, reset_rate_limits, unavailable_section,
};
use sb_tools::agents::tools::learning_stats::{
    AggregationSource, LearningStatsSource, LearningStatsTool,
};

struct Metrics;

impl SnapshotSource for Metrics {
    fn get_snapshot(
        &self,
        memory_stats: Option<MemoryStats>,
    ) -> Result<DashboardSnapshot, AppError> {
        Ok(DashboardSnapshot {
            uptime: 120_000.0,
            total_messages: 42.0,
            total_tokens: TotalTokens {
                input: 1000.0,
                output: 500.0,
            },
            active_sessions: 2.0,
            recent_token_usage: Vec::new(),
            tool_call_counts: Object::new(),
            tool_error_counts: Object::new(),
            recent_tool_errors: Vec::new(),
            provider_name: "anthropic".to_owned(),
            memory_stats,
            read_only_mode: false,
            security_stats: None,
        })
    }
}

fn names(list: &'static [&'static str]) -> Getter<Vec<String>> {
    Box::new(move || Ok(list.iter().map(|n| (*n).to_owned()).collect()))
}

fn memory() -> Getter<Option<MemoryStats>> {
    Box::new(|| {
        Ok(Some(MemoryStats {
            total_entries: 150.0,
            has_analysis_cache: true,
        }))
    })
}

fn identity_state() -> IdentityState {
    IdentityState {
        agent_uuid: "550e8400-e29b-41d4-a716-446655440000".to_owned(),
        agent_name: "Strada Brain".to_owned(),
        first_boot_ts: 1_709_856_000_000.0,
        boot_count: 5.0,
        cumulative_uptime_ms: 5_580_000.0,
        last_activity_ts: 1_709_942_400_000.0,
        total_messages: 42.0,
        total_tasks: 10.0,
        project_context: JsString::from("/projects/MyGame"),
        clean_shutdown: true,
        previous_session_activity_ts: None,
    }
}

fn identity(state: Option<IdentityState>) -> Getter<Option<IdentityState>> {
    Box::new(move || Ok(state.clone()))
}

fn daemon(status: Option<DaemonStatusSnapshot>) -> Getter<Option<DaemonStatusSnapshot>> {
    Box::new(move || Ok(status.clone()))
}

fn tool(
    names_of: &'static [&'static str],
    memory_stats: Option<Getter<Option<MemoryStats>>>,
    identity_of: Option<Getter<Option<IdentityState>>>,
    daemon_of: Option<Getter<Option<DaemonStatusSnapshot>>>,
) -> AgentStatusTool {
    AgentStatusTool::new(
        Rc::new(Metrics),
        Box::new(|| Ok(25.0)),
        names(names_of),
        memory_stats,
        identity_of,
        daemon_of,
    )
}

/// One call, on a limiter that has counted nothing.
fn call(tool: impl IToolBase + 'static, json: &'static str) -> Answer {
    reset_rate_limits();
    sb_rt::run(async move { execute(&tool, json, context("/w6/project")).await }).unwrap()
}

fn has(answer: &Answer, parts: &[&str]) {
    assert_ne!(answer.is_error, Some(true), "{answer:?}");
    for part in parts {
        assert!(answer.content.contains(part), "{answer:?} has no {part:?}");
    }
}

// ─── AgentStatusTool ───

#[test]
fn execute_returns_overview_with_uptime_messages_sessions_no_provider_tokens() {
    let result = call(tool(&["file_read", "grep_search"], None, None, None), "{}");
    has(&result, &["2", "42"]);
    assert!(!result.content.contains("anthropic"));
    assert!(!result.content.contains("1000 input"));
}

#[test]
fn execute_section_tools_returns_tool_count_and_tool_names() {
    let tool = tool(
        &["file_read", "grep_search", "shell_exec"],
        None,
        None,
        None,
    );
    let result = call(tool, r#"{"section":"tools"}"#);
    has(&result, &["25", "file_read", "grep_search", "shell_exec"]);
}

#[test]
fn execute_section_memory_returns_memory_stats_when_available() {
    let result = call(
        tool(&[], Some(memory()), None, None),
        r#"{"section":"memory"}"#,
    );
    has(&result, &["150"]);
}

#[test]
fn execute_section_memory_returns_not_available_when_get_memory_stats_is_undefined() {
    let result = call(tool(&[], None, None, None), r#"{"section":"memory"}"#);
    has(&result, &[]);
    assert!(result.content.to_lowercase().contains("not available"));
}

#[test]
fn execute_section_all_returns_all_sections_combined() {
    let tool = tool(&["file_read"], Some(memory()), None, None);
    has(
        &call(tool, r#"{"section":"all"}"#),
        &["Overview", "25", "150"],
    );
}

#[test]
fn name_is_agent_status_and_description_mentions_operational_status() {
    let tool = tool(&[], None, None, None);
    assert_eq!(tool.name(), "agent_status");
    assert!(
        tool.description()
            .to_lowercase()
            .contains("operational status")
    );
}

#[test]
fn execute_section_identity_returns_formatted_identity_data_when_callback_provided() {
    let tool = tool(&[], None, Some(identity(Some(identity_state()))), None);
    let result = call(tool, r#"{"section":"identity"}"#);
    has(&result, &["Identity", "Strada Brain", "5", "42", "10"]);
}

#[test]
fn execute_section_identity_shows_unavailable_when_callback_returns_undefined() {
    let tool = tool(&[], None, Some(identity(None)), None);
    let result = call(tool, r#"{"section":"identity"}"#);
    has(&result, &[]);
    assert!(result.content.to_lowercase().contains("not available"));
}

#[test]
fn execute_section_all_includes_identity_section_when_callback_provided() {
    let state = IdentityState {
        boot_count: 3.0,
        cumulative_uptime_ms: 3_600_000.0,
        total_messages: 20.0,
        total_tasks: 5.0,
        project_context: JsString::new(),
        ..identity_state()
    };
    let tool = tool(
        &["file_read"],
        Some(memory()),
        Some(identity(Some(state))),
        None,
    );
    let result = call(tool, r#"{"section":"all"}"#);
    has(
        &result,
        &["Overview", "Tools", "Memory", "Identity", "Strada Brain"],
    );
}

fn daemon_status(
    interval_ms: f64,
    trigger_count: f64,
    last_tick: Option<f64>,
    used_usd: f64,
    limit_usd: Option<f64>,
    pct: f64,
) -> DaemonStatusSnapshot {
    DaemonStatusSnapshot {
        running: true,
        interval_ms,
        trigger_count,
        last_tick,
        budget_usage: DaemonBudgetUsage {
            used_usd,
            limit_usd,
            pct,
        },
    }
}

#[test]
fn execute_section_daemon_returns_daemon_status_when_callback_provided() {
    let status = daemon_status(
        60_000.0,
        3.0,
        Some(1_772_971_200_000.0),
        2.5,
        Some(5.0),
        0.5,
    );
    let tool = tool(&[], None, None, Some(daemon(Some(status))));
    let result = call(tool, r#"{"section":"daemon"}"#);
    has(&result, &["Daemon", "yes", "60s", "3", "2.50", "$5"]);
}

#[test]
fn execute_section_daemon_shows_unavailable_when_callback_returns_undefined() {
    let tool = tool(&[], None, None, Some(daemon(None)));
    let result = call(tool, r#"{"section":"daemon"}"#);
    has(&result, &[]);
    assert!(result.content.to_lowercase().contains("not active"));
}

#[test]
fn execute_section_all_includes_daemon_section_when_callback_provided() {
    let status = daemon_status(30_000.0, 2.0, None, 0.0, None, 0.0);
    let tool = tool(
        &["file_read"],
        Some(memory()),
        Some(identity(Some(identity_state()))),
        Some(daemon(Some(status))),
    );
    let result = call(tool, r#"{"section":"all"}"#);
    has(
        &result,
        &[
            "Overview",
            "Tools",
            "Memory",
            "Identity",
            "Daemon",
            "2 registered",
        ],
    );
}

// ─── LearningStatsTool ───

struct Storage;

impl LearningStatsSource for Storage {
    fn get_stats(&self) -> Result<LearningStats, AppError> {
        Ok(LearningStats {
            instinct_count: 15.0,
            active_instinct_count: 8.0,
            trajectory_count: 50.0,
            error_pattern_count: 5.0,
            observation_count: 100.0,
            unprocessed_observation_count: 3.0,
            ..LearningStats::default()
        })
    }
}

impl AggregationSource for Storage {
    fn get_aggregation(&self) -> Result<MetricsAggregation, AppError> {
        Ok(MetricsAggregation {
            total_tasks: 30.0,
            success_count: 25.0,
            failure_count: 3.0,
            partial_count: 2.0,
            completion_rate: 0.833,
            avg_iterations: 3.5,
            avg_tool_calls: 8.2,
            tasks_with_instincts: 20.0,
            instinct_reuse_pct: 66.7,
            avg_instincts_per_informed_task: 2.1,
            lifecycle: None,
        })
    }
}

fn stats(learning: bool, metrics: bool) -> LearningStatsTool {
    LearningStatsTool::new(
        learning.then(|| Rc::new(Storage) as Rc<dyn LearningStatsSource>),
        metrics.then(|| Rc::new(Storage) as Rc<dyn AggregationSource>),
    )
}

#[test]
fn execute_returns_both_instincts_and_metrics_sections() {
    has(&call(stats(true, true), "{}"), &["15", "8", "30", "83.3"]);
}

#[test]
fn execute_section_instincts_returns_instinct_count_active_count_trajectories_error_patterns_observations()
 {
    let result = call(stats(true, true), r#"{"section":"instincts"}"#);
    has(&result, &["15", "8", "50", "5", "100"]);
}

#[test]
fn execute_section_metrics_returns_total_tasks_success_rate_avg_iterations_avg_tool_calls_instinct_reuse_pct()
 {
    let result = call(stats(true, true), r#"{"section":"metrics"}"#);
    has(&result, &["30", "83.3", "3.5", "8.2", "66.7"]);
}

#[test]
fn execute_with_undefined_learning_storage_returns_not_available_for_instincts() {
    has(&call(stats(false, true), "{}"), &["Not available", "30"]);
}

#[test]
fn execute_with_undefined_metrics_storage_returns_not_available_for_metrics() {
    has(&call(stats(true, false), "{}"), &["15", "Not available"]);
}

#[test]
fn execute_with_both_undefined_returns_both_not_available() {
    let result = call(stats(false, false), "{}");
    has(&result, &[]);
    assert!(result.content.matches("Not available").count() >= 2);
}

#[test]
fn name_is_learning_stats_and_description_mentions_learning_pipeline() {
    let tool = stats(false, false);
    assert_eq!(tool.name(), "learning_stats");
    assert!(
        tool.description()
            .to_lowercase()
            .contains("learning pipeline")
    );
}

// ─── introspection-helpers ───

#[test]
fn creates_markdown_heading_with_bullet_items() {
    let items = ["**Uptime:** 5 min".to_owned(), "**Sessions:** 2".to_owned()];
    assert_eq!(
        build_section("Status", &items),
        "## Status\n- **Uptime:** 5 min\n- **Sessions:** 2"
    );
}

#[test]
fn handles_empty_items_array() {
    assert_eq!(build_section("Empty", &[]), "## Empty");
}

#[test]
fn creates_a_not_available_placeholder() {
    assert_eq!(
        unavailable_section("Memory", "not initialized"),
        "## Memory\n\nNot available (not initialized)."
    );
}

#[test]
fn allows_calls_under_the_limit() {
    assert!(check_tool_rate_limit("test_tool_under_limit").is_none());
}

#[test]
fn blocks_calls_over_the_limit() {
    let name = "test_tool_over_limit";
    for _ in 0..10 {
        check_tool_rate_limit(name);
    }
    let result = check_tool_rate_limit(name).unwrap();
    assert_eq!(result.is_error, Some(true));
    assert!(result.content.to_string_lossy().contains("Rate limited"));
}
