//! Replays what `rust/fixtures/sb-nodehost/record-runtime.ts` recorded from the original: a
//! scripted Strada.MCP loaded and used through the real helper, the reconnect clock, plugins
//! loaded again, and MCP servers that misbehave.

// Test code may unwrap.
#![allow(clippy::unwrap_used)]

mod common;
#[path = "common/strada.rs"]
mod strada;

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::{Mutex, PoisonError};

use common::{TempDir, helper, masked};
use sb_config::config::strada_deps::DepsHost;
use sb_contracts::agents::tools::tool_core_interface::{ToolContext, ToolExecutionResult};
use sb_contracts::agents::tools::tool_interface::ITool;
use sb_contracts::core::tool_registry_types::ToolMetadata as BrainToolMetadata;
use sb_js::json::{Object, Value, parse, stringify};
use sb_log::runtime_paths::{Env, Platform};
use sb_log::{create_logger, get_log_ring_buffer};
use sb_nodehost::agents::plugins::plugin_loader::PluginLoader;
use sb_nodehost::core::strada_mcp_tool_loader::{
    BootstrapParts, BridgeClient, BridgeManager, McpThrown, MetadataMap, RegisteredMetadata,
    StradaMcpRuntime, ToolRegistryLike, load_installed_strada_mcp_runtime,
    register_strada_mcp_tools,
};
use sb_nodehost::helper::{HelperPlugins, HelperStradaModules};
use sb_nodehost::mcp::mcp_client::{McpServerConfig, connect_mcp_server};
use sb_replay::{Case, Outcome, assert_replay, object};
use sb_rt::{Task, date_now, detach, sleep, start, use_virtual_time};
use strada::{resolved, runtime_config};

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
    value.as_object().cloned().unwrap_or_default()
}

fn strings(list: impl IntoIterator<Item = String>) -> Value {
    Value::from(
        list.into_iter()
            .map(|s| Value::from(s.as_str()))
            .collect::<Vec<_>>(),
    )
}

/// The members that are there.
fn present<const N: usize>(entries: [(&str, Option<Value>); N]) -> Value {
    Value::Object(
        entries
            .into_iter()
            .filter_map(|(k, v)| Some((k.to_owned(), v?)))
            .collect(),
    )
}

fn or_null(value: Option<impl Into<Value>>) -> Value {
    value.map_or(Value::Null, Into::into)
}

fn threw(message: &str) -> Value {
    object([("threw", Value::from(message))])
}

/// The log lines since `mark`, which moves on.
fn logged(mark: &Cell<usize>) -> Vec<(String, Value, Value)> {
    let entries = get_log_ring_buffer();
    let from = mark.replace(entries.len());
    entries
        .iter()
        .skip(from)
        .filter(|e| !e.message.to_string_lossy().contains("withheld"))
        .map(|e| {
            (
                e.level.name().to_owned(),
                Value::String(e.message.clone()),
                e.meta.clone().map_or(Value::Null, Value::Object),
            )
        })
        .collect()
}

fn log_lines(mark: &Cell<usize>) -> Value {
    let lines = logged(mark).into_iter().map(|(level, message, meta)| {
        object([
            ("level", Value::from(level.as_str())),
            ("message", message),
            ("meta", meta),
        ])
    });
    Value::from(lines.collect::<Vec<_>>())
}

fn here() -> Cell<usize> {
    Cell::new(get_log_ring_buffer().len())
}

fn said(result: &ToolExecutionResult) -> Value {
    let content = result.content.to_string_lossy();
    let content = match content.split_once("elapsed=") {
        Some((head, tail)) => {
            let rest = tail.trim_start_matches(|c: char| c.is_ascii_digit());
            format!("{head}elapsed=0{rest}")
        }
        None => content,
    };
    let metadata = result.metadata.as_ref().map(|m| {
        present([
            ("executionTimeMs", m.execution_time_ms.map(Value::from)),
            ("filesAffected", m.files_affected.clone().map(strings)),
        ])
    });
    present([
        ("content", Some(Value::from(content.as_str()))),
        ("isError", result.is_error.map(Value::from)),
        ("metadata", metadata),
    ])
}

