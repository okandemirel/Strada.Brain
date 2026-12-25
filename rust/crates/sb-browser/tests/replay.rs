//! The scenarios recorded from `browser-automation.ts` (rust/fixtures/sb-browser/W6-BRW).

mod world;

use std::path::PathBuf;
use std::rc::Rc;

use sb_browser::agents::tools::browser_automation::BrowserAutomationTool;
use sb_contracts::agents::tools::tool_core_interface::{ToolContext, ToolExecutionResult};
use sb_js::json::{self, Object, Value};
use sb_log::logger::{create_logger, get_log_ring_buffer, get_logger};
use sb_replay::{Case, Outcome, TempDir, assert_replay, object};
use world::{World, files, text};

fn fixture(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../fixtures/sb-browser/W6-BRW")
        .join(name)
}

/// The value with `change` applied to every string in it.
fn strings(value: &Value, change: &dyn Fn(&str) -> String) -> Value {
    match value {
        Value::String(s) => match s.to_utf8() {
            Some(s) => text(change(&s)),
            None => value.clone(),
        },
        Value::Array(items) => Value::Array(items.iter().map(|v| strings(v, change)).collect()),
        Value::Object(o) => Value::Object(
            o.iter()
                .map(|(k, v)| (k.clone(), strings(v, change)))
                .collect::<Object>(),
        ),
        other => other.clone(),
    }
}

/// The runs of digits after `prefix`, or of letters and digits, replaced by `by`.
fn mask(value: &str, prefix: &str, digits: bool, by: &str) -> String {
    let mut parts = value.split(prefix);
    let mut out = parts.next().unwrap_or_default().to_owned();
    for part in parts {
        let rest = part.trim_start_matches(|c: char| {
            c.is_ascii_digit() || (!digits && c.is_ascii_alphanumeric())
        });
        if rest.len() == part.len() {
            out.push_str(prefix);
        } else {
            out.push_str(by);
        }
        out.push_str(rest);
    }
    out
}

fn result_value(result: &ToolExecutionResult) -> Value {
    let mut out = Object::new();
    out.insert("content", Value::String(result.content.clone()));
    if let Some(is_error) = result.is_error {
        out.insert("isError", Value::Bool(is_error));
    }
    if let Some(metadata) = &result.metadata {
        out.insert("metadata", Value::Object(metadata.extra.clone()));
    }
    Value::Object(out)
}

/// The recording holds `undefined` as `{ "$js": "undefined" }`.
fn revive(value: &Value) -> Value {
    if value.get("$js").is_some() {
        return Value::Undefined;
    }
    match value {
        Value::Array(items) => Value::Array(items.iter().map(revive).collect()),
        Value::Object(o) => Value::Object(
            o.iter()
                .map(|(k, v)| (k.clone(), revive(v)))
                .collect::<Object>(),
        ),
        other => other.clone(),
    }
}

async fn settle() {
    for _ in 0..50 {
        sb_rt::set_immediate().await;
    }
}

fn run(case: &Case) -> Outcome {
    let scenario = revive(&case.input);
    let out = sb_rt::run(async move {
        let dir = TempDir::new().expect("a temporary folder");
        std::fs::write(dir.join("exists.txt"), "old").expect("a file");
        let root = std::fs::canonicalize(dir.join("."))
            .expect("the folder")
            .to_string_lossy()
            .into_owned();
        let world = World::new(scenario.clone());
        let logger = get_logger().expect("a logger");
        let mark = format!("mark {root}");
        let _ = logger.debug(mark.as_str(), None);
        let tool = BrowserAutomationTool::new(world.deps()).expect("the tool");
        let mut results = Vec::new();
        let steps = match scenario.get("steps") {
            Some(Value::Array(steps)) => steps.clone(),
            _ => Vec::new(),
        };
        for step in steps {
            let from = world.trace.0.borrow().len();
            let string = |key: &str| {
                step.get(key)
                    .and_then(Value::as_str)
                    .map(|s| s.to_string_lossy())
            };
            let mut result = Value::Null;
            if let Some(input) = step.get("exec") {
                let input = strings(input, &|s| s.replace("$P", &root));
                let Value::Object(ref input) = input else {
                    panic!("an input that is no object");
                };
                let context = ToolContext {
                    project_path: root.clone(),
                    working_directory: root.clone(),
                    read_only: matches!(step.get("readOnly"), Some(Value::Bool(true))),
                    chat_id: string("chat"),
                    user_id: string("user"),
                    session_id: string("session"),
                    ..ToolContext::default()
                };
                result = result_value(&tool.run(input.clone(), context).await);
            } else {
                let outcome = match string("close") {
                    Some(id) => tool.close_session(&id).await,
                    None => tool.dispose().await,
                };
                if let Err(e) = outcome {
                    result = object([("threw", text(e.message))]);
                }
            }
            settle().await;
            let calls = world.trace.0.borrow()[from..].to_vec();
            results.push(object([("result", result), ("calls", Value::Array(calls))]));
        }
        let _ = tool.dispose().await;
        let ring = get_log_ring_buffer();
        let start = ring
            .iter()
            .rposition(|e| e.message == mark.as_str())
            .map_or(0, |at| at + 1);
        let logs = ring[start..]
            .iter()
            .map(|e| {
                Value::Array(vec![
                    text(e.level.name()),
                    Value::String(e.message.clone()),
                    e.meta.clone().map_or(Value::Null, Value::Object),
                ])
            })
            .collect();
        // Two screenshots within one millisecond share a name, so how many are left is the
        // clock's.
        let mut left = files(std::path::Path::new(&root), "");
        for entry in &mut left {
            *entry = strings(entry, &|s| mask(s, "screenshot-", true, "screenshot-$T"));
        }
        left.dedup();
        let out = object([
            ("results", Value::Array(results)),
            ("logs", Value::Array(logs)),
            ("files", Value::Array(left)),
        ]);
        let out = strings(&out, &|s| {
            let s = s.replace(&root, "$P");
            let s = mask(&s, "strada-browser-", false, "$SPOOL");
            mask(&s, "screenshot-", true, "screenshot-$T")
        });
        // As the recording: what JSON would lose is gone.
        let out = json::stringify(&out).expect("a JSON value");
        Rc::new(json::parse(&out).expect("its own JSON"))
    })
    .expect("a runtime");
    Outcome::Ok(Rc::unwrap_or_clone(out))
}

#[test]
fn every_recorded_scenario_replays_equal() {
    let logs = TempDir::new().expect("a temporary folder");
    create_logger("debug", &logs.join("test.log")).expect("a logger");
    // `heldout.json` was drawn from another seed after the port was written.
    for file in ["scenarios.json", "heldout.json"] {
        assert_replay(&fixture(file), run);
    }
    // Other recordings, named by the caller (`SB_SEED=… record.mjs record.ts <file>`).
    if let Ok(file) = std::env::var("SB_BROWSER_FIXTURE") {
        assert_replay(&fixture(&file), run);
    }
}
