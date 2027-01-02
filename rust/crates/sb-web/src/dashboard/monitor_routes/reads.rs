//! Owner list W10-08: the activity log, the monitor's REST reads and its markdown export.
//! Each read shows only the boards this reader may see.

use std::cell::RefCell;
use std::collections::VecDeque;
use std::rc::Rc;

use sb_contracts::goals::types::{GoalNode, GoalTree, ReviewStatus};
use sb_goals::goals::goal_progress::calculate_progress;
use sb_goals::goals::goal_storage::GoalStorage;
use sb_js::JsString;
use sb_js::json::{Object, Value};
use sb_log::{Meta, get_logger_safe};

use super::super::monitor_read_scope::{
    MonitorReadScope, Visible, monitor_read_scope, task_origin,
};
use super::super::server_types::{incoming_headers, object, search_params};
use super::{
    MonitorTaskManager, MonitorTaskRecord, active_standalone_tasks, json_response, task_id_of,
    task_segment,
};
use crate::channels::web::transport::http::{Exchange, Response};

#[derive(Clone, Debug, PartialEq)]
pub struct MonitorActivityEntry {
    pub task_id: Option<String>,
    pub action: String,
    pub tool: Option<String>,
    pub detail: JsString,
    pub timestamp: f64,
    /// Whose request `detail` quotes.
    pub conversation_id: Option<String>,
}

impl MonitorActivityEntry {
    fn to_value(&self) -> Value {
        let mut out = Object::new();
        if let Some(task_id) = &self.task_id {
            out.insert("taskId", task_id.clone());
        }
        out.insert("action", self.action.clone());
        if let Some(tool) = &self.tool {
            out.insert("tool", tool.clone());
        }
        out.insert("detail", self.detail.clone());
        out.insert("timestamp", Value::Number(self.timestamp));
        if let Some(conversation_id) = &self.conversation_id {
            out.insert("conversationId", conversation_id.clone());
        }
        Value::Object(out)
    }
}

const MAX_ACTIVITY_ENTRIES: usize = 100;

/// The last activity entries of `monitor:agent_activity`.
#[derive(Default)]
pub struct MonitorActivityLog {
    entries: RefCell<VecDeque<MonitorActivityEntry>>,
}

impl MonitorActivityLog {
    pub fn push(&self, entry: MonitorActivityEntry) {
        let mut entries = self.entries.borrow_mut();
        entries.push_back(entry);
        if entries.len() > MAX_ACTIVITY_ENTRIES {
            entries.pop_front();
        }
    }

    /// The latest `limit` entries (the original's default is 50), oldest first.
    pub fn get_recent(&self, limit: f64) -> Vec<MonitorActivityEntry> {
        let safe = limit.min(MAX_ACTIVITY_ENTRIES as f64).max(1.0);
        let entries = self.entries.borrow();
        // `slice(-safe)`, which takes a whole count.
        let take = if safe.is_nan() {
            entries.len()
        } else {
            (safe as usize).min(entries.len())
        };
        entries.iter().skip(entries.len() - take).cloned().collect()
    }

    pub fn size(&self) -> usize {
        self.entries.borrow().len()
    }
}

/// The board origins this reader may see; `None` once the 503 is sent.
fn read_visibility(exchange: &Exchange) -> Option<Visible> {
    let headers = incoming_headers(&exchange.req);
    match monitor_read_scope(Some(&headers)) {
        MonitorReadScope::Scope(visible) => Some(visible),
        MonitorReadScope::Unavailable { why } => {
            let mut meta = Meta::new();
            meta.insert("why", Value::from(why.clone()));
            let _ = get_logger_safe().error(
                "Monitor read refused: the instance's identities cannot be read",
                Some(meta),
            );
            json_response(
                &exchange.res,
                503,
                &object([
                    ("error", "Identity state unavailable".into()),
                    (
                        "reason",
                        format!("whose boards these are cannot be established right now: {why}. Refusing rather than guessing.").into(),
                    ),
                    ("code", "unavailable:identity-store".into()),
                ]),
            );
            None
        }
    }
}

/// What a `try` block of the original threw.
struct Caught;