/// The registry, which keeps the metadata map the runtime is bound to.
#[derive(Default)]
struct Registry {
    taken: Vec<String>,
    tools: RefCell<HashMap<String, Rc<dyn ITool>>>,
    metadata: MetadataMap,
    shown: RefCell<Vec<Value>>,
}

impl ToolRegistryLike for Registry {
    fn has(&self, name: &str) -> bool {
        self.taken.iter().any(|t| t == name)
    }

    fn register(&self, tool: Rc<dyn ITool>, given: RegisteredMetadata) {
        let name = tool.name();
        let shown = present([
            ("category", Some(given.category.as_str().into())),
            ("dangerous", given.dangerous.map(Value::from)),
            (
                "requiresConfirmation",
                given.requires_confirmation.map(Value::from),
            ),
            ("readOnly", given.read_only.map(Value::from)),
            ("dependencies", Some(strings(given.dependencies.clone()))),
            ("requiresBridge", given.requires_bridge.map(Value::from)),
            ("available", given.available.map(Value::from)),
            (
                "availabilityReason",
                given.availability_reason.clone().map(Value::String),
            ),
        ]);
        self.shown
            .borrow_mut()
            .push(Value::from(vec![Value::from(name.as_str()), shown]));
        self.metadata.borrow_mut().push((
            name.clone(),
            BrainToolMetadata {
                requires_bridge: given.requires_bridge,
                available: given.available,
                availability_reason: given.availability_reason.map(|r| r.to_string_lossy()),
                description: tool.description(),
                category: given.category,
                dangerous: given.dangerous == Some(true),
                requires_confirmation: given.requires_confirmation == Some(true),
                read_only: given.read_only == Some(true),
                read_only_inferred: None,
                dependencies: Some(given.dependencies),
                control_plane_only: None,
                installed: None,
                name: name.clone(),
            },
        ));
        self.tools.borrow_mut().insert(name, tool);
    }
}

fn status_of(runtime: &StradaMcpRuntime) -> Value {
    let status = match runtime.get_status() {
        Ok(status) => status,
        Err(error) => return threw(&error.to_string()),
    };
    let text = |value: Option<String>| or_null(value.as_deref());
    present([
        ("installed", Some(status.installed.into())),
        ("sourcePath", Some(text(status.source_path))),
        ("version", Some(status.version)),
        ("toolCount", Some((status.tool_count as f64).into())),
        ("resourceCount", Some((status.resource_count as f64).into())),
        ("promptCount", Some((status.prompt_count as f64).into())),
        ("bridgeConfigured", Some(status.bridge_configured.into())),
        ("bridgeConnected", Some(status.bridge_connected.into())),
        ("bridgeState", Some(status.bridge_state.as_str().into())),
        (
            "availableToolCount",
            Some((status.available_tool_count as f64).into()),
        ),
        (
            "unavailableToolCount",
            Some((status.unavailable_tool_count as f64).into()),
        ),
        ("activeEditorPort", Some(or_null(status.active_editor_port))),
        (
            "activeEditorInstanceId",
            Some(text(status.active_editor_instance_id)),
        ),
        (
            "activeEditorProjectName",
            Some(text(status.active_editor_project_name)),
        ),
        (
            "editorSelectionSource",
            Some(text(status.editor_selection_source)),
        ),
        (
            "editorDiscoveryCount",
            Some(status.editor_discovery_count.into()),
        ),
        (
            "bridgeUnavailableReason",
            status.bridge_unavailable_reason.map(Value::String),
        ),
        ("lastError", status.last_error.map(Value::String)),
        (
            "bridgeProtocolVersion",
            status.bridge_protocol_version.map(|v| v.as_str().into()),
        ),
        (
            "bridgeCapabilityMethodCount",
            Some((status.bridge_capability_method_count as f64).into()),
        ),
        ("installSource", Some(or_null(status.install_source))),
        (
            "refusedCopy",
            Some(status.refused_copy.map_or(Value::Null, |(path, reason)| {
                object([
                    ("path", path.as_str().into()),
                    ("reason", reason.as_str().into()),
                ])
            })),
        ),
    ])
}

