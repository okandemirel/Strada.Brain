//! `src/dashboard/server-system-routes.test.ts`, without `GET /api/logs`, which reads the
//! process's one log buffer and so has a test binary of its own.

#![allow(clippy::unwrap_used, clippy::disallowed_methods)]

mod common;
mod w10_web3_routes_support;

use std::rc::Rc;

use common::TempDir;
use sb_contracts::AppError;
use sb_contracts::goals::types::{GoalNode, GoalNodes, GoalStatus, GoalTree};
use sb_contracts::learning::types::{Instinct, InstinctStats, InstinctStatus, InstinctType};
use sb_contracts::tasks::types::Task;
use sb_goals::goals::goal_storage::GoalStorage;
use sb_js::json::Value as Json;
use sb_learning::learning::storage::learning_storage::{LearningStorage, WeeklyCounter};
use sb_records::dashboard::metrics::MetricsCollector;
use sb_records::metrics::metrics_storage::MetricsStorage;
use sb_records::metrics::metrics_types::{CompletionStatus, TaskMetric, TaskType};
use sb_web::channels::web::transport::http::Exchange;
use sb_web::dashboard::server::mask_sensitive_config;
use sb_web::dashboard::server_system_rest::{hooks, serialize_goal_tree};
use sb_web::dashboard::server_system_routes::handle_system_routes;
use sb_web::dashboard::server_types::{DashboardTaskManager, RouteContext};
use serde_json::{Value, json};
use w10_web3_routes_support::*;

fn system(
    url: &str,
    method: &str,
    ex: &Exchange,
    ctx: &Rc<RouteContext>,
) -> Result<bool, AppError> {
    handle_system_routes(url, method, ex, ctx, mask_sensitive_config)
}

async fn get(ctx: RouteContext, url: &str) -> Answer {
    let answer = Routes::new(system, ctx).get(url).await;
    assert!(answer.handled, "{url}");
    answer
}

async fn body(ctx: RouteContext, url: &str) -> Value {
    get(ctx, url).await.json()
}

#[test]
fn an_unknown_url_is_not_handled() {
    run(async {
        let answer = Routes::new(system, context()).get("/api/unknown-xyz").await;
        assert!(!answer.handled);
        assert_eq!(answer.text, "");
    });
}

// ─── goals ───────────────────────────────────────────────────────────────────

fn goal_tree(status: GoalStatus) -> GoalTree {
    let root = "goal_root_001".to_owned();
    let mut nodes = GoalNodes::new();
    nodes.set(
        root.clone(),
        GoalNode {
            id: root.clone(),
            parent_id: None,
            task: "Root task".into(),
            depends_on: Vec::new(),
            depth: 0.0,
            status,
            result: None,
            error: None,
            created_at: 1000.0,
            updated_at: 2000.0,
            started_at: Some(1500.0),
            completed_at: None,
            retry_count: Some(0.0),
            redecomposition_count: None,
            review_status: None,
            review_iterations: None,
        },
    );
    GoalTree {
        root_id: root,
        session_id: "sess-abc".to_owned(),
        task_description: "Test goal".into(),
        nodes,
        created_at: 1000.0,
        plan_summary: None,
    }
}

#[test]
fn goals_are_empty_without_a_goal_storage() {
    run(async {
        assert_eq!(body(context(), "/api/goals").await, json!({"trees": []}));
    });
}

#[test]
fn goals_of_an_unknown_root_are_empty() {
    run(async {
        let dir = TempDir::new("strada-goals");
        let mut storage = GoalStorage::new(sb_sqlite::Db::spawn().unwrap(), dir.join("goals.db"));
        storage.initialize().unwrap();
        storage
            .upsert_tree(&goal_tree(GoalStatus::Pending), None)
            .unwrap();
        let storage = Rc::new(storage);
        let mut ctx = context();
        ctx.goal_storage = Some(storage.clone());
        let routes = Routes::new(system, ctx);
        let answer = routes.get("/api/goals?rootId=nonexistent").await;
        assert!(answer.handled);
        assert_eq!(answer.json(), json!({"trees": []}));
        // The id is what is looked up.
        let known = routes.get("/api/goals?rootId=goal_root_001").await.json();
        assert_eq!(known["trees"][0]["rootId"], "goal_root_001");
    });
}

// ─── agent metrics ───────────────────────────────────────────────────────────

struct Metrics {
    storage: Rc<MetricsStorage>,
    _dir: TempDir,
}

fn metrics_storage() -> Metrics {
    let dir = TempDir::new("strada-metrics");
    let storage = Rc::new(MetricsStorage::new(
        sb_sqlite::Db::spawn().unwrap(),
        dir.join("metrics.db"),
    ));
    storage.initialize().unwrap();
    Metrics { storage, _dir: dir }
}