/// The interrupted goal trees this reader may see, most recent first.
fn visible_active_trees(
    goal_storage: &GoalStorage,
    visible: &Visible,
) -> Result<Vec<GoalTree>, Caught> {
    let mut trees = goal_storage.get_interrupted_trees().map_err(|_| Caught)?;
    trees.retain(|tree| visible(Some(&tree.session_id)));
    Ok(trees)
}

fn visible_tasks(
    task_manager: Option<&Rc<dyn MonitorTaskManager>>,
    visible: &Visible,
) -> Result<Vec<MonitorTaskRecord>, Caught> {
    let mut tasks = active_standalone_tasks(task_manager).map_err(|_| Caught)?;
    tasks.retain(|task| visible(Some(&task_origin(task.user_id.as_deref(), &task.chat_id))));
    Ok(tasks)
}

fn number(n: f64) -> Value {
    Value::Number(n)
}

fn or_null(n: Option<f64>) -> Value {
    n.map_or(Value::Null, Value::Number)
}

fn text_or_null(value: Option<&JsString>) -> Value {
    value.map_or(Value::Null, |v| Value::from(v.clone()))
}

fn ids(list: &[String]) -> Value {
    Value::Array(list.iter().map(|id| Value::from(id.as_str())).collect())
}

fn parent(node: &GoalNode) -> Value {
    node.parent_id.as_deref().map_or(Value::Null, Value::from)
}

fn progress_value(completed: f64, total: f64, percentage: f64) -> Value {
    object([
        ("completed", number(completed)),
        ("total", number(total)),
        ("percentage", number(percentage)),
    ])
}

fn serialize_dag(tree: &GoalTree) -> Value {
    let mut nodes = Vec::new();
    let mut edges = Vec::new();
    for (_, node) in tree.nodes.iter() {
        nodes.push(object([
            ("id", node.id.clone().into()),
            ("task", node.task.clone().into()),
            ("status", node.status.as_str().into()),
            ("depth", number(node.depth)),
            ("dependsOn", ids(&node.depends_on)),
            ("parentId", parent(node)),
            ("startedAt", or_null(node.started_at)),
            ("completedAt", or_null(node.completed_at)),
            ("retryCount", number(node.retry_count.unwrap_or(0.0))),
        ]));
        for dep in &node.depends_on {
            edges.push(object([
                ("source", dep.clone().into()),
                ("target", node.id.clone().into()),
            ]));
        }
    }
    let progress = calculate_progress(tree);
    object([
        ("rootId", tree.root_id.clone().into()),
        ("taskDescription", tree.task_description.clone().into()),
        (
            "progress",
            progress_value(progress.completed, progress.total, progress.percentage),
        ),
        ("nodes", Value::Array(nodes)),
        ("edges", Value::Array(edges)),
    ])
}

fn serialize_task_detail(tree: &GoalTree, node_id: &str) -> Option<Value> {
    let node = tree.nodes.get(node_id)?;
    Some(object([
        ("id", node.id.clone().into()),
        ("task", node.task.clone().into()),
        ("status", node.status.as_str().into()),
        ("depth", number(node.depth)),
        ("dependsOn", ids(&node.depends_on)),
        ("parentId", parent(node)),
        ("result", text_or_null(node.result.as_ref())),
        ("error", text_or_null(node.error.as_ref())),
        ("startedAt", or_null(node.started_at)),
        ("completedAt", or_null(node.completed_at)),
        ("retryCount", number(node.retry_count.unwrap_or(0.0))),
        (
            "redecompositionCount",
            number(node.redecomposition_count.unwrap_or(0.0)),
        ),
    ]))
}

fn serialize_standalone_dag(tasks: &[MonitorTaskRecord]) -> Value {
    let nodes = tasks
        .iter()
        .map(|task| {
            object([
                ("id", task.id.clone().into()),
                ("task", task.title.clone().into()),
                ("status", task.status.clone().into()),
                ("depth", number(0.0)),
                ("dependsOn", Value::Array(Vec::new())),
                ("parentId", Value::Null),
                ("startedAt", number(task.created_at)),
                ("completedAt", or_null(task.completed_at)),
                ("retryCount", number(0.0)),
            ])
        })
        .collect();
    let description: Value = match tasks {
        [only] => only.title.clone().into(),
        _ => format!("{} active tasks", tasks.len()).into(),
    };
    object([
        (
            "rootId",
            tasks
                .first()
                .map_or("active-tasks", |t| t.id.as_str())
                .into(),
        ),
        ("taskDescription", description),
        (
            "progress",
            progress_value(
                0.0,
                tasks.len() as f64,
                if tasks.is_empty() { 100.0 } else { 0.0 },
            ),
        ),
        ("nodes", Value::Array(nodes)),
        ("edges", Value::Array(Vec::new())),
    ])
}

