//! Replays what `rust/fixtures/sb-nodehost/record.ts` recorded from the TypeScript original.

// Test code may unwrap.
#![allow(clippy::unwrap_used)]

mod common;
#[path = "common/tool.rs"]
mod tool;

use std::cell::Cell;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::{Mutex, PoisonError};

use common::{TempDir, helper};
use sb_contracts::agents::tools::tool_core_interface::{ToolContext, ToolExecutionResult};
use sb_contracts::agents::tools::tool_interface::ITool;
use sb_js::json::{Object, Value, parse, stringify};
use sb_log::{create_logger, get_log_ring_buffer};
use sb_nodehost::agents::plugins::plugin_loader::PluginLoader;
use sb_nodehost::core::strada_mcp_tool_loader::{
    McpRawTool, McpThrown, McpToolMetadata, McpToolResult, RegisteredMetadata,
    coerce_declared_types, file_based_alternative, register_strada_mcp_tools,
    resolve_allowed_paths,
};
use sb_nodehost::helper::HelperPlugins;
use sb_nodehost::mcp::mcp_client::{
    McpConnection, McpServerConfig, OutputSchemas, connect_mcp_server, namespaced_tool_names,
};
use sb_replay::{Case, Outcome, assert_replay, object};
use sb_rt::Task;
use tool::{FakeRegistry, FakeTool};

fn fixtures() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/sb-nodehost")
}

fn text(value: &Value) -> String {
    value
        .as_str()
        .map_or_else(String::new, |s| s.to_string_lossy())
}

fn member<'a>(value: &'a Value, key: &str) -> &'a Value {
    static NULL: Value = Value::Null;
    value.get(key).unwrap_or(&NULL)
}

fn items(value: &Value) -> Vec<Value> {
    value.as_array().map(<[Value]>::to_vec).unwrap_or_default()
}

fn as_object(value: &Value) -> Object {
    let mut value = value.clone();
    match &mut value {
        Value::Object(object) => std::mem::take(object),
        _ => Object::new(),
    }
}

fn strings(list: &[String]) -> Value {
    Value::from(
        list.iter()
            .map(|s| Value::from(s.as_str()))
            .collect::<Vec<_>>(),
    )
}

/// The log lines since `mark` that `keep` picks, without their time.
fn logged(mark: usize, keep: fn(&str) -> bool, root: Option<&str>) -> Value {
    let entries = get_log_ring_buffer();
    let out: Vec<Value> = entries
        .iter()
        .skip(mark)
        .filter(|e| keep(&e.message.to_string_lossy()))
        .map(|e| {
            let line = object([
                ("level", Value::from(e.level.name())),
                ("message", Value::String(e.message.clone())),
                ("meta", e.meta.clone().map_or(Value::Null, Value::Object)),
            ]);
            let mut line = stringify(&line).unwrap();
            if let Some(root) = root {
                line = line.replace(root, "<root>");
            }
            parse(&line).unwrap()
        })
        .collect();
    Value::from(out)
}

fn optional(entries: Vec<(&str, Option<Value>)>) -> Value {
    Value::Object(
        entries
            .into_iter()
            .filter_map(|(k, v)| Some((k.to_owned(), v?)))
            .collect(),
    )
}

fn said(result: &ToolExecutionResult) -> Value {
    let metadata = result.metadata.as_ref().map(|m| {
        optional(vec![
            ("executionTimeMs", m.execution_time_ms.map(Value::from)),
            ("filesAffected", m.files_affected.as_deref().map(strings)),
        ])
    });
    optional(vec![
        ("content", Some(Value::String(result.content.clone()))),
        ("isError", result.is_error.map(Value::from)),
        ("metadata", metadata),
    ])
}

fn metadata_of(value: &Value) -> McpToolMetadata {
    let flag = |key: &str| match value.get(key) {
        Some(Value::Bool(b)) => Some(*b),
        _ => None,
    };
    McpToolMetadata {
        category: value.get("category").map(text),
        requires_bridge: flag("requiresBridge"),
        dangerous: flag("dangerous"),
        read_only: flag("readOnly"),
        ..McpToolMetadata::default()
    }
}