fn copy(from: &Path, to: &Path) {
    fs::create_dir_all(to).unwrap();
    for entry in fs::read_dir(from).unwrap() {
        let entry = entry.unwrap();
        let target = to.join(entry.file_name());
        if entry.file_type().unwrap().is_dir() {
            copy(&entry.path(), &target);
        } else {
            fs::copy(entry.path(), target).unwrap();
        }
    }
}

/// Writes the scripted package of one scenario.
fn write_install(temp: &TempDir, at: &str, scenario: &Value) -> String {
    let root = temp.dir(at);
    temp.dir(&format!("{at}/Game/Assets"));
    temp.dir(&format!("{at}/lease"));
    copy(
        &fixtures().join("strada-mcp"),
        &temp.path().join(at).join("mcp"),
    );
    fs::rename(format!("{root}/mcp/lib"), format!("{root}/mcp/dist")).unwrap();
    let real = masked(scenario, "<root>", &root);
    fs::write(
        format!("{root}/mcp/scenario.json"),
        stringify(&real).unwrap(),
    )
    .unwrap();
    fs::write(format!("{root}/mcp/trace"), "").unwrap();
    let version = match scenario.get("version") {
        None => Some(Value::from("9.0.0")),
        Some(Value::Null) => None,
        Some(version) => Some(version.clone()),
    };
    let manifest = present([
        ("name", Some("strada-mcp".into())),
        ("type", Some("module".into())),
        ("version", version),
    ]);
    fs::write(
        format!("{root}/mcp/package.json"),
        stringify(&manifest).unwrap(),
    )
    .unwrap();
    for (file, content) in as_object(member(scenario, "files")).iter() {
        fs::write(
            format!("{root}/mcp/{}", file.to_string_lossy()),
            text(content),
        )
        .unwrap();
    }
    for file in items(member(scenario, "without")) {
        fs::remove_file(format!("{root}/mcp/{}", text(&file))).unwrap();
    }
    root
}

/// What each step of an install is seen to do.
struct Seen {
    root: String,
    mark: Cell<usize>,
    registry: Rc<Registry>,
    steps: RefCell<Vec<Value>>,
    last: RefCell<HashMap<&'static str, String>>,
}

impl Seen {
    fn changed(&self, key: &'static str, value: Value) -> Value {
        let text = stringify(&value).unwrap();
        if self.last.borrow_mut().insert(key, text.clone()) == Some(text) {
            return "same".into();
        }
        value
    }

    async fn step(&self, what: &str, out: Value, runtime: Option<&StradaMcpRuntime>) {
        sleep(80.0).await;
        let offered: Vec<Value> = self
            .registry
            .metadata
            .borrow()
            .iter()
            .map(|(name, m)| {
                Value::from(vec![
                    Value::from(name.as_str()),
                    or_null(m.available),
                    or_null(m.availability_reason.as_deref()),
                ])
            })
            .collect();
        let trace = format!("{}/mcp/trace", self.root);
        let lines: Vec<Value> = fs::read_to_string(&trace)
            .unwrap()
            .lines()
            .map(|line| parse(line).unwrap())
            .collect();
        fs::write(&trace, "").unwrap();
        let step = object([
            ("what", what.into()),
            ("out", out),
            ("trace", lines.into()),
            ("logs", log_lines(&self.mark)),
            ("offered", self.changed("offered", offered.into())),
            (
                "status",
                self.changed("status", runtime.map_or(Value::Null, status_of)),
            ),
        ]);
        self.steps
            .borrow_mut()
            .push(masked(&step, &self.root, "<root>"));
    }
}