fn serialize_standalone_task(task: &MonitorTaskRecord) -> Value {
    object([
        ("id", task.id.clone().into()),
        ("task", task.title.clone().into()),
        ("status", task.status.clone().into()),
        ("reviewStatus", "none".into()),
        ("depth", number(0.0)),
        ("dependsOn", Value::Array(Vec::new())),
        ("parentId", Value::Null),
        ("result", text_or_null(task.result.as_ref())),
        ("error", text_or_null(task.error.as_ref())),
        ("startedAt", number(task.created_at)),
        ("completedAt", or_null(task.completed_at)),
        ("retryCount", number(0.0)),
        ("redecompositionCount", number(0.0)),
    ])
}

fn is_route(url: &str, route: &str) -> bool {
    url.strip_prefix(route)
        .is_some_and(|rest| rest.is_empty() || rest.starts_with('?'))
}

/// The reads and the export; `false` when the request is none of them.
pub(super) fn handle(
    url: &str,
    method: &str,
    exchange: &Exchange,
    goal_storage: Option<&Rc<GoalStorage>>,
    task_manager: Option<&Rc<dyn MonitorTaskManager>>,
    activity_log: &MonitorActivityLog,
) -> bool {
    let res = &exchange.res;
    if method == "GET" && is_route(url, "/api/monitor/dag") {
        if let Some(visible) = read_visibility(exchange) {
            let dag = read_dag(goal_storage, task_manager, &visible).unwrap_or(Value::Null);
            json_response(res, 200, &object([("dag", dag)]));
        }
        return true;
    }
    if method == "GET" && is_route(url, "/api/monitor/tasks") {
        if let Some(visible) = read_visibility(exchange) {
            let body = read_tasks(url, goal_storage, task_manager, &visible)
                .unwrap_or_else(|Caught| object([("tasks", Value::Array(Vec::new()))]));
            json_response(res, 200, &body);
        }
        return true;
    }
    if method == "GET"
        && let Some(segment) = task_segment(url, "")
    {
        if let Some(task_id) = task_id_of(segment, res)
            && let Some(visible) = read_visibility(exchange)
        {
            read_task(res, &task_id, goal_storage, task_manager, &visible);
        }
        return true;
    }
    if method == "GET" && is_route(url, "/api/monitor/activity") {
        if let Some(visible) = read_visibility(exchange) {
            read_activity(res, url, activity_log, &visible);
        }
        return true;
    }
    if method == "POST" && is_route(url, "/api/monitor/export") {
        if let Some(visible) = read_visibility(exchange) {
            match export(goal_storage, task_manager, activity_log, &visible) {
                Ok(markdown) => {
                    json_response(res, 200, &object([("markdown", markdown.into())]));
                }
                Err(Caught) => json_response(
                    res,
                    500,
                    &object([("error", "Failed to generate export".into())]),
                ),
            }
        }
        return true;
    }
    false
}

fn read_dag(
    goal_storage: Option<&Rc<GoalStorage>>,
    task_manager: Option<&Rc<dyn MonitorTaskManager>>,
    visible: &Visible,
) -> Result<Value, Caught> {
    if let Some(goals) = goal_storage
        && let Some(tree) = visible_active_trees(goals, visible)?.first()
    {
        return Ok(serialize_dag(tree));
    }
    let tasks = visible_tasks(task_manager, visible)?;
    Ok(if tasks.is_empty() {
        Value::Null
    } else {
        serialize_standalone_dag(&tasks)
    })
}

