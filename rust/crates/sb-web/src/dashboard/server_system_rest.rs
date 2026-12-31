//! Owner list W10-05 (`dashboard/server-system-routes.ts` lines 64-101, 103-151, 386-417 and
//! 454-547): REST routes over goals, agent metrics and identity. Removable as a whole: the
//! calls of [`handle_goals_and_metrics`] and [`handle_identity`] go with it.

use std::rc::Rc;

use sb_contracts::AppError;
use sb_contracts::goals::types::GoalTree;
use sb_goals::goals::goal_progress::calculate_progress;
use sb_js::json::{Object, Value};
use sb_learning::learning::storage::learning_storage::{
    InstinctFilter, LearningStorage, WeeklyCounter,
};
use sb_records::metrics::metrics_types::{
    CompletionStatus, LifecycleData, LifecycleStatusCounts, LifecycleWeeklyTrend, MetricsFilter,
    TaskType, VALID_COMPLETION_STATUSES, VALID_TASK_TYPES,
};
use sb_records::metrics::parse_duration::{DURATION_FORMAT_HINT, parse_duration_to_timestamp};
use sb_rt::process_uptime;

use super::json_views;
use super::monitor_read_scope::{MonitorReadScope, monitor_read_scope};
use super::server_types::{
    RouteContext, incoming_headers, object, search_params, send_json, send_json_error,
};
use crate::channels::web::transport::http::{Exchange, Response};

fn failed(error: impl std::fmt::Display) -> AppError {
    AppError::new(error.to_string())
}

/// `GET /api/goals` and `GET /api/agent-metrics`, under any method and any suffix.
pub(crate) fn handle_goals_and_metrics(
    url: &str,
    ex: &Exchange,
    ctx: &RouteContext,
) -> Result<bool, AppError> {
    if url.starts_with("/api/goals") {
        goals(url, ex, ctx);
    } else if url.starts_with("/api/agent-metrics") {
        agent_metrics(url, &ex.res, ctx)?;
    } else {
        return Ok(false);
    }
    Ok(true)
}

fn goals(url: &str, ex: &Exchange, ctx: &RouteContext) {
    let res = &ex.res;
    let trees = |trees: Vec<Value>| {
        send_json(res, &object([("trees", Value::Array(trees))]), 200);
    };
    let Some(storage) = &ctx.goal_storage else {
        trees(Vec::new());
        return;
    };
    // Another identity's trees are withheld here as the WebSocket path withholds its monitor
    // frames.
    let visible = match monitor_read_scope(Some(&incoming_headers(&ex.req))) {
        MonitorReadScope::Scope(visible) => visible,
        MonitorReadScope::Unavailable { why } => {
            let reason = format!(
                "whose goal trees these are cannot be established right now: {why}. Refusing rather than guessing."
            );
            let body = object([
                ("error", "Identity state unavailable".into()),
                ("reason", reason.into()),
                ("code", "unavailable:identity-store".into()),
            ]);
            send_json(res, &body, 503);
            return;
        }
    };
    let params = search_params(url);
    let session = params.get("session").filter(|s| !s.is_empty());
    let root = params.get("rootId").filter(|s| !s.is_empty());
    let found = if let Some(root) = root {
        storage
            .get_tree(root)
            .map(|tree| tree.into_iter().collect())
    } else if let Some(session) = session {
        storage.get_trees_by_session(session)
    } else {
        Ok(Vec::new())
    };
    trees(found.map_or_else(
        |_| Vec::new(),
        |found| {
            found
                .iter()
                .filter(|tree| visible(Some(&tree.session_id)))
                .map(serialize_goal_tree)
                .collect()
        },
    ));
}

/// `serializeGoalTree(tree)`.
pub fn serialize_goal_tree(tree: &GoalTree) -> Value {
    let progress = calculate_progress(tree);
    json_views::goal_tree(
        tree,
        progress.completed,
        progress.total,
        progress.percentage,
    )
}

fn agent_metrics(url: &str, res: &Response, ctx: &RouteContext) -> Result<(), AppError> {
    let Some(metrics) = &ctx.metrics_storage else {
        send_json_error(res, 503, "Metrics not available");
        return Ok(());
    };
    let params = search_params(url);
    let given = |name: &str| params.get(name).filter(|v| !v.is_empty());
    let (r#type, status) = (given("type"), given("status"));
    if r#type.is_some_and(|t| !VALID_TASK_TYPES.contains(&t)) {
        send_json_error(res, 400, "Invalid type parameter");
        return Ok(());
    }
    if status.is_some_and(|s| !VALID_COMPLETION_STATUSES.contains(&s)) {
        send_json_error(res, 400, "Invalid status parameter");
        return Ok(());
    }
    // An unreadable `since` would drop the WHERE clause and answer all-time.
    let since_param = given("since");
    let since = since_param.and_then(parse_duration_to_timestamp);
    if let Some(since_param) = since_param
        && since.is_none()
    {
        let error =
            format!("Invalid since parameter \"{since_param}\" (expected {DURATION_FORMAT_HINT})");
        send_json_error(res, 400, &error);
        return Ok(());
    }
    let filter = MetricsFilter {
        session_id: given("session").map(str::to_owned),
        task_type: r#type.and_then(|t| {
            [
                TaskType::Interactive,
                TaskType::Background,
                TaskType::Subtask,
            ]
            .into_iter()
            .find(|known| known.as_str() == t)
        }),
        completion_status: status.and_then(|s| {
            [
                CompletionStatus::Success,
                CompletionStatus::Failure,
                CompletionStatus::Partial,
            ]
            .into_iter()
            .find(|known| known.as_str() == s)
        }),
        since,
        ..MetricsFilter::default()
    };
    let aggregation = metrics.get_aggregation(&filter).map_err(failed)?;
    let mut data = json_views::aggregation(&aggregation);
    // Lifecycle data is not critical: left out when it cannot be read.
    if let Some(lifecycle) = ctx.learning_storage.as_deref().and_then(lifecycle_data) {
        data.insert("lifecycle", json_views::lifecycle(&lifecycle));
    }
    send_json(res, &Value::Object(data), 200);
    Ok(())
}