fn deps_host(temp: &TempDir) -> DepsHost {
    let mut env = Env::new();
    env.insert("HOME".to_owned(), temp.dir("home"));
    DepsHost {
        env,
        cwd: temp.dir("cwd"),
        install_root: temp.at("none/Strada.Brain"),
        platform: Platform::current(),
    }
}

async fn execute(tool: Rc<dyn ITool>, input: Object, context: ToolContext) -> Value {
    match tool.execute(input, context).await {
        Ok(result) => said(&result),
        Err(error) => threw(&error.message),
    }
}

async fn install(scenario: Value, temp: Rc<TempDir>, number: usize) -> Value {
    let root = write_install(&temp, &format!("install{number}"), &scenario);
    let registry = Rc::new(Registry {
        taken: items(member(&scenario, "taken")).iter().map(text).collect(),
        ..Registry::default()
    });
    let seen = Seen {
        root: root.clone(),
        mark: here(),
        registry: registry.clone(),
        steps: RefCell::default(),
        last: RefCell::default(),
    };
    let project = format!("{root}/Game");
    let mut config = runtime_config(
        &project,
        member(&scenario, "autoConnect") != &Value::Bool(false),
    );
    config.strada.mcp_path = Some(format!("{root}/mcp"));
    config.log_level = "debug".to_owned();
    let helper = helper();
    let modules = Rc::new(HelperStradaModules(helper.clone()));
    let loaded = load_installed_strada_mcp_runtime(&deps_host(&temp), config, modules, None).await;
    let runtime = match loaded {
        Ok(runtime) => {
            let there = runtime.is_some();
            seen.step("load", there.into(), runtime.as_deref()).await;
            runtime
        }
        Err(error) => {
            seen.step("load", threw(&error.to_string()), None).await;
            None
        }
    };
    let Some(runtime) = runtime else {
        helper.stop();
        return seen.steps.take().into();
    };

    let result = register_strada_mcp_tools(registry.as_ref(), runtime.tools(), Some(&runtime));
    let out = match result {
        Ok(result) => object([
            (
                "result",
                object([
                    ("registered", Value::from(result.registered as f64)),
                    ("skipped", Value::from(result.skipped as f64)),
                    ("shadowed", strings(result.shadowed)),
                ]),
            ),
            ("metadata", registry.shown.borrow().clone().into()),
        ]),
        Err(error) => threw(&error.to_string()),
    };
    seen.step("register", out, Some(&runtime)).await;
    runtime.bind_tool_metadata_map(registry.metadata.clone());
    seen.step("bind", Value::Null, Some(&runtime)).await;

    for step in items(member(&scenario, "steps")) {
        let step = items(&step);
        let what = text(&step[0]);
        let out = match what.as_str() {
            "shutdown" => match runtime.shutdown() {
                Ok(()) => Value::Null,
                Err(error) => threw(&error.to_string()),
            },
            "reconnect" => {
                let asked = step[1] == Value::Bool(true);
                match start(runtime.clone().try_lazy_reconnect(asked)).await {
                    Ok(connected) => connected.into(),
                    Err(error) => threw(&error.to_string()),
                }
            }
            _ => {
                let leased = what == "leased";
                let context = ToolContext {
                    project_path: if leased {
                        format!("{root}/lease")
                    } else {
                        project.clone()
                    },
                    source_project_path: leased.then(|| project.clone()),
                    working_directory: project.clone(),
                    ..ToolContext::default()
                };
                let tool = registry.tools.borrow()[&text(&step[1])].clone();
                let input = as_object(&masked(&step[2], "<root>", &root));
                execute(tool, input, context).await
            }
        };
        seen.step(&what, out, Some(&runtime)).await;
    }
    let _ = runtime.shutdown();
    helper.stop();
    seen.steps.take().into()
}

type Listener<T> = RefCell<Option<Rc<dyn Fn(T)>>>;