fn read_tasks(
    url: &str,
    goal_storage: Option<&Rc<GoalStorage>>,
    task_manager: Option<&Rc<dyn MonitorTaskManager>>,
    visible: &Visible,
) -> Result<Value, Caught> {
    let params = search_params(url);
    let root_id = params.get("rootId").map(str::to_owned);
    let mut tree = None;
    if let Some(goals) = goal_storage {
        match root_id.as_deref().filter(|r| !r.is_empty()) {
            // Another identity's tree is answered exactly like an unknown root.
            Some(root) => {
                tree = goals
                    .get_tree(root)
                    .map_err(|_| Caught)?
                    .filter(|t| visible(Some(&t.session_id)));
            }
            None => tree = visible_active_trees(goals, visible)?.into_iter().next(),
        }
    }
    if let Some(tree) = tree {
        let tasks = tree
            .nodes
            .iter()
            // The root is a meta node.
            .filter(|(id, _)| **id != tree.root_id)
            .map(|(_, node)| {
                object([
                    ("id", node.id.clone().into()),
                    ("task", node.task.clone().into()),
                    ("status", node.status.as_str().into()),
                    (
                        "reviewStatus",
                        node.review_status
                            .as_ref()
                            .map_or("none", ReviewStatus::as_str)
                            .into(),
                    ),
                    ("depth", number(node.depth)),
                    ("dependsOn", ids(&node.depends_on)),
                    ("parentId", parent(node)),
                    ("startedAt", or_null(node.started_at)),
                    ("completedAt", or_null(node.completed_at)),
                    ("retryCount", number(node.retry_count.unwrap_or(0.0))),
                ])
            })
            .collect();
        return Ok(object([
            ("rootId", tree.root_id.clone().into()),
            ("tasks", Value::Array(tasks)),
        ]));
    }

    let active = visible_tasks(task_manager, visible)?;
    let Some(first) = active.first() else {
        return Ok(object([("tasks", Value::Array(Vec::new()))]));
    };
    let wanted = root_id.as_deref().filter(|r| !r.is_empty());
    let scoped = active
        .iter()
        .filter(|task| wanted.is_none_or(|root| task.id == root))
        .map(serialize_standalone_task)
        .collect();
    Ok(object([
        (
            "rootId",
            root_id.clone().unwrap_or_else(|| first.id.clone()).into(),
        ),
        ("tasks", Value::Array(scoped)),
    ]))
}

fn read_task(
    res: &Response,
    task_id: &str,
    goal_storage: Option<&Rc<GoalStorage>>,
    task_manager: Option<&Rc<dyn MonitorTaskManager>>,
    visible: &Visible,
) {
    let found = || -> Result<Option<(Value, String)>, Caught> {
        if let Some(goals) = goal_storage {
            for tree in visible_active_trees(goals, visible)? {
                if let Some(detail) = serialize_task_detail(&tree, task_id) {
                    return Ok(Some((detail, tree.root_id.clone())));
                }
            }
        }
        let tasks = active_standalone_tasks(task_manager).map_err(|_| Caught)?;
        Ok(tasks
            .iter()
            .find(|task| {
                task.id == task_id
                    && visible(Some(&task_origin(task.user_id.as_deref(), &task.chat_id)))
            })
            .map(|task| (serialize_standalone_task(task), task.id.clone())))
    };
    match found() {
        Ok(Some((task, root_id))) => json_response(
            res,
            200,
            &object([("task", task), ("rootId", root_id.into())]),
        ),
        Ok(None) => json_response(res, 404, &object([("error", "Task not found".into())])),
        Err(Caught) => json_response(
            res,
            500,
            &object([("error", "Failed to retrieve task".into())]),
        ),
    }
}

fn read_activity(res: &Response, url: &str, log: &MonitorActivityLog, visible: &Visible) {
    let params = search_params(url);
    let limit = match params.get("limit").filter(|l| !l.is_empty()) {
        Some(limit) => {
            let parsed = sb_js::number::parse_int(limit, 10);
            let parsed = if parsed == 0.0 || parsed.is_nan() {
                50.0
            } else {
                parsed
            };
            parsed.min(MAX_ACTIVITY_ENTRIES as f64).max(1.0)
        }
        None => 50.0,
    };
    let entries = log.get_recent(MAX_ACTIVITY_ENTRIES as f64);
    let seen: Vec<Value> = entries
        .iter()
        .filter(|entry| visible(entry.conversation_id.as_deref()))
        .map(MonitorActivityEntry::to_value)
        .collect();
    let skip = seen.len().saturating_sub(limit as usize);
    let entries = seen.into_iter().skip(skip).collect();
    json_response(res, 200, &object([("entries", Value::Array(entries))]));
}

