//! What the replay tests share: fixture values in, fixture values out, and goal trees.

#![allow(dead_code, unused_imports, clippy::unwrap_used)]

use sb_contracts::goals::types::{GoalNode, GoalNodes, GoalStatus, GoalTree, ReviewStatus};
use sb_js::JsString;
use sb_js::json::{Object, Value};
pub use sb_replay::number;

pub fn fixture(name: &str) -> std::path::PathBuf {
    std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../fixtures/sb-goals/W6-GOAL")
        .join(name)
}

pub fn get<'a>(value: &'a Value, key: &str) -> Option<&'a Value> {
    value.get(key).filter(|v| !matches!(v, Value::Null))
}

pub fn js(value: &Value, key: &str) -> JsString {
    opt_js(value, key).unwrap_or_else(|| panic!("no text {key}"))
}

pub fn opt_js(value: &Value, key: &str) -> Option<JsString> {
    get(value, key).map(|v| v.as_str().unwrap().clone())
}

pub fn text(value: &Value, key: &str) -> String {
    js(value, key).to_string_lossy()
}

pub fn opt_text(value: &Value, key: &str) -> Option<String> {
    opt_js(value, key).map(|s| s.to_string_lossy())
}

pub fn num(value: &Value, key: &str) -> f64 {
    opt_num(value, key).unwrap_or_else(|| panic!("no number {key}"))
}

pub fn opt_num(value: &Value, key: &str) -> Option<f64> {
    get(value, key).map(sb_replay::to_number)
}

pub fn flag(value: &Value, key: &str) -> bool {
    matches!(get(value, key), Some(Value::Bool(true)))
}

pub fn list<'a>(value: &'a Value, key: &str) -> &'a [Value] {
    value.get(key).and_then(Value::as_array).unwrap()
}

pub fn string(value: impl Into<JsString>) -> Value {
    Value::String(value.into())
}

pub fn or_null<T>(value: Option<T>, f: impl FnOnce(T) -> Value) -> Value {
    value.map_or(Value::Null, f)
}

pub fn array<T>(items: impl IntoIterator<Item = T>, f: impl FnMut(T) -> Value) -> Value {
    Value::Array(items.into_iter().map(f).collect())
}

pub fn record(properties: Vec<(&str, Value)>) -> Value {
    Value::Object(properties.into_iter().collect::<Object>())
}

/// A node of a fixture tree; `createdAt` and `updatedAt` are offsets from `now`.
pub fn node(value: &Value, now: f64) -> GoalNode {
    GoalNode {
        id: text(value, "id"),
        parent_id: opt_text(value, "parentId"),
        task: js(value, "task"),
        depends_on: list(value, "dependsOn")
            .iter()
            .map(|d| d.as_str().unwrap().to_string_lossy())
            .collect(),
        depth: num(value, "depth"),
        status: GoalStatus::parse(&text(value, "status")).unwrap(),
        result: opt_js(value, "result"),
        error: opt_js(value, "error"),
        created_at: now + num(value, "createdAt"),
        updated_at: now + num(value, "updatedAt"),
        started_at: opt_num(value, "startedAt"),
        completed_at: opt_num(value, "completedAt"),
        retry_count: opt_num(value, "retryCount"),
        redecomposition_count: opt_num(value, "redecompositionCount"),
        review_status: opt_text(value, "reviewStatus").and_then(|s| ReviewStatus::parse(&s)),
        review_iterations: opt_num(value, "reviewIterations"),
    }
}

pub fn tree(value: &Value, now: f64) -> GoalTree {
    let mut nodes = GoalNodes::new();
    for item in list(value, "nodes") {
        let node = node(item, now);
        nodes.set(node.id.clone(), node);
    }
    GoalTree {
        root_id: text(value, "rootId"),
        session_id: text(value, "sessionId"),
        task_description: js(value, "task"),
        nodes,
        created_at: now + num(value, "createdAt"),
        plan_summary: opt_js(value, "planSummary"),
    }
}

/// Moves the virtual clock forward until `Date.now() % 1000` is `remainder`.
pub fn clock_at(remainder: f64) {
    let now = sb_rt::date_now();
    let ahead = (remainder - now % 1000.0 + 1000.0) % 1000.0;
    sb_rt::pass_virtual_time(ahead as u64);
}

pub mod kit;