/// A manager whose attempts give what the scenario lists.
struct ClockManager {
    connects: RefCell<Vec<Value>>,
    slow: Option<f64>,
    said: Rc<RefCell<Vec<Value>>>,
    epoch: f64,
    state: Listener<Value>,
    error: Listener<McpThrown>,
}

impl ClockManager {
    /// The tenth of a second it is: the test looks a moment after each.
    fn now(&self) -> f64 {
        ((date_now() - self.epoch) / 100.0).floor() * 100.0
    }

    fn note(&self, entry: Vec<Value>) {
        let mut line = vec![Value::from(self.now())];
        line.extend(entry);
        self.said.borrow_mut().push(line.into());
    }
}

impl BridgeManager for ClockManager {
    fn on_state_change(&self, listener: Rc<dyn Fn(Value)>) {
        *self.state.borrow_mut() = Some(listener);
    }

    fn on_error(&self, listener: Rc<dyn Fn(McpThrown)>) {
        *self.error.borrow_mut() = Some(listener);
    }

    fn connect(&self) -> Task<Result<(), McpThrown>> {
        let next = {
            let mut connects = self.connects.borrow_mut();
            (!connects.is_empty()).then(|| connects.remove(0))
        };
        self.note(vec!["connect".into()]);
        let answer = match next {
            Some(Value::Null) => Ok(()),
            Some(error) => Err(McpThrown::new(text(&error).as_str())),
            None => Err(McpThrown::new("no more")),
        };
        match self.slow {
            None => resolved(answer),
            Some(ms) => start(async move {
                sleep(ms).await;
                answer
            }),
        }
    }

    fn destroy(&self) -> Result<(), McpThrown> {
        self.note(vec!["destroy".into()]);
        Ok(())
    }

    fn client(&self) -> Option<Rc<dyn BridgeClient>> {
        None
    }

    fn is_connected(&self) -> bool {
        false
    }
}

async fn clock(scenario: Value) -> Value {
    use_virtual_time();
    let mark = here();
    let slow = scenario.get("slow").and_then(Value::as_number);
    let manager = Rc::new(ClockManager {
        connects: RefCell::new(items(member(&scenario, "connects"))),
        slow,
        said: Rc::default(),
        epoch: date_now(),
        state: RefCell::default(),
        error: RefCell::default(),
    });
    let runtime = {
        let mut config = runtime_config("/p", true);
        config.log_level = "debug".to_owned();
        let install = strada::install("/m");
        StradaMcpRuntime::new(
            config,
            install,
            BootstrapParts::default(),
            None,
            Some(manager.clone() as Rc<dyn BridgeManager>),
        )
        .unwrap()
    };
    let last = RefCell::new(String::new());
    let note = || {
        for (level, message, meta) in logged(&mark) {
            manager.note(vec![level.as_str().into(), message, meta]);
        }
        let state = runtime.get_status().unwrap().bridge_state;
        if last.replace(state.clone()) != state {
            manager.note(vec!["is".into(), state.as_str().into()]);
        }
    };
    drop(start(runtime.clone().start()));
    // Between two ticks of the recording, so that each look comes after what is due.
    sleep(1.0).await;
    note();
    let until = member(&scenario, "until").as_number().unwrap();
    let mut events = items(member(&scenario, "events"));
    while manager.now() < until {
        sleep(100.0).await;
        while events
            .first()
            .is_some_and(|e| items(e)[0].as_number() == Some(manager.now()))
        {
            let event = items(&events.remove(0));
            let value = event.get(2).cloned().unwrap_or(Value::Null);
            match text(&event[1]).as_str() {
                "state" => manager.state.borrow().clone().unwrap()(value),
                "error" => {
                    manager.error.borrow().clone().unwrap()(McpThrown::new(text(&value).as_str()));
                }
                "shutdown" => runtime.shutdown().unwrap(),
                _ => {
                    let (runtime, manager) = (runtime.clone(), manager.clone());
                    let asked = manager.now();
                    detach("ask", async move {
                        let answer = start(runtime.try_lazy_reconnect(false)).await.unwrap();
                        manager.note(vec!["asked".into(), asked.into(), answer.into()]);
                        Ok(())
                    });
                }
            }
            // What it set off is done, and no time passes.
            for _ in 0..50 {
                start(async {}).await;
            }
        }
        note();
    }
    runtime.shutdown().unwrap();
    let said = manager.said.borrow().clone();
    said.into()
}