async fn agent_metrics(storage: Option<Rc<MetricsStorage>>, query: &str) -> Answer {
    let mut ctx = context();
    ctx.metrics_storage = storage;
    get(ctx, &format!("/api/agent-metrics{query}")).await
}

fn assert_refused(answer: &Answer, status: u16) {
    assert_eq!(answer.status, status);
    assert!(answer.json()["error"].is_string());
}

#[test]
fn agent_metrics_are_503_without_a_storage() {
    run(async {
        assert_refused(&agent_metrics(None, "").await, 503);
    });
}

#[test]
fn an_invalid_type_is_400() {
    run(async {
        let metrics = metrics_storage();
        assert_refused(
            &agent_metrics(Some(metrics.storage.clone()), "?type=bogus").await,
            400,
        );
    });
}

#[test]
fn an_invalid_status_is_400() {
    run(async {
        let metrics = metrics_storage();
        assert_refused(
            &agent_metrics(Some(metrics.storage.clone()), "?status=bogus").await,
            400,
        );
    });
}

#[test]
fn an_unreadable_since_is_400_and_nothing_is_aggregated() {
    run(async {
        // A directory where the database file would be: an aggregation would be a 500.
        let dir = TempDir::new("strada-metrics");
        let unreadable = Rc::new(MetricsStorage::new(
            sb_sqlite::Db::spawn().unwrap(),
            dir.path(),
        ));
        // The control: this storage cannot be aggregated from.
        let aggregated = agent_metrics(Some(unreadable.clone()), "").await;
        assert_ne!(aggregated.status, 200);
        let answer = agent_metrics(Some(unreadable), "?since=1w").await;
        assert_eq!(answer.status, 400);
        assert!(answer.json()["error"].as_str().unwrap().contains("1w"));
    });
}

#[test]
fn a_since_window_is_applied_to_the_aggregation() {
    run(async {
        let metrics = metrics_storage();
        let now = sb_rt::date_now();
        for (id, days_ago) in [("metric_new", 1.0), ("metric_old", 8.0)] {
            let at = now - days_ago * 86_400_000.0;
            metrics
                .storage
                .record_task_metric(&TaskMetric {
                    id: id.to_owned(),
                    session_id: "chat".to_owned(),
                    parent_task_id: None,
                    task_type: TaskType::Interactive,
                    task_description: "work".into(),
                    completion_status: CompletionStatus::Success,
                    paor_iterations: 1.0,
                    tool_call_count: 0.0,
                    instinct_ids: Json::Array(Vec::new()),
                    instinct_count: 0.0,
                    started_at: at,
                    completed_at: at,
                    duration_ms: 0.0,
                })
                .unwrap();
        }
        let all = agent_metrics(Some(metrics.storage.clone()), "").await;
        assert_eq!(all.json()["totalTasks"], 2);
        let week = agent_metrics(Some(metrics.storage.clone()), "?since=7d").await;
        assert_eq!(week.status, 200);
        assert_eq!(week.json()["totalTasks"], 1);
    });
}

// ─── subsystems that are not there ───────────────────────────────────────────

async fn answers(url: &str, expected: Value) {
    assert_eq!(body(context(), url).await, expected);
}

#[test]
fn agents_are_not_enabled_without_an_agent_manager() {
    run(answers("/api/agents", json!({"enabled": false})));
}

#[test]
fn delegations_are_not_enabled_without_a_delegation_log() {
    run(answers("/api/delegations", json!({"enabled": false})));
}

#[test]
fn consolidation_is_not_enabled_without_an_engine() {
    run(answers("/api/consolidation", json!({"enabled": false})));
}

#[test]
fn deployment_is_not_enabled_without_an_executor() {
    run(answers("/api/deployment", json!({"enabled": false})));
}

#[test]
fn the_boot_report_is_null_when_there_is_none() {
    run(answers("/api/system/boot", json!({"bootReport": null})));
}

#[test]
fn channels_are_listed_as_not_enabled_without_a_channel() {
    run(async {
        let body = body(context(), "/api/channels").await;
        let channels = body["channels"].as_array().unwrap();
        assert_eq!(channels.len(), 1);
        assert_eq!(channels[0]["enabled"], false);
        assert_eq!(channels[0]["clients"], 0);
    });
}

#[test]
fn sessions_are_empty_with_neither_source() {
    run(answers(
        "/api/sessions",
        json!({"sessions": [], "count": 0}),
    ));
}

// ─── identity ────────────────────────────────────────────────────────────────