fn status_icon(status: &str) -> &'static str {
    match status {
        "completed" => "[done]",
        "failed" => "[FAIL]",
        "executing" => "[....]",
        "skipped" => "[skip]",
        _ => "[    ]",
    }
}

/// The markdown of the lines, each added as text of the original's strings.
#[derive(Default)]
struct Lines(Vec<JsString>);

impl Lines {
    fn push(&mut self, line: impl Into<JsString>) {
        self.0.push(line.into());
    }

    fn row(&mut self, parts: &[&JsString]) {
        let mut line = JsString::from("");
        for part in parts {
            line = sb_js::js_concat(&[&line, part]);
        }
        self.0.push(line);
    }

    fn join(&self) -> JsString {
        sb_js::js_join(&self.0, "\n")
    }
}

fn text(value: impl Into<JsString>) -> JsString {
    value.into()
}

fn iso(at: f64) -> Result<String, Caught> {
    sb_js::date::to_iso_string(at).ok_or(Caught)
}

fn export(
    goal_storage: Option<&Rc<GoalStorage>>,
    task_manager: Option<&Rc<dyn MonitorTaskManager>>,
    activity_log: &MonitorActivityLog,
    visible: &Visible,
) -> Result<JsString, Caught> {
    let mut lines = Lines::default();
    lines.push("# Monitor Export");
    lines.push("");
    if let Some(goals) = goal_storage
        && let Some(tree) = visible_active_trees(goals, visible)?.first()
    {
        let progress = calculate_progress(tree);
        lines.row(&[&text("**Goal:** "), &tree.task_description]);
        lines.push(format!("**Root ID:** {}", tree.root_id));
        lines.push("");

        let rows: Vec<&GoalNode> = tree
            .nodes
            .iter()
            .filter(|(id, _)| **id != tree.root_id)
            .map(|(_, node)| node)
            .collect();
        let count = |status: &str| rows.iter().filter(|n| n.status.as_str() == status).count();

        lines.push("## DAG Summary");
        lines.push("");
        lines.push("| Metric | Value |");
        lines.push("|--------|-------|");
        lines.push(format!("| Total tasks | {} |", rows.len()));
        lines.push(format!("| Completed | {} |", count("completed")));
        lines.push(format!("| Failed | {} |", count("failed")));
        lines.push(format!(
            "| Progress | {}% |",
            sb_js::number::number_to_string(progress.percentage)
        ));
        lines.push("");

        lines.push("## Tasks");
        lines.push("");
        lines.push("| Status | Task | Depth |");
        lines.push("|--------|------|-------|");
        for node in &rows {
            lines.row(&[
                &text(format!("| {} | ", status_icon(node.status.as_str()))),
                &node.task,
                &text(format!(
                    " | {} |",
                    sb_js::number::number_to_string(node.depth)
                )),
            ]);
        }
        lines.push("");

        // Review results from recent activity.
        let reviews: Vec<MonitorActivityEntry> = activity_log
            .get_recent(MAX_ACTIVITY_ENTRIES as f64)
            .into_iter()
            .filter(|e| visible(e.conversation_id.as_deref()) && e.action.contains("review"))
            .collect();
        if !reviews.is_empty() {
            lines.push("## Review Results");
            lines.push("");
            for entry in &reviews {
                let task = entry
                    .task_id
                    .as_deref()
                    .filter(|t| !t.is_empty())
                    .map(|t| format!(" (task: {t})"))
                    .unwrap_or_default();
                lines.row(&[
                    &text(format!("- **{}**{task}: ", entry.action)),
                    &entry.detail,
                ]);
            }
            lines.push("");
        }
    } else {
        let active = visible_tasks(task_manager, visible)?;
        if active.is_empty() {
            return Ok("# Monitor Export\n\nNo active monitor items.\n".into());
        }
        lines.push("## Active Tasks");
        lines.push("");
        lines.push("| Status | Task | Updated |");
        lines.push("|--------|------|---------|");
        for task in &active {
            lines.row(&[
                &text(format!("| {} | ", status_icon(&task.status))),
                &task.title,
                &text(format!(" | {} |", iso(task.updated_at)?)),
            ]);
        }
        lines.push("");
    }
    lines.push("---");
    lines.push(format!("*Exported at {}*", iso(sb_rt::date_now())?));
    lines.push("");
    Ok(lines.join())
}
