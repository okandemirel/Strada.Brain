//! What the replays of W9-DMN2 share: reading a recorded script, its log lines and its values.

#![allow(clippy::unwrap_used, dead_code)]

use std::cell::Cell;
use std::path::PathBuf;

use sb_contracts::tasks::types::{Task, TaskStatus};
use sb_js::json::{Object, Value, parse};
use sb_replay::{number, object, to_number};

/// The instant every script starts at.
pub const BASE: f64 = 3_823_574_400_000.0;

pub fn fixture(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../fixtures/sb-daemon/W9-DMN2")
        .join(name)
}

pub fn text(s: impl AsRef<str>) -> Value {
    Value::String(s.as_ref().into())
}

/// A member of an object, `undefined` when it has none.
pub fn member<'a>(value: &'a Value, key: &str) -> &'a Value {
    static NONE: Value = Value::Undefined;
    match value {
        Value::Object(o) => o.get(key).unwrap_or(&NONE),
        _ => &NONE,
    }
}

pub fn array<'a>(value: &'a Value, key: &str) -> &'a [Value] {
    match member(value, key) {
        Value::Array(items) => items,
        _ => &[],
    }
}

pub fn string(value: &Value, key: &str) -> Option<String> {
    member(value, key).as_str().map(|s| s.to_string_lossy())
}

pub fn flag(value: &Value, key: &str) -> Option<bool> {
    match member(value, key) {
        Value::Bool(b) => Some(*b),
        _ => None,
    }
}

pub fn num(value: &Value, key: &str) -> Option<f64> {
    match member(value, key) {
        Value::Undefined | Value::Null => None,
        v => Some(to_number(v)),
    }
}

/// An object of the members that are there.
pub fn some<const N: usize>(properties: [(&str, Option<Value>); N]) -> Value {
    let mut out = Object::new();
    for (key, value) in properties {
        if let Some(value) = value {
            out.insert(key, value);
        }
    }
    Value::Object(out)
}

pub fn strings(values: &[String]) -> Value {
    Value::Array(values.iter().map(text).collect())
}

/// The lines logged since `from`, their keys sorted as the script's logger keeps them.
pub fn logged(file: &str, from: &Cell<usize>) -> Value {
    let all = std::fs::read_to_string(file).unwrap_or_default();
    let new = all.split_at(from.get()).1.to_owned();
    // A byte offset into the file.
    #[allow(clippy::disallowed_methods)]
    from.set(from.get() + new.len());
    let lines = new.lines().map(|line| {
        let mut entry = match parse(line).unwrap() {
            Value::Object(ref o) => o.clone(),
            _ => panic!("not a log line: {line}"),
        };
        entry.remove("timestamp");
        entry.remove("service");
        Value::Object(entry)
    });
    Value::Array(lines.collect())
}

pub fn number_or_null(value: Option<f64>) -> Value {
    value.map_or(Value::Null, number)
}

pub fn pair(a: impl Into<Value>, b: impl Into<Value>) -> Value {
    Value::Array(vec![a.into(), b.into()])
}

pub fn one(key: &str, value: Value) -> Value {
    object([(key, value)])
}

pub fn task(id: &str, status: TaskStatus) -> Task {
    Task {
        estimated_cost_usd: None,
        id: id.to_owned(),
        chat_id: "daemon".to_owned(),
        channel_type: "daemon".to_owned(),
        conversation_id: None,
        monitor_scope: None,
        user_id: None,
        goal_root_id: None,
        agent_id: None,
        campaign_id: None,
        title: "task".into(),
        status,
        prompt: "".into(),
        result: None,
        verification: None,
        error: None,
        progress: Vec::new(),
        created_at: 0.0,
        updated_at: 0.0,
        cancel_reason: None,
        completed_at: None,
        parent_id: None,
        origin: None,
        trigger_name: None,
        workspace_policy: None,
        supervisor_mode: None,
        goal_tree: None,
        force_shared_planning: None,
        user_content: None,
        attachments: None,
        orchestrator: None,
    }
}

/// Lets `ms` pass, as the script's clock does: the timers that fall due at the end have fired
/// too.
pub async fn advance(ms: f64) {
    sb_rt::sleep(ms).await;
    sb_rt::set_immediate().await;
}