fn registered(metadata: &RegisteredMetadata) -> Value {
    optional(vec![
        ("category", Some(Value::from(metadata.category.as_str()))),
        ("dangerous", metadata.dangerous.map(Value::from)),
        (
            "requiresConfirmation",
            metadata.requires_confirmation.map(Value::from),
        ),
        ("readOnly", metadata.read_only.map(Value::from)),
        ("dependencies", Some(strings(&metadata.dependencies))),
        ("requiresBridge", metadata.requires_bridge.map(Value::from)),
        ("available", metadata.available.map(Value::from)),
        (
            "availabilityReason",
            metadata.availability_reason.clone().map(Value::String),
        ),
    ])
}

/// The answer of the recorded tool.
fn behaviour(behave: &Value) -> Result<McpToolResult, McpThrown> {
    if text(member(behave, "kind")) == "throw" {
        return Err(McpThrown {
            message: member(behave, "message").as_str().unwrap().clone(),
            issues: behave.get("issues").cloned(),
        });
    }
    let result = member(behave, "result");
    let metadata = member(result, "metadata");
    Ok(McpToolResult {
        content: member(result, "content").clone(),
        is_error: match result.get("isError") {
            Some(Value::Bool(b)) => Some(*b),
            _ => None,
        },
        execution_time_ms: metadata.get("executionTimeMs").and_then(Value::as_number),
        files_affected: metadata
            .get("filesAffected")
            .map(|v| items(v).iter().map(text).collect()),
    })
}

fn masked_elapsed(content: &str) -> String {
    let Some((head, tail)) = content.split_once("elapsed=") else {
        return content.to_owned();
    };
    let rest = tail.trim_start_matches(|c: char| c.is_ascii_digit());
    format!("{head}elapsed=0{rest}")
}

async fn adapter(input: Value) -> Value {
    let behave = member(&input, "behave").clone();
    let fake = FakeTool::with_schema(
        &text(member(&input, "name")),
        &stringify(member(&input, "schema")).unwrap(),
        metadata_of(member(&input, "metadata")),
        move |_, _, _| {
            let task = Task::pending();
            task.settle(behaviour(&behave));
            task
        },
    );
    let registry = FakeRegistry {
        taken: if member(&input, "taken") == &Value::Bool(true) {
            vec![fake.name.clone()]
        } else {
            Vec::new()
        },
        ..FakeRegistry::default()
    };
    let tools: Vec<Rc<dyn McpRawTool>> = vec![fake.clone()];
    let result = register_strada_mcp_tools(&registry, &tools, None).unwrap();
    let result = object([
        ("registered", Value::from(result.registered as f64)),
        ("skipped", Value::from(result.skipped as f64)),
        ("shadowed", strings(&result.shadowed)),
    ]);
    let first = registry
        .registered
        .borrow()
        .first()
        .map(|(tool, metadata)| (tool.clone(), registered(metadata)));
    let Some((tool, metadata)) = first else {
        return object([("result", result), ("metadata", Value::Null)]);
    };
    let context = member(&input, "context");
    let project = text(member(context, "projectPath"));
    let context = ToolContext {
        project_path: project.clone(),
        source_project_path: context.get("sourceProjectPath").map(text),
        working_directory: project,
        read_only: false,
        ..ToolContext::default()
    };
    let answered = tool
        .execute(as_object(member(&input, "input")), context)
        .await
        .unwrap();
    let mut shown = as_object(&said(&answered));
    let content = masked_elapsed(&answered.content.to_string_lossy());
    if content.contains("elapsed=0") {
        shown.insert("content", content.as_str());
    }
    let calls: Vec<Value> = fake
        .calls
        .borrow()
        .iter()
        .map(|(given, seen)| {
            optional(vec![
                ("input", Some(Value::Object(given.clone()))),
                ("projectPath", Some(seen.base.project_path.as_str().into())),
                ("connected", Some(seen.unity_bridge_connected.into())),
                ("allowedPaths", seen.allowed_paths.as_deref().map(strings)),
            ])
        })
        .collect();
    let out = object([
        ("result", result),
        ("metadata", metadata),
        ("said", Value::Object(shown)),
        ("calls", Value::from(calls)),
    ]);
    if !cfg!(windows) {
        return out;
    }
    // `path.resolve` gives the recorded paths the drive and the separators of this system.
    let cwd = || {
        std::env::current_dir()
            .unwrap()
            .to_string_lossy()
            .into_owned()
    };
    let here = sb_js::path::resolve(&["/nonexistent-sb"], cwd);
    // Also as it is spelled in the input that a refusal quotes.
    let quoted = here.replace('\\', "\\\\");
    let out = common::masked(&out, &quoted, "/nonexistent-sb");
    common::masked(&out, &here, "/nonexistent-sb")
}