/// `getLifecycleData`: the health of the instinct library.
fn lifecycle_data(storage: &LearningStorage) -> Option<LifecycleData> {
    let instincts = storage.get_instincts(&InstinctFilter::default()).ok()?;
    let count = |keep: &dyn Fn(&str, bool) -> bool| {
        instincts
            .iter()
            .filter(|i| keep(i.status.as_str(), i.cooling_started_at.is_some()))
            .count() as f64
    };
    let status_counts = LifecycleStatusCounts {
        permanent: count(&|status, _| status == "permanent"),
        active: count(&|status, cooling| status == "active" && !cooling),
        proposed: count(&|status, _| status == "proposed"),
        deprecated: count(&|status, _| status == "deprecated"),
        cooling: count(&|_, cooling| cooling),
    };

    let weeks = aggregate_weekly_counters(&storage.get_weekly_counters(Some(1.0)).ok()?);
    Some(LifecycleData {
        status_counts,
        weekly_trends: weeks,
    })
}

/// `aggregateWeeklyCounters`: one entry per week, the latest first.
pub fn aggregate_weekly_counters(counters: &[WeeklyCounter]) -> Vec<LifecycleWeeklyTrend> {
    let mut weeks: Vec<LifecycleWeeklyTrend> = Vec::new();
    for counter in counters {
        let at = weeks
            .iter()
            .position(|w| w.week_start == counter.week_start)
            .unwrap_or_else(|| {
                weeks.push(LifecycleWeeklyTrend {
                    week_start: counter.week_start,
                    ..LifecycleWeeklyTrend::default()
                });
                weeks.len() - 1
            });
        let week = &mut weeks[at];
        match counter.event_type.as_str() {
            "promoted" => week.promoted = counter.count,
            "deprecated" => week.deprecated = counter.count,
            "cooling_started" => week.cooling_started = counter.count,
            "cooling_recovered" => week.cooling_recovered = counter.count,
            _ => {}
        }
    }
    sb_js::sort_by(&mut weeks, |a, b| b.week_start - a.week_start);
    weeks
}

/// The two pure helpers the original exports, for the tests.
#[cfg(any(test, feature = "test-hooks"))]
pub mod hooks {
    use super::{
        LearningStorage, LifecycleData, LifecycleWeeklyTrend, WeeklyCounter,
        aggregate_weekly_counters, lifecycle_data,
    };

    pub fn get_lifecycle_data(storage: Option<&LearningStorage>) -> Option<LifecycleData> {
        storage.and_then(lifecycle_data)
    }

    pub fn weekly_trends(counters: &[WeeklyCounter]) -> Vec<LifecycleWeeklyTrend> {
        aggregate_weekly_counters(counters)
    }
}

/// `GET /api/identity`.
pub(crate) fn handle_identity(url: &str, ex: &Exchange, ctx: &Rc<RouteContext>) -> bool {
    if url != "/api/identity" {
        return false;
    }
    let identity = match &ctx.identity_manager {
        Some(manager) => json_views::identity(&manager.borrow().get_state()),
        None => {
            let uptime = process_uptime() * 1000.0;
            let name = ctx
                .env
                .get("STRADA_AGENT_NAME")
                .map_or("Strada Brain", String::as_str);
            object([
                ("agentName", name.into()),
                ("bootCount", 1.0.into()),
                ("cumulativeUptimeMs", uptime.into()),
                (
                    "firstBootTs",
                    (super::clock::now() - process_uptime() * 1000.0).into(),
                ),
                ("lastActivityTs", super::clock::now().into()),
            ])
        }
    };
    let deps = ctx.strada_deps.as_ref().map_or(Value::Null, |deps| {
        // Twelve of its members.
        let all = deps.to_value();
        let mut out = Object::new();
        for name in [
            "coreInstalled",
            "corePath",
            "coreVersion",
            "coreSource",
            "modulesInstalled",
            "modulesPath",
            "modulesVersion",
            "modulesSource",
            "mcpInstalled",
            "mcpPath",
            "mcpVersion",
            "mcpSource",
        ] {
            if let Some(value) = all.as_object().and_then(|all| all.get(name)) {
                out.insert(name, value.clone());
            }
        }
        Value::Object(out)
    });
    send_json(
        &ex.res,
        &object([("identity", identity), ("deps", deps)]),
        200,
    );
    true
}
