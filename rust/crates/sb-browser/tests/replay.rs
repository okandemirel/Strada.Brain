//! The scenarios recorded from `browser-automation.ts` (rust/fixtures/sb-browser/W6-BRW).

mod world;

use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::rc::Rc;

use sb_browser::agents::tools::browser_automation::BrowserAutomationTool;
use sb_contracts::agents::tools::tool_core_interface::{ToolContext, ToolExecutionResult};
use sb_js::JsString;
use sb_js::json::{self, Object, Value};
use sb_log::logger::{create_logger, get_log_ring_buffer, get_logger};
use sb_replay::{Case, Outcome, TempDir, assert_replay, object};
use sb_rt::{Task, set_timeout, sleep, start};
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
        if rest == part {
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

/// The recording holds `undefined` as `{ "$js": "undefined" }`, and `-0` likewise.
fn revive(value: &Value) -> Value {
    if let Some(name) = value.get("$js").and_then(Value::as_str) {
        return match name.to_string_lossy().as_str() {
            "undefined" => Value::Undefined,
            "-0" => Value::Number(-0.0),
            other => panic!("a value of the kind {other}"),
        };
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

/// One call of the tool.
fn call(tool: &Rc<BrowserAutomationTool>, step: &Value, root: &str) -> Task<Value> {
    let string = |key: &str| {
        step.get(key)
            .and_then(Value::as_str)
            .map(|s| s.to_string_lossy())
    };
    let input = strings(&step.get("exec").cloned().unwrap_or_default(), &|s| {
        s.replace("$P", root)
    });
    let Value::Object(ref input) = input else {
        panic!("an input that is no object");
    };
    let context = ToolContext {
        project_path: root.to_owned(),
        working_directory: root.to_owned(),
        read_only: matches!(step.get("readOnly"), Some(Value::Bool(true))),
        chat_id: string("chat"),
        user_id: string("user"),
        session_id: string("session"),
        ..ToolContext::default()
    };
    let (tool, input) = (tool.clone(), input.clone());
    start(async move { result_value(&tool.run(input, context).await) })
}

/// What the task gives, or that it hangs: two hours of the scenario's clock are the limit.
async fn reach<T: Clone + 'static>(timed: bool, task: Task<T>) -> Option<T> {
    if !timed {
        return Some(task.await);
    }
    let first = Task::pending();
    let late = first.clone();
    let limit = set_timeout(7_200_000.0, move || late.settle(None));
    let settled = first.clone();
    start(async move {
        let value = task.await;
        if settled.peek().is_none() {
            settled.settle(Some(value));
        }
    });
    let value = first.await;
    limit.clear();
    value
}

/// Where a scenario's own process finds the scenario and leaves its outcome.
const CASE: &str = "SB_BROWSER_CASE";

/// Runs a scenario with environment variables in a process of its own.
fn run_apart(scenario: &Value, env: &Object) -> Outcome {
    let dir = TempDir::new().expect("a temporary folder");
    let path = dir.join("case.json");
    std::fs::write(&path, json::stringify(scenario).expect("JSON")).expect("the scenario");
    let status = Command::new(std::env::current_exe().expect("this program"))
        .args(["--exact", "a_scenario_in_its_own_process"])
        .env(CASE, &path)
        .envs(env.iter().map(|(name, value)| {
            let value = value.as_str().expect("a text").to_string_lossy();
            (name.to_string_lossy(), value)
        }))
        .stdout(Stdio::null())
        .status()
        .expect("the process");
    assert!(status.success(), "the scenario's process failed");
    let out = std::fs::read_to_string(dir.join("case.json.out")).expect("the outcome");
    Outcome::Ok(json::parse(&out).expect("JSON"))
}

#[test]
fn a_scenario_in_its_own_process() {
    let Ok(path) = std::env::var(CASE) else {
        return;
    };
    let logs = TempDir::new().expect("a temporary folder");
    create_logger("debug", &logs.join("test.log")).expect("a logger");
    let scenario = json::parse(&std::fs::read_to_string(&path).expect("the scenario"));
    let Outcome::Ok(out) = run_here(scenario.expect("JSON")) else {
        panic!("a scenario always has an outcome");
    };
    std::fs::write(format!("{path}.out"), json::stringify(&out).expect("JSON"))
        .expect("the outcome");
}

fn run(case: &Case) -> Outcome {
    match case.input.get("env") {
        Some(Value::Object(env)) => run_apart(&case.input, env),
        _ => run_here(case.input.clone()),
    }
}

fn run_here(scenario: Value) -> Outcome {
    let scenario = revive(&scenario);
    let out = sb_rt::run(async move {
        let dir = TempDir::new().expect("a temporary folder");
        std::fs::write(dir.join("exists.txt"), "old").expect("a file");
        let root = sb_log::node_fs::canonicalize(dir.join("."))
            .expect("the folder")
            .to_string_lossy()
            .into_owned();
        let world = World::new(scenario.clone());
        let logger = get_logger().expect("a logger");
        let mark = format!("mark {root}");
        let _ = logger.debug(mark.as_str(), None);
        let timed = scenario.get("timed").is_some();
        let loose = scenario.get("loose").is_some();
        if timed {
            sb_rt::use_virtual_time();
        }
        let tool = Rc::new(BrowserAutomationTool::new(world.deps()).expect("the tool"));
        let mut results = Vec::new();
        let steps = match scenario.get("steps") {
            Some(Value::Array(steps)) => steps.clone(),
            _ => Vec::new(),
        };
        for step in steps {
            let from = world.trace.0.borrow().len();
            let mut result = Value::Null;
            if step.get("exec").is_some() {
                let call = call(&tool, &step, &root);
                result = reach(timed, call).await.unwrap_or_else(|| text("hangs"));
            } else if let Some(Value::Array(steps)) = step.get("together") {
                let calls: Vec<_> = steps.iter().map(|s| call(&tool, s, &root)).collect();
                let all = start(async move {
                    let mut all = Vec::new();
                    for call in calls {
                        all.push(call.await);
                    }
                    Value::Array(all)
                });
                result = reach(timed, all).await.unwrap_or_else(|| text("hangs"));
            } else if let Some(Value::Number(ms)) = step.get("sleep") {
                sleep(*ms).await;
            } else {
                let id = step.get("close").and_then(Value::as_str);
                let id = id.map(|id| id.to_string_lossy());
                let tool = tool.clone();
                let outcome = start(async move {
                    match id {
                        Some(id) => tool.close_session(&id).await,
                        None => tool.dispose().await,
                    }
                });
                match reach(timed, outcome).await {
                    Some(Ok(())) => {}
                    Some(Err(e)) => result = object([("threw", text(e.message))]),
                    None => result = text("hangs"),
                }
            }
            settle().await;
            let calls = world.trace.0.borrow()[from..].to_vec();
            results.push(if loose {
                object([("result", result)])
            } else {
                object([("result", result), ("calls", Value::Array(calls))])
            });
        }
        let _ = reach(timed, start(async move { tool.dispose().await })).await;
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
        let mut out = vec![("results", Value::Array(results))];
        if !loose {
            out.push(("logs", Value::Array(logs)));
        }
        out.push(("files", Value::Array(left)));
        let out = Value::Object(
            out.into_iter()
                .map(|(k, v)| (JsString::from(k), v))
                .collect::<Object>(),
        );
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
    for file in ["scenarios.json", "heldout.json", "timed.json"] {
        assert_replay(&fixture(file), run);
    }
    // Other recordings, named by the caller (`SB_SEED=… record.mjs record.ts <file>`).
    if let Ok(file) = std::env::var("SB_BROWSER_FIXTURE") {
        assert_replay(&fixture(&file), run);
    }
}