async fn answers(tools: &[Rc<dyn ITool>]) -> Value {
    let mut out = Vec::new();
    for tool in tools {
        let context = common::context();
        let metadata = tool.metadata().map(|m| {
            present([
                ("name", Some(m.name.as_str().into())),
                ("description", Some(m.description.as_str().into())),
                ("category", Some(m.category.as_str().into())),
                ("riskLevel", Some(m.risk_level.as_str().into())),
                ("isReadOnly", Some(m.is_read_only.into())),
                ("requiresConfirmation", Some(m.requires_confirmation.into())),
                ("version", m.version.as_deref().map(Value::from)),
                ("tags", m.tags.map(strings)),
            ])
        });
        out.push(Value::from(vec![
            tool.name().as_str().into(),
            tool.description().as_str().into(),
            metadata.unwrap_or(Value::Null),
            execute(tool.clone(), Object::new(), context).await,
        ]));
    }
    out.into()
}

async fn reload(scenario: Value, temp: Rc<TempDir>, number: usize) -> Value {
    let root = temp.dir(&format!("reloads/{number}"));
    let dirs = match scenario.get("dirs") {
        Some(dirs) => items(dirs).iter().map(text).collect(),
        None => vec![".".to_owned()],
    };
    let dirs: Vec<String> = dirs.iter().map(|d| format!("{root}/{d}")).collect();
    let dirs: Vec<&str> = dirs.iter().map(String::as_str).collect();
    let helper = helper();
    let loader = PluginLoader::new(&dirs, Rc::new(HelperPlugins(helper.clone())));
    let mark = here();
    let mut out: Vec<Value> = Vec::new();
    let mut kept: Vec<Rc<dyn ITool>> = Vec::new();
    for step in items(member(&scenario, "steps")) {
        for file in items(member(&step, "remove")) {
            let path = format!("{root}/{}", text(&file));
            if Path::new(&path).is_dir() {
                fs::remove_dir_all(path).unwrap();
            } else {
                fs::remove_file(path).unwrap();
            }
        }
        for (file, content) in as_object(member(&step, "files")).iter() {
            temp.write(
                &format!("reloads/{number}/{}", file.to_string_lossy()),
                &text(content),
            );
        }
        let given = match text(member(&step, "act")).as_str() {
            "reload" => loader.reload_plugin(&text(member(&step, "name"))).await,
            "reloadAll" => loader.reload_all().await,
            _ => loader.load_all().await,
        };
        match given {
            Ok(given) => {
                let tools = answers(&given).await;
                out.push(object([("tools", tools), ("before", answers(&kept).await)]));
                kept = given;
            }
            Err(error) => out.push(threw(&error.to_string())),
        }
        let loaded: Vec<Value> = loader
            .get_loaded_plugins()
            .iter()
            .map(|p| {
                Value::from(vec![
                    p.manifest.name.as_str().into(),
                    p.manifest
                        .json
                        .get("version")
                        .cloned()
                        .unwrap_or(Value::Null),
                    p.path.as_str().into(),
                    strings(p.tools.iter().map(|t| t.name())),
                ])
            })
            .collect();
        out.push(loaded.into());
        out.push(log_lines(&mark));
    }
    helper.stop();
    masked(&out.into(), &root, "<root>")
}