/// What `connect_mcp_server` of the fake server gives, and what it did.
async fn mcp(input: Value, temp: Rc<TempDir>, number: usize) -> Value {
    let script = member(&input, "script").clone();
    let script_path = temp.write(&format!("{number}.json"), &stringify(&script).unwrap());
    let wire = temp.write(&format!("{number}.wire"), "");
    let mark = get_log_ring_buffer().len();
    let server = fixtures().join("fake-mcp-server.mjs");
    let config = McpServerConfig {
        name: "fake".to_owned(),
        command: "node".to_owned(),
        args: vec![
            server.to_str().unwrap().to_owned(),
            script_path,
            wire.clone(),
        ],
        env: Vec::new(),
        startup_timeout_ms: Some(
            script
                .get("timeoutMs")
                .and_then(Value::as_number)
                .unwrap_or(20_000.0),
        ),
    };
    let schemas: Rc<dyn OutputSchemas> = Rc::new(helper());
    let mut out = Object::new();
    match connect_mcp_server(config, Some(schemas)).await {
        Ok(connection) => {
            out.insert("tools", listed(&connection));
            out.insert("results", invoked(&connection, &script).await);
            connection.close().await;
        }
        Err(error) => {
            out.insert("failed", error.0.as_str());
        }
    }
    sb_rt::sleep(200.0).await;
    let lines: Vec<Value> = std::fs::read_to_string(&wire)
        .unwrap()
        .lines()
        .map(|line| parse(line).unwrap())
        .collect();
    out.insert("wire", Value::from(lines));
    let keep = |m: &str| m.starts_with("[MCP]") && !m.contains("withheld");
    out.insert("logs", logged(mark, keep, None));
    Value::from(out)
}

fn listed(connection: &McpConnection) -> Value {
    let tools: Vec<Value> = connection
        .tools
        .iter()
        .map(|t: &Rc<dyn ITool>| {
            optional(vec![
                ("name", Some(t.name().as_str().into())),
                ("description", Some(t.description().as_str().into())),
                ("inputSchema", Some(Value::Object(t.input_schema()))),
                ("isPlugin", t.is_plugin().map(Value::from)),
            ])
        })
        .collect();
    Value::from(tools)
}

async fn invoked(connection: &McpConnection, script: &Value) -> Value {
    let remote: Vec<String> = script
        .get("list")
        .and_then(|l| l.get("result"))
        .and_then(|r| r.get("tools"))
        .map(|t| items(t).iter().map(|t| text(member(t, "name"))).collect())
        .unwrap_or_default();
    let names = namespaced_tool_names("fake", &remote);
    let mut results = Vec::new();
    for pair in script.get("invoke").map(items).unwrap_or_default() {
        let pair = items(&pair);
        let at = remote.iter().position(|r| *r == text(&pair[0])).unwrap();
        let tool = connection
            .tools
            .iter()
            .find(|t| t.name() == names[at])
            .unwrap();
        let context = ToolContext {
            project_path: "/p".to_owned(),
            working_directory: "/p".to_owned(),
            ..ToolContext::default()
        };
        let answered = tool.execute(as_object(&pair[1]), context).await.unwrap();
        let mut shown = as_object(&said(&answered));
        shown.remove("metadata");
        let timed = answered.metadata.and_then(|m| m.execution_time_ms);
        shown.insert(
            "timed",
            if timed.is_some() {
                "number"
            } else {
                "undefined"
            },
        );
        results.push(Value::Object(shown));
    }
    Value::from(results)
}