async fn identity(agent_name: Option<&str>) -> Value {
    let mut ctx = context();
    let mut env = sb_log::runtime_paths::Env::default();
    if let Some(name) = agent_name {
        env.insert("STRADA_AGENT_NAME".to_owned(), name.to_owned());
    }
    ctx.env = Rc::new(env);
    body(ctx, "/api/identity").await
}

#[test]
fn the_fallback_identity_has_the_agent_name_and_no_deps() {
    run(async {
        let body = identity(Some("Test Brain")).await;
        assert_eq!(body["deps"], Value::Null);
        assert_eq!(body["identity"]["agentName"], "Test Brain");
    });
}

#[test]
fn the_fallback_agent_name_is_strada_brain() {
    run(async {
        assert_eq!(
            identity(None).await["identity"]["agentName"],
            "Strada Brain"
        );
    });
}

// ─── metrics ─────────────────────────────────────────────────────────────────

fn with_metrics(metrics: &Rc<MetricsCollector>) -> RouteContext {
    let mut ctx = context();
    ctx.metrics = metrics.clone();
    ctx
}

#[test]
fn metrics_are_the_snapshot() {
    run(async {
        let metrics = Rc::new(MetricsCollector::new());
        for _ in 0..5 {
            metrics.record_tool_call("bash", 1.0, true, None).unwrap();
        }
        metrics.set_active_sessions(2.0);
        let body = body(with_metrics(&metrics), "/api/metrics").await;
        assert_eq!(body["activeSessions"], 2);
        assert_eq!(body["toolCallCounts"], json!({"bash": 5}));
    });
}

struct Tasks;

impl DashboardTaskManager for Tasks {
    fn list_all_active_tasks(&self) -> Result<Vec<Task>, AppError> {
        Ok(Vec::new())
    }
    fn count_active_foreground_tasks(&self, _: Option<&[String]>) -> Result<f64, AppError> {
        Ok(4.0)
    }
}

#[test]
fn more_foreground_tasks_than_sessions_are_the_active_sessions() {
    run(async {
        let metrics = Rc::new(MetricsCollector::new());
        metrics.set_active_sessions(1.0);
        let mut ctx = with_metrics(&metrics);
        ctx.task_manager = Some(Rc::new(Tasks));
        assert_eq!(body(ctx, "/api/metrics").await["activeSessions"], 4);
    });
}

#[test]
fn a_failed_tools_error_is_served_without_the_credential_it_echoed() {
    run(async {
        let metrics = Rc::new(MetricsCollector::new());
        let pat = format!("ghp_{}", "a1".repeat(18));
        let error = sb_js::JsString::from(format!(
            "$ curl -H \"Authorization: token {pat}\" https://api.github.com"
        ));
        metrics
            .record_tool_call("shell_exec", 5.0, false, Some(&error))
            .unwrap();
        let answer = get(with_metrics(&metrics), "/api/metrics").await;
        assert!(answer.text.contains("shell_exec"));
        assert!(!answer.text.contains(&pat));
    });
}

// ─── serializeGoalTree ───────────────────────────────────────────────────────

fn serialized(status: GoalStatus) -> Value {
    let value = serialize_goal_tree(&goal_tree(status));
    serde_json::from_str(&sb_js::json::stringify(&value).unwrap()).unwrap()
}

#[test]
fn a_one_node_tree_is_serialized() {
    let result = serialized(GoalStatus::Pending);
    assert_eq!(result["rootId"], "goal_root_001");
    assert_eq!(result["sessionId"], "sess-abc");
    assert_eq!(result["nodeCount"], 1);
    assert_eq!(result["status"], "pending");
    for member in ["completed", "total", "percentage"] {
        assert!(result["progress"][member].is_number(), "{member}");
    }
    let nodes = result["nodes"].as_array().unwrap();
    assert_eq!(nodes.len(), 1);
    let node = &nodes[0];
    for (member, expected) in [
        ("id", json!("goal_root_001")),
        ("task", json!("Root task")),
        ("status", json!("pending")),
        ("depth", json!(0)),
        ("dependsOn", json!([])),
        ("parentId", json!(null)),
        ("retryCount", json!(0)),
        ("startedAt", json!(1500)),
        ("completedAt", json!(null)),
    ] {
        assert_eq!(node.get(member), Some(&expected), "{member}");
    }
}

#[test]
fn the_status_is_the_root_nodes() {
    assert_eq!(serialized(GoalStatus::Completed)["status"], "completed");
}

// ─── aggregateWeeklyCounters ─────────────────────────────────────────────────

fn counters(rows: &[(f64, &str, f64)]) -> Vec<WeeklyCounter> {
    rows.iter()
        .map(|(week_start, event_type, count)| WeeklyCounter {
            week_start: *week_start,
            event_type: (*event_type).to_owned(),
            count: *count,
        })
        .collect()
}