async fn server(input: Value, temp: Rc<TempDir>, number: usize) -> Value {
    let script = member(&input, "script").clone();
    let script_path = temp.write(
        &format!("server{number}.json"),
        &stringify(&script).unwrap(),
    );
    let wire = temp.write(&format!("server{number}.wire"), "");
    let mark = here();
    let started_at = date_now();
    let config = McpServerConfig {
        name: "fake".to_owned(),
        command: "node".to_owned(),
        args: vec![
            fixtures()
                .join("fake-mcp-server.mjs")
                .to_str()
                .unwrap()
                .to_owned(),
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
    let mut out = Object::new();
    match connect_mcp_server(config, None).await {
        Ok(connection) => {
            out.insert("tools", strings(connection.tools.iter().map(|t| t.name())));
            let mut results: Vec<Value> = Vec::new();
            for call in items(member(&script, "invoke")) {
                let call = items(&call);
                let suffix = format!("__{}", text(&call[0]));
                let tool = connection
                    .tools
                    .iter()
                    .find(|t| t.name().ends_with(&suffix));
                let result = tool
                    .unwrap()
                    .execute(as_object(&call[1]), common::context())
                    .await
                    .unwrap();
                results.push(vec![Value::String(result.content), or_null(result.is_error)].into());
                sleep(80.0).await;
            }
            out.insert("results", results);
            connection.close().await;
        }
        Err(error) => {
            out.insert("failed", error.0.as_str());
        }
    }
    if script.get("timed").is_some() {
        out.insert("waited", ((date_now() - started_at) / 1_900.0).floor());
    }
    sleep(200.0).await;
    let lines: Vec<Value> = fs::read_to_string(&wire)
        .unwrap()
        .lines()
        .map(|line| parse(line).unwrap())
        .collect();
    let (asked, mut answered): (Vec<Value>, Vec<Value>) =
        lines.into_iter().partition(|l| l.get("method").is_some());
    answered.sort_by_key(|line| match member(line, "id") {
        Value::String(id) => format!("string{}", id.to_string_lossy()),
        id => format!("number{}", stringify(id).unwrap()),
    });
    out.insert("wire", asked);
    out.insert("answered", answered);
    out.insert("logs", log_lines(&mark));
    out.into()
}

fn replay(op: &'static str) {
    // The log buffer is the process's: one replay at a time.
    static ONE: Mutex<()> = Mutex::new(());
    let _one = ONE.lock().unwrap_or_else(PoisonError::into_inner);
    let temp = Rc::new(TempDir::new("runtime"));
    create_logger("debug", &temp.at("log")).unwrap();
    let number = Cell::new(0);
    let all = sb_replay::read_to_string(fixtures().join("runtime.json")).unwrap();
    let kept: Vec<&str> = all
        .lines()
        .filter(|line| line.contains(&format!("\"op\":\"{op}\"")))
        // Windows ends a child at `SIGTERM`, so a server that ignores it is waited for once,
        // not twice (RECORD-W10-WIN1.md).
        .filter(|line| !(cfg!(windows) && line.contains(r#""server list fails and stays""#)))
        .map(|line| line.trim_end_matches(','))
        .collect();
    assert!(!kept.is_empty());
    let part = temp.write(
        "part.json",
        &format!(
            "{{\"unit\":\"sb-nodehost/runtime\",\"cases\":[\n{}\n]}}\n",
            kept.join(",\n")
        ),
    );
    assert_replay(Path::new(&part), |case: &Case| {
        number.set(number.get() + 1);
        let (input, temp, number) = (case.input.clone(), temp.clone(), number.get());
        Outcome::Ok(match op {
            "install" => sb_rt::run(install(input, temp, number)).unwrap(),
            "clock" => sb_rt::run(clock(input)).unwrap(),
            "reload" => sb_rt::run(reload(input, temp, number)).unwrap(),
            _ => sb_rt::run(server(input, temp, number)).unwrap(),
        })
    });
}

#[test]
fn an_installed_strada_mcp_is_loaded_and_used_as_recorded() {
    replay("install");
}

#[test]
fn the_bridge_is_connected_again_when_recorded() {
    replay("clock");
}

#[test]
fn plugins_are_loaded_again_as_recorded() {
    replay("reload");
}

#[test]
fn servers_that_misbehave_are_met_as_recorded() {
    replay("server");
}