async fn plugins(input: Value, temp: Rc<TempDir>, folder: String) -> Value {
    let root = temp.dir(&format!("plugins/{folder}"));
    for (file, content) in as_object(member(&input, "files")).iter() {
        temp.write(
            &format!("plugins/{folder}/{}", file.to_string_lossy()),
            &text(content),
        );
    }
    let mark = get_log_ring_buffer().len();
    let host = helper();
    let loader = PluginLoader::new(&[&root], Rc::new(HelperPlugins(host.clone())));
    let tools = loader.load_all().await.unwrap();
    let names =
        |tools: &[Rc<dyn ITool>]| strings(&tools.iter().map(|t| t.name()).collect::<Vec<_>>());
    let loaded: Vec<Value> = loader
        .get_loaded_plugins()
        .iter()
        .map(|p| {
            object([
                ("name", Value::from(p.manifest.name.as_str())),
                (
                    "path",
                    Value::from(p.path.replace(&root, "<root>").as_str()),
                ),
                ("tools", names(&p.tools)),
            ])
        })
        .collect();
    let out = object([
        ("tools", names(&tools)),
        ("loaded", Value::from(loaded)),
        (
            "logs",
            logged(
                mark,
                |m| m.to_ascii_lowercase().contains("plugin"),
                Some(&root),
            ),
        ),
    ]);
    host.stop();
    if cfg!(windows) {
        return common::masked(&out, &root, "<root>");
    }
    out
}

fn run_case(case: &Case, temp: Rc<TempDir>, number: usize) -> Value {
    let input = case.input.clone();
    match case.op.as_str() {
        "names" => {
            let tools: Vec<String> = items(member(&input, "tools")).iter().map(text).collect();
            strings(&namespaced_tool_names(
                &text(member(&input, "server")),
                &tools,
            ))
        }
        "coerce" => {
            let given = as_object(member(&input, "input"));
            let out = coerce_declared_types(&given, &as_object(member(&input, "schema")));
            object([
                ("same", Value::from(out.is_none())),
                ("out", Value::Object(out.unwrap_or(given))),
            ])
        }
        "allowedPaths" => {
            let configured = member(&input, "configured")
                .as_array()
                .map(|list| list.iter().map(text).collect::<Vec<_>>());
            let project = text(member(&input, "projectPath"));
            resolve_allowed_paths(configured.as_deref(), &project)
                .map_or(Value::Null, |list| strings(&list))
        }
        "alternative" => Value::from(file_based_alternative(&text(member(&input, "name")))),
        "adapter" => sb_rt::run(adapter(input)).unwrap(),
        "mcp" => sb_rt::run(mcp(input, temp, number)).unwrap(),
        "plugins" => {
            let folder = case.name.trim_start_matches("plugins ").replace(' ', "-");
            sb_rt::run(plugins(input, temp, folder)).unwrap()
        }
        other => panic!("unknown op {other}"),
    }
}

fn replay(file: &str) {
    // The log buffer is the process's: one replay at a time.
    static ONE: Mutex<()> = Mutex::new(());
    let _one = ONE.lock().unwrap_or_else(PoisonError::into_inner);
    let temp = Rc::new(TempDir::new("replay"));
    create_logger("debug", &temp.at("log")).unwrap();
    let number = Cell::new(0);
    assert_replay(&fixtures().join(file), |case| {
        number.set(number.get() + 1);
        Outcome::Ok(run_case(case, temp.clone(), number.get()))
    });
}

#[test]
fn replays_the_recorded_cases() {
    replay("cases.json");
}

#[test]
fn replays_the_held_out_cases() {
    replay("heldout.json");
}