/// (week, promoted, deprecated, cooling started, cooling recovered).
fn trends(rows: &[(f64, &str, f64)]) -> Vec<[f64; 5]> {
    hooks::weekly_trends(&counters(rows))
        .iter()
        .map(|w| {
            [
                w.week_start,
                w.promoted,
                w.deprecated,
                w.cooling_started,
                w.cooling_recovered,
            ]
        })
        .collect()
}

#[test]
fn no_counters_are_no_weeks() {
    assert!(trends(&[]).is_empty());
}

#[test]
fn two_weeks_are_aggregated_newest_first() {
    let (first, second) = (1_700_000_000.0, 1_700_604_800.0);
    let rows = [
        (first, "promoted", 3.0),
        (first, "deprecated", 1.0),
        (first, "cooling_started", 2.0),
        (first, "cooling_recovered", 0.0),
        (second, "promoted", 5.0),
        (second, "deprecated", 2.0),
        (second, "cooling_started", 0.0),
        (second, "cooling_recovered", 4.0),
    ];
    assert_eq!(
        trends(&rows),
        [[second, 5.0, 2.0, 0.0, 4.0], [first, 3.0, 1.0, 2.0, 0.0]]
    );
}

#[test]
fn unknown_event_types_are_ignored() {
    let rows = [(1000.0, "promoted", 1.0), (1000.0, "unknown_event", 99.0)];
    assert_eq!(trends(&rows), [[1000.0, 1.0, 0.0, 0.0, 0.0]]);
}

// ─── getLifecycleData ────────────────────────────────────────────────────────

fn instinct(n: usize, status: InstinctStatus, cooling: bool) -> Instinct {
    let now = sb_rt::date_now();
    Instinct {
        id: format!("instinct_{n}").as_str().into(),
        name: format!("instinct {n}").as_str().into(),
        r#type: InstinctType::ErrorFix,
        status,
        confidence: 0.5,
        trigger_pattern: format!("trigger {n}").as_str().into(),
        action: format!("action {n}").as_str().into(),
        context_conditions: Vec::new(),
        stats: InstinctStats::default(),
        created_at: now,
        updated_at: now,
        evolved_to: None,
        source_trajectory_ids: Vec::new(),
        tags: Vec::new(),
        embedding: None,
        bayesian_alpha: None,
        bayesian_beta: None,
        cooling_started_at: cooling.then_some(now),
        cooling_failures: None,
        origin_session_id: None,
        origin_boot_count: None,
        cross_session_hit_count: None,
        migrated_at: None,
        factor_recency: None,
        factor_consistency: None,
        factor_scope_breadth: None,
        factor_user_validation: None,
        factor_cross_session: None,
        trust_level: None,
        seed: None,
        scope_type: None,
        user_id: None,
    }
}

#[test]
fn lifecycle_data_is_nothing_without_a_learning_storage() {
    assert!(hooks::get_lifecycle_data(None).is_none());
}

#[test]
fn lifecycle_data_counts_the_statuses() {
    run(async {
        let dir = TempDir::new("strada-learning");
        let storage = LearningStorage::with_strada_home(
            sb_sqlite::Db::spawn().unwrap(),
            dir.join("learning.db"),
            dir.path(),
        );
        storage.initialize().unwrap();
        use InstinctStatus::{Active, Deprecated, Permanent, Proposed};
        let instincts = [
            (Permanent, false),
            (Permanent, false),
            (Active, false),
            (Active, false),
            (Active, true),
            (Proposed, false),
            (Deprecated, false),
            (Deprecated, false),
        ];
        for (n, (status, cooling)) in instincts.into_iter().enumerate() {
            storage
                .create_instinct(&instinct(n, status, cooling), None)
                .unwrap();
        }
        let data = hooks::get_lifecycle_data(Some(&storage)).unwrap();
        let counts = data.status_counts;
        assert_eq!(
            [
                counts.permanent,
                counts.active,
                counts.cooling,
                counts.proposed,
                counts.deprecated,
            ],
            [2.0, 2.0, 1.0, 1.0, 2.0]
        );
        assert!(data.weekly_trends.is_empty());
    });
}

#[test]
fn lifecycle_data_is_nothing_when_the_storage_throws() {
    run(async {
        let dir = TempDir::new("strada-learning");
        // A directory where the database file would be: every read of it throws.
        let storage = LearningStorage::with_strada_home(
            sb_sqlite::Db::spawn().unwrap(),
            dir.path(),
            dir.path(),
        );
        assert!(storage.get_instincts(&Default::default()).is_err());
        assert!(hooks::get_lifecycle_data(Some(&storage)).is_none());
    });
}
