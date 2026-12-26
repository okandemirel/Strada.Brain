//! Replays what `rust/fixtures/sb-toolset/W7-SET/record.ts` recorded from the original: what a
//! registry holds, says and logs after `initialize` in each configuration, and sequences of its
//! calls.

// Test code may unwrap.
#![allow(clippy::unwrap_used)]

mod common;

use std::cell::{Cell, RefCell};
use std::path::PathBuf;
use std::rc::Rc;

use common::memory::Memory;
use common::rag::Rag;
use common::strada_mcp::install;
use common::{Choice, Mock, TempDir, config, declares, helper, host};
use sb_contracts::AppError;
use sb_contracts::agents::tools::tool_core_interface::{
    IToolBase, ToolCategory as IntrinsicCategory, ToolContext, ToolExecutionResult,
    ToolMetadata as IntrinsicMetadata, ToolResultMetadata,
};
use sb_contracts::agents::tools::tool_interface::ITool;
use sb_contracts::core::tool_registry_types::{ToolCategory, ToolInventoryEntry, ToolMetadata};
use sb_contracts::daemon::daemon_types::{DaemonBudgetUsage, DaemonStatusSnapshot};
use sb_js::json::{Object, Value, parse, stringify};
use sb_learning::learning::storage::learning_storage::LearningStats;
use sb_log::{create_logger, get_log_ring_buffer, get_logger_safe};
use sb_nodehost::core::strada_mcp_tool_loader::StradaMcpRuntimeStatus;
use sb_records::dashboard::metrics::{DashboardSnapshot, MemoryStats, TotalTokens};
use sb_records::identity::identity_state::IdentityState;
use sb_records::metrics::metrics_types::MetricsAggregation;
use sb_replay::{Case, Outcome, assert_replay};
use sb_retrieval::vault::vault_registry::VaultRegistry;
use sb_rt::{AbortController, AbortReason};
use sb_tools::agents::tools::agent_status::SnapshotSource;
use sb_tools::agents::tools::learning_stats::{AggregationSource, LearningStatsSource};
use sb_toolset::core::tool_registry::{
    PartialToolMetadata, ToolRegistry, ToolRegistryOptions, classify_runtime_tool_metadata,
};

fn fixtures() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/sb-toolset/W7-SET")
}

struct NoSnapshot;

impl SnapshotSource for NoSnapshot {
    fn get_snapshot(&self, _: Option<MemoryStats>) -> Result<DashboardSnapshot, AppError> {
        Err(AppError::new("no snapshot"))
    }
}

struct NoStats;

impl LearningStatsSource for NoStats {
    fn get_stats(&self) -> Result<LearningStats, AppError> {
        Err(AppError::new("no stats"))
    }
}

// ── Values ──────────────────────────────────────────────────────────────────

fn member<'a>(value: &'a Value, key: &str) -> &'a Value {
    static ABSENT: Value = Value::Undefined;
    value
        .as_object()
        .and_then(|o| o.get(key))
        .unwrap_or(&ABSENT)
}

fn flag(value: &Value, key: &str) -> Option<bool> {
    member(value, key).as_bool()
}

fn text(value: &Value) -> String {
    value.as_str().unwrap().to_string_lossy()
}

fn items(value: &Value) -> Vec<Value> {
    value.as_array().map(<[Value]>::to_vec).unwrap_or_default()
}

fn present(entries: Vec<(&str, Option<Value>)>) -> Value {
    Value::Object(
        entries
            .into_iter()
            .filter_map(|(k, v)| Some((k.to_owned(), v?)))
            .collect(),
    )
}

fn strings(list: impl IntoIterator<Item = String>) -> Value {
    Value::from(
        list.into_iter()
            .map(|s| Value::from(s.as_str()))
            .collect::<Vec<_>>(),
    )
}

fn or_null(value: Option<impl Into<Value>>) -> Value {
    value.map_or(Value::Null, Into::into)
}

fn masked(value: &Value, root: &str, temp: &str) -> Value {
    let text = stringify(value).unwrap();
    parse(&text.replace(root, "<root>").replace(temp, "<temp>")).unwrap()
}

fn failure(error: &AppError) -> Value {
    present(vec![
        ("name", Some(error.name.as_str().into())),
        ("message", Some(error.message.as_str().into())),
    ])
}

fn metadata_members(m: &ToolMetadata) -> Vec<(&'static str, Option<Value>)> {
    let dependencies = m.dependencies.clone().map(strings);
    vec![
        ("name", Some(m.name.as_str().into())),
        ("description", Some(m.description.as_str().into())),
        ("category", Some(m.category.as_str().into())),
        ("dangerous", Some(m.dangerous.into())),
        ("requiresConfirmation", Some(m.requires_confirmation.into())),
        ("readOnly", Some(m.read_only.into())),
        ("readOnlyInferred", m.read_only_inferred.map(Value::from)),
        ("dependencies", dependencies),
        ("controlPlaneOnly", m.control_plane_only.map(Value::from)),
        ("requiresBridge", m.requires_bridge.map(Value::from)),
        ("installed", m.installed.map(Value::from)),
        ("available", m.available.map(Value::from)),
        (
            "availabilityReason",
            m.availability_reason.as_deref().map(Value::from),
        ),
    ]
}

fn metadata_value(m: &ToolMetadata) -> Value {
    present(metadata_members(m))
}

fn entry_value(entry: &ToolInventoryEntry) -> Value {
    let mut members = metadata_members(&entry.metadata);
    members.push(("type", Some(entry.r#type.as_str().into())));
    present(members)
}

fn partial_of(value: &Value) -> Option<PartialToolMetadata> {
    value.as_object()?;
    Some(PartialToolMetadata {
        name: None,
        description: None,
        category: member(value, "category")
            .as_str()
            .map(|c| ToolCategory::parse(&c.to_string_lossy()).unwrap()),
        dangerous: flag(value, "dangerous"),
        requires_confirmation: flag(value, "requiresConfirmation"),
        read_only: flag(value, "readOnly"),
        read_only_inferred: flag(value, "readOnlyInferred"),
        dependencies: member(value, "dependencies")
            .as_array()
            .map(|a| a.iter().map(text).collect()),
        control_plane_only: flag(value, "controlPlaneOnly"),
        requires_bridge: flag(value, "requiresBridge"),
        installed: flag(value, "installed"),
        available: flag(value, "available"),
        availability_reason: member(value, "availabilityReason")
            .as_str()
            .map(|s| s.to_string_lossy()),
    })
}

fn status_value(status: StradaMcpRuntimeStatus) -> Value {
    let number = |n: usize| Some(Value::from(n as f64));
    let said = |s: Option<String>| s.map(|s| Value::from(s.as_str()));
    present(vec![
        ("installed", Some(status.installed.into())),
        ("sourcePath", said(status.source_path)),
        ("version", Some(status.version)),
        ("toolCount", number(status.tool_count)),
        ("resourceCount", number(status.resource_count)),
        ("promptCount", number(status.prompt_count)),
        ("bridgeConfigured", Some(status.bridge_configured.into())),
        ("bridgeConnected", Some(status.bridge_connected.into())),
        ("bridgeState", Some(status.bridge_state.as_str().into())),
        ("availableToolCount", number(status.available_tool_count)),
        (
            "unavailableToolCount",
            number(status.unavailable_tool_count),
        ),
        (
            "activeEditorPort",
            Some(status.active_editor_port.map_or(Value::Null, Value::from)),
        ),
        (
            "activeEditorInstanceId",
            Some(said(status.active_editor_instance_id).unwrap_or(Value::Null)),
        ),
        (
            "activeEditorProjectName",
            Some(said(status.active_editor_project_name).unwrap_or(Value::Null)),
        ),
        (
            "editorSelectionSource",
            Some(said(status.editor_selection_source).unwrap_or(Value::Null)),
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
            said(status.bridge_protocol_version),
        ),
        (
            "bridgeCapabilityMethodCount",
            number(status.bridge_capability_method_count),
        ),
        ("installSource", Some(or_null(status.install_source))),
        (
            "refusedCopy",
            Some(status.refused_copy.map_or(Value::Null, |(path, reason)| {
                present(vec![
                    ("path", Some(path.as_str().into())),
                    ("reason", Some(reason.as_str().into())),
                ])
            })),
        ),
    ])
}

const MARK: &str = "-- replay mark --";

/// The log lines since the last call. The buffer drops its oldest lines, so a line of the test's
/// own marks the place.
fn logged(root: &str, temp: &str) -> Value {
    let entries = get_log_ring_buffer();
    let from = entries
        .iter()
        .rposition(|e| e.message.to_string_lossy() == MARK)
        .map_or(0, |at| at + 1);
    get_logger_safe().debug(MARK, None).unwrap();
    let lines: Vec<Value> = entries
        .iter()
        .skip(from)
        .map(|e| {
            present(vec![
                ("level", Some(e.level.name().into())),
                ("message", Some(Value::String(e.message.clone()))),
                (
                    "meta",
                    Some(e.meta.clone().map_or(Value::Null, Value::Object)),
                ),
            ])
        })
        .collect();
    masked(&lines.into(), root, temp)
}

// ── Scenarios ───────────────────────────────────────────────────────────────

struct Stand {
    scenarios: Cell<usize>,
    /// Id to definition text, in the order first seen, as the recording keeps them.
    definitions: RefCell<Vec<(String, String)>>,
}

async fn scenario(name: String, spec: Value, temp: Rc<TempDir>, stand: Rc<Stand>) -> Value {
    stand.scenarios.set(stand.scenarios.get() + 1);
    let at = format!("s{}", stand.scenarios.get());
    let root = temp.dir(&at);
    let temp_path = temp.path().to_str().unwrap().to_owned();
    let project = temp.dir(&format!("{at}/Game"));
    temp.dir(&format!("{at}/Game/Assets"));
    let in_project = flag(&spec, "inProject") == Some(true);
    let package = if in_project {
        format!("{project}/Packages/Submodules/Strada.MCP")
    } else {
        format!("{root}/mcp")
    };
    let mcp = member(&spec, "mcp");
    if mcp.as_object().is_some() {
        install(&package, mcp, &root);
    }
    let mut plugin_dirs: Vec<String> = Vec::new();
    if let Some(plugins) = member(&spec, "plugins").as_object() {
        let dir = format!("{root}/plugins");
        if flag(&spec, "noFolder") != Some(true) {
            temp.dir(&format!("{at}/plugins"));
            for (file, content) in plugins.iter() {
                temp.write(
                    &format!("{at}/plugins/{}", file.to_string_lossy()),
                    &text(content),
                );
            }
        }
        plugin_dirs.push(dir);
    }

    let helper = helper();
    let choice = Choice {
        openai_api_key: member(&spec, "key").as_str().map(|k| k.to_string_lossy()),
        dotnet: flag(&spec, "dotnet") == Some(true),
    };
    let dirs: Vec<&str> = plugin_dirs.iter().map(String::as_str).collect();
    let registry = ToolRegistry::new(&dirs, host(&temp, &helper, choice));
    let read_only = flag(&spec, "readOnly") == Some(true);
    let mut config = config(&temp, &project);
    config.shell_enabled = flag(&spec, "shell").unwrap_or(true);
    config.security.read_only_mode = read_only;
    config.log_level = sb_config::config::config_types::types::providers::LogLevel::Debug;
    config.strada.mcp_path = mcp.as_object().map(|_| package.clone());
    config.strada.unity_bridge_port = 7691.0;
    config.strada.unity_bridge_auto_connect = flag(mcp, "autoConnect").unwrap_or(true);
    config.strada.unity_bridge_timeout = 5_000.0;
    config.strada.script_execute_enabled = false;
    config.strada.reflection_invoke_enabled = false;

    let notices: Rc<RefCell<Vec<Value>>> = Rc::default();
    let options = || {
        let on = |key: &str| flag(&spec, key) == Some(true);
        let sink = notices.clone();
        let throws = member(&spec, "noticeThrows")
            .as_str()
            .map(|s| s.to_string_lossy());
        let (root, temp_path) = (root.clone(), temp_path.clone());
        ToolRegistryOptions {
            vault_registry: on("vault").then(VaultRegistry::new),
            memory_manager: on("memory").then(|| {
                Rc::new(Memory {
                    calls: Rc::default(),
                    down: false,
                }) as _
            }),
            rag_pipeline: on("rag").then(|| Rc::new(Rag) as _),
            metrics_collector: on("metrics").then(|| Rc::new(NoSnapshot) as _),
            learning_storage: on("learning").then(|| Rc::new(NoStats) as _),
            on_degraded: Some(Rc::new(move |notice| {
                sink.borrow_mut()
                    .push(masked(&Value::String(notice.clone()), &root, &temp_path));
                match &throws {
                    Some(message) => Err(AppError::new(message.clone())),
                    None => Ok(()),
                }
            })),
            ..ToolRegistryOptions::default()
        }
    };
    logged(&root, &temp_path);
    if let Some(taken) = member(&spec, "preRegister").as_str() {
        let mut own = Mock::new(&taken.to_string_lossy());
        own.description = "mine".to_owned();
        own.schema = parse(r#"{"type":"object"}"#)
            .unwrap()
            .as_object()
            .unwrap()
            .clone();
        own.answer = "mine".to_owned();
        let read = partial_of(&parse(r#"{"readOnly":true}"#).unwrap());
        registry.register(Rc::new(own), read).unwrap();
    }
    let init = match registry.initialize(&config, options()).await {
        Ok(()) => Value::Null,
        Err(error) => failure(&error.into()),
    };
    if flag(&spec, "twice") == Some(true) {
        registry.initialize(&config, options()).await.unwrap();
    }
    let init_logs = logged(&root, &temp_path);
    registry.wait_for_registrations().await.unwrap();
    sb_rt::sleep(80.0).await;
    let wait_logs = logged(&root, &temp_path);

    let mut list = Vec::new();
    for tool in registry.get_all_tools() {
        let key = tool.name();
        let definition = stringify(&present(vec![
            ("description", Some(tool.description().as_str().into())),
            ("inputSchema", Some(tool.input_schema().into())),
        ]))
        .unwrap();
        let mine = tool.description() == "mine" || tool.is_plugin() == Some(true);
        let mcp_tool = registry
            .get_metadata(&key)
            .is_some_and(|m| m.dependencies.is_some());
        let id = if mcp_tool {
            format!("mcp: {key}")
        } else if mine {
            format!("{name}: {key}")
        } else {
            key.clone()
        };
        let mut definitions = stand.definitions.borrow_mut();
        match definitions.iter().find(|(known, _)| *known == id) {
            Some((_, known)) => assert_eq!(*known, definition, "two definitions of {id}"),
            None => definitions.push((id.clone(), definition.clone())),
        }
        list.push(id);
    }

    let context = ToolContext {
        project_path: project.clone(),
        ..ToolContext::default()
    };
    let mut calls = Vec::new();
    let metrics = flag(&spec, "metrics") == Some(true);
    for (tool, input, wanted) in [
        ("nothing_here", "{}", true),
        ("file_write", r#"{"path":"x","content":"y"}"#, read_only),
        ("dotnet_build", "{}", read_only),
        ("agent_status", "{}", metrics && !read_only),
    ] {
        if !wanted {
            continue;
        }
        let input = parse(input).unwrap().as_object().unwrap().clone();
        calls.push(match registry.execute(tool, input, context.clone()).await {
            Ok(result) => Value::from(vec![
                Value::from(tool),
                Value::String(result.content),
                or_null(result.is_error),
            ]),
            Err(error) => Value::from(vec![Value::from(tool), failure(&error)]),
        });
    }
    let reconnect: Value = registry
        .try_strada_mcp_reconnect(false)
        .await
        .unwrap()
        .into();
    let status = match registry.get_strada_mcp_runtime_status() {
        Ok(status) => status.map_or(Value::Null, status_value),
        Err(error) => present(vec![
            ("name", Some("Error".into())),
            ("message", Some(Value::String(error.message))),
        ]),
    };
    let load_failure = || {
        registry
            .get_strada_mcp_load_failure()
            .map_or(Value::Null, |f| {
                present(vec![
                    ("refused", Some(f.refused.into())),
                    ("detail", Some(Value::String(f.detail))),
                ])
            })
    };
    let metadata: Vec<Value> = registry
        .get_metadata_map()
        .iter()
        .map(|(_, m)| metadata_value(m))
        .collect();
    let inventory: Vec<Value> = registry
        .get_tool_inventory()
        .iter()
        .map(entry_value)
        .collect();
    let as_text = |value: Value| -> Value {
        Value::from(
            stringify(&value)
                .unwrap()
                .replace(&root, "<root>")
                .replace(&temp_path, "<temp>")
                .as_str(),
        )
    };
    let mut out = vec![
        ("init", Some(init)),
        ("list", Some(strings(list))),
        ("count", Some((registry.count() as f64).into())),
        (
            "available",
            Some(strings(registry.get_available_tool_names())),
        ),
        ("metadata", Some(as_text(metadata.into()))),
        ("inventory", Some(as_text(inventory.into()))),
        ("notices", Some(notices.borrow().clone().into())),
        (
            "loadFailure",
            Some(masked(&load_failure(), &root, &temp_path)),
        ),
        ("initLogs", Some(init_logs)),
        ("waitLogs", Some(wait_logs)),
        ("calls", Some(masked(&calls.into(), &root, &temp_path))),
        ("reconnect", Some(reconnect)),
        ("status", Some(masked(&status, &root, &temp_path))),
    ];
    registry.clear().unwrap();
    out.push((
        "cleared",
        Some(present(vec![
            ("count", Some((registry.count() as f64).into())),
            ("has", Some(registry.has("file_read").into())),
            (
                "status",
                Some(
                    registry
                        .get_strada_mcp_runtime_status()
                        .unwrap()
                        .map_or(Value::Null, status_value),
                ),
            ),
            ("failure", Some(masked(&load_failure(), &root, &temp_path))),
        ])),
    ));
    helper.stop();
    present(out)
}

// ── Lives ───────────────────────────────────────────────────────────────────

struct Snapshot;

impl SnapshotSource for Snapshot {
    fn get_snapshot(&self, memory: Option<MemoryStats>) -> Result<DashboardSnapshot, AppError> {
        Ok(DashboardSnapshot {
            uptime: 185_000.0,
            total_messages: 12.0,
            total_tokens: TotalTokens {
                input: 0.0,
                output: 0.0,
            },
            active_sessions: 2.0,
            recent_token_usage: Vec::new(),
            tool_call_counts: Object::new(),
            tool_error_counts: Object::new(),
            recent_tool_errors: Vec::new(),
            provider_name: String::new(),
            memory_stats: memory,
            read_only_mode: true,
            security_stats: None,
        })
    }
}

struct Learned;

impl LearningStatsSource for Learned {
    fn get_stats(&self) -> Result<LearningStats, AppError> {
        Ok(LearningStats {
            instinct_count: 9.0,
            active_instinct_count: 8.0,
            runtime_artifact_count: 7.0,
            active_runtime_artifact_count: 6.0,
            trajectory_count: 5.0,
            error_pattern_count: 4.0,
            observation_count: 3.0,
            unprocessed_observation_count: 2.0,
        })
    }
}

struct Aggregation;

impl AggregationSource for Aggregation {
    fn get_aggregation(&self) -> Result<MetricsAggregation, AppError> {
        Ok(MetricsAggregation {
            total_tasks: 8.0,
            success_count: 6.0,
            failure_count: 1.0,
            partial_count: 1.0,
            completion_rate: 0.75,
            avg_iterations: 3.0,
            avg_tool_calls: 11.0,
            tasks_with_instincts: 0.0,
            instinct_reuse_pct: 50.0,
            avg_instincts_per_informed_task: 0.0,
            lifecycle: None,
        })
    }
}

fn identity() -> IdentityState {
    IdentityState {
        agent_uuid: String::new(),
        agent_name: "Ada".to_owned(),
        first_boot_ts: 1_700_000_000_000.0,
        boot_count: 4.0,
        cumulative_uptime_ms: 7_260_000.0,
        last_activity_ts: 0.0,
        total_messages: 31.0,
        total_tasks: 5.0,
        project_context: "".into(),
        clean_shutdown: true,
        previous_session_activity_ts: None,
    }
}

fn daemon() -> DaemonStatusSnapshot {
    DaemonStatusSnapshot {
        running: true,
        interval_ms: 45_000.0,
        trigger_count: 3.0,
        last_tick: Some(1_700_000_100_000.0),
        budget_usage: DaemonBudgetUsage {
            used_usd: 1.5,
            limit_usd: Some(6.0),
            pct: 0.25,
        },
    }
}

/// The options of one `init` step; `notices` hears what it says when it comes up degraded.
fn life_options(on: &Value, notices: &Rc<RefCell<Vec<Value>>>) -> ToolRegistryOptions {
    let on = |key: &str| flag(on, key) == Some(true);
    let sink = notices.clone();
    ToolRegistryOptions {
        vault_registry: on("vault").then(VaultRegistry::new),
        memory_manager: on("memory").then(|| {
            Rc::new(Memory {
                calls: Rc::default(),
                down: false,
            }) as _
        }),
        rag_pipeline: on("rag").then(|| Rc::new(Rag) as _),
        metrics_collector: on("metrics").then(|| Rc::new(Snapshot) as _),
        learning_storage: (on("stores") || on("learning")).then(|| Rc::new(Learned) as _),
        metrics_storage: (on("stores") || on("stored")).then(|| Rc::new(Aggregation) as _),
        get_identity_state: on("identity").then(|| Rc::new(|| Ok(Some(identity()))) as _),
        get_daemon_status: on("daemon").then(|| Rc::new(|| Ok(Some(daemon()))) as _),
        on_degraded: Some(Rc::new(move |notice| {
            sink.borrow_mut().push(Value::String(notice.clone()));
            Ok(())
        })),
    }
}

/// A tool that does what `does` says.
struct Own {
    name: String,
    does: Value,
    registry: ToolRegistry,
    controller: AbortController,
}

#[async_trait::async_trait(?Send)]
impl IToolBase for Own {
    fn name(&self) -> String {
        self.name.clone()
    }

    fn description(&self) -> String {
        "mine".to_owned()
    }

    fn input_schema(&self) -> Object {
        let schema = parse(r#"{"type":"object","properties":{}}"#).unwrap();
        schema.as_object().unwrap().clone()
    }

    async fn execute(&self, _: Object, context: ToolContext) -> ToolReply {
        let does = &self.does;
        if let Some(ms) = member(does, "wait").as_number() {
            sb_rt::sleep(ms).await;
        }
        let throws = member(does, "throws");
        if throws.as_object().is_some() {
            return Err(AppError {
                name: text(member(throws, "name")),
                code: Some(text(member(throws, "code"))),
                ..AppError::new(text(member(throws, "message")))
            });
        }
        if let Some(name) = member(does, "unregisters").as_str() {
            self.registry.unregister(&name.to_string_lossy());
        }
        if let Some(name) = member(does, "registers").as_str() {
            let grown = Own {
                name: name.to_string_lossy(),
                does: Value::Null,
                registry: self.registry.clone(),
                controller: self.controller.clone(),
            };
            let read = partial_of(&parse(r#"{"readOnly":true}"#).unwrap());
            self.registry.register(Rc::new(grown), read).unwrap();
        }
        let result = member(does, "result");
        let answer = match member(does, "answer").as_str().map(|a| a.to_string_lossy()) {
            Some(answer) if answer == "abort" => {
                let signal = context.signal.unwrap();
                let before = signal.aborted();
                self.controller.abort(AbortReason::Aborted);
                stringify(&vec![Value::from(before), signal.aborted().into()].into()).unwrap()
            }
            Some(_) => stringify(
                &vec![
                    Value::from(context.project_path.as_str()),
                    context.working_directory.as_str().into(),
                    context.read_only.into(),
                    or_null(context.chat_id.as_deref()),
                    or_null(context.session_id.as_deref()),
                    context.user_authorized_paths.map_or(Value::Null, strings),
                    if context.lookup_tool.is_some() {
                        "function".into()
                    } else {
                        "undefined".into()
                    },
                    context.signal.is_some().into(),
                ]
                .into(),
            )
            .unwrap(),
            None if result.as_object().is_some() => {
                let metadata = member(result, "metadata").as_object().map(|members| {
                    let mut extra = members.clone();
                    let items_affected = extra.remove("itemsAffected");
                    ToolResultMetadata {
                        items_affected: items_affected.and_then(|n| n.as_number()),
                        extra,
                        ..ToolResultMetadata::default()
                    }
                });
                return Ok(ToolExecutionResult {
                    content: member(result, "content").as_str().unwrap().clone(),
                    is_error: flag(result, "isError"),
                    metadata,
                });
            }
            None => "mine".to_owned(),
        };
        Ok(ToolExecutionResult {
            content: answer.as_str().into(),
            ..ToolExecutionResult::default()
        })
    }
}

type ToolReply = Result<ToolExecutionResult, AppError>;

impl ITool for Own {
    fn metadata(&self) -> Option<IntrinsicMetadata> {
        let declared = member(&self.does, "metadata");
        declared.as_object()?;
        Some(IntrinsicMetadata {
            name: text(member(declared, "name")),
            description: text(member(declared, "description")),
            category: IntrinsicCategory::File,
            tags: Some(items(member(declared, "tags")).iter().map(text).collect()),
            ..declares(true)
        })
    }
}

async fn life(spec: Value, temp: Rc<TempDir>, stand: Rc<Stand>) -> Value {
    stand.scenarios.set(stand.scenarios.get() + 1);
    let at = format!("l{}", stand.scenarios.get());
    let root = temp.dir(&at);
    let temp_path = temp.path().to_str().unwrap().to_owned();
    let project = temp.dir(&format!("{at}/Game"));
    temp.dir(&format!("{at}/Game/Assets"));
    if let Some(mcps) = member(&spec, "mcps").as_object() {
        for (name, mcp) in mcps.iter() {
            install(&format!("{root}/{}", name.to_string_lossy()), mcp, &root);
        }
    }
    let helper = helper();
    let choice = Choice {
        openai_api_key: member(&spec, "key").as_str().map(|k| k.to_string_lossy()),
        dotnet: flag(&spec, "dotnet") == Some(true),
    };
    let registry = ToolRegistry::new(&[], host(&temp, &helper, choice));
    let notices: Rc<RefCell<Vec<Value>>> = Rc::default();
    logged(&root, &temp_path);

    let initialize = |on: Value| {
        let mut config = config(&temp, &project);
        config.shell_enabled = flag(&on, "shell").unwrap_or(true);
        config.security.read_only_mode = flag(&on, "readOnly") == Some(true);
        config.log_level = sb_config::config::config_types::types::providers::LogLevel::Debug;
        config.strada.mcp_path = member(&on, "mcp")
            .as_str()
            .map(|name| format!("{root}/{}", name.to_string_lossy()));
        config.strada.unity_bridge_port = 7691.0;
        config.strada.unity_bridge_auto_connect = false;
        config.strada.unity_bridge_timeout = 5_000.0;
        let options = life_options(&on, &notices);
        let registry = registry.clone();
        sb_rt::start(async move {
            match registry.initialize(&config, options).await {
                Ok(()) => Value::Null,
                Err(error) => failure(&error.into()),
            }
        })
    };
    let outcome = |result: Result<(), AppError>| match result {
        Ok(()) => Value::Null,
        Err(error) => failure(&error),
    };
    let controller = AbortController::new();
    let context = ToolContext {
        project_path: project.clone(),
        working_directory: project.clone(),
        chat_id: Some("c1".to_owned()),
        session_id: Some("s1".to_owned()),
        lookup_tool: Some(Rc::new(|_| None)),
        signal: Some(controller.signal().clone()),
        ..ToolContext::default()
    };
    let own = |step: &[Value]| {
        Rc::new(Own {
            name: text(&step[1]),
            does: step.get(3).cloned().unwrap_or(Value::Null),
            registry: registry.clone(),
            controller: controller.clone(),
        })
    };
    let mut out = Vec::new();
    for step in items(member(&spec, "steps")) {
        let step = items(&step);
        let said = match text(&step[0]).as_str() {
            "init" => initialize(step[1].clone()).await,
            "pair" => {
                let both = [initialize(step[1].clone()), initialize(step[2].clone())];
                let mut answers = Vec::new();
                for one in both {
                    answers.push(one.await);
                }
                answers.into()
            }
            "wait" => outcome(registry.wait_for_registrations().await),
            "settle" => {
                sb_rt::sleep(80.0).await;
                Value::Null
            }
            "ticks" => {
                let done = Rc::new(Cell::new(false));
                let (waiting, told) = (registry.clone(), done.clone());
                let _wait = sb_rt::start(async move {
                    sb_rt::start(async move { waiting.wait_for_registrations().await })
                        .await
                        .unwrap();
                    told.set(true);
                });
                let mut ticks = 0;
                while !done.get() {
                    sb_rt::yield_now().await;
                    ticks += 1;
                }
                f64::from(ticks).into()
            }
            "register" => outcome(
                registry
                    .register(own(&step), partial_of(&step[2]))
                    .map_err(AppError::from),
            ),
            "update" => outcome(
                registry
                    .register_or_update(own(&step), partial_of(&step[2]))
                    .map_err(AppError::from),
            ),
            "unregister" => registry.unregister(&text(&step[1])).into(),
            "execute" => {
                let input = step[2].as_object().unwrap().clone();
                match registry
                    .execute(&text(&step[1]), input, context.clone())
                    .await
                {
                    Ok(result) => {
                        vec![Value::String(result.content), or_null(result.is_error)].into()
                    }
                    Err(error) => failure(&error),
                }
            }
            "clear" => outcome(registry.clear()),
            "shutdown" => outcome(registry.shutdown()),
            _ => vec![
                strings(registry.get_all_tools().iter().map(|tool| tool.name())),
                strings(registry.get_available_tool_names()),
                or_null(
                    registry
                        .get_strada_mcp_runtime_status()
                        .unwrap()
                        .map(|status| status.tool_count as f64),
                ),
            ]
            .into(),
        };
        let load_failure = registry
            .get_strada_mcp_load_failure()
            .map_or(Value::Null, |f| {
                present(vec![
                    ("refused", Some(f.refused.into())),
                    ("detail", Some(Value::String(f.detail))),
                ])
            });
        let seen = vec![
            said,
            (registry.count() as f64).into(),
            load_failure,
            logged(&root, &temp_path),
        ];
        out.push(masked(&seen.into(), &root, &temp_path));
    }
    helper.stop();
    let notices = masked(&notices.borrow().clone().into(), &root, &temp_path);
    present(vec![("out", Some(out.into())), ("notices", Some(notices))])
}

// ── Sequences ───────────────────────────────────────────────────────────────

async fn sequence(spec: Value, temp: Rc<TempDir>) -> Value {
    let helper = helper();
    let registry = ToolRegistry::new(&[], host(&temp, &helper, Choice::default()));
    if flag(&spec, "readOnly") == Some(true) {
        registry.set_read_only_mode();
    }
    let mut made = 0;
    let mut out: Vec<Value> = Vec::new();
    for step in items(member(&spec, "steps")) {
        let step = items(&step);
        let op = text(&step[0]);
        let tool = step.get(1).map(text).unwrap_or_default();
        let mut mock = || {
            made += 1;
            let mut mock = Mock::new(&tool);
            mock.description = format!("{tool} {made}");
            mock.answer = format!("{tool} ran {made}");
            mock
        };
        let outcome = |result: Result<(), AppError>| match result {
            Ok(()) => Value::from("ok"),
            Err(error) => failure(&error),
        };
        out.push(match op.as_str() {
            "register" => outcome(
                registry
                    .register(Rc::new(mock()), partial_of(&step[2]))
                    .map_err(AppError::from),
            ),
            "registerOrUpdate" => outcome(
                registry
                    .register_or_update(Rc::new(mock()), partial_of(&step[2]))
                    .map_err(AppError::from),
            ),
            "unregister" => registry.unregister(&tool).into(),
            "execute" => {
                let result = registry
                    .execute(&tool, Object::new(), ToolContext::default())
                    .await
                    .unwrap();
                Value::from(vec![
                    Value::String(result.content),
                    or_null(result.is_error),
                ])
            }
            "inventory" => {
                let seen = Value::from(vec![
                    Value::from(
                        registry
                            .get_tool_inventory()
                            .iter()
                            .map(entry_value)
                            .collect::<Vec<_>>(),
                    ),
                    Value::from(
                        registry
                            .get_metadata_map()
                            .iter()
                            .map(|(_, m)| metadata_value(m))
                            .collect::<Vec<_>>(),
                    ),
                    (registry.count() as f64).into(),
                    registry.has("a").into(),
                    or_null(
                        registry
                            .get("a")
                            .map(|t| Value::from(t.description().as_str())),
                    ),
                ]);
                stringify(&seen).unwrap().as_str().into()
            }
            "available" => strings(registry.get_available_tool_names()),
            "clear" => outcome(registry.clear()),
            _ => {
                let mut probe: Mock = mock();
                let declared = &step[2];
                if declared.as_object().is_some() {
                    let said = flag(declared, "isReadOnly");
                    probe.metadata = Some(declares(said.unwrap_or(false)));
                    probe.read_only_undeclared = said.is_none();
                }
                let mut properties = Object::new();
                for parameter in items(&step[3]) {
                    properties.insert(text(&parameter), Object::new());
                }
                probe.schema.insert("properties", properties);
                let category = ToolCategory::parse(&text(&step[4])).unwrap();
                let tool: Rc<dyn ITool> = Rc::new(probe);
                let m = classify_runtime_tool_metadata(tool.as_ref(), category).unwrap();
                let seen = present(vec![
                    ("category", m.category.map(|c| c.as_str().into())),
                    ("dangerous", m.dangerous.map(Value::from)),
                    (
                        "requiresConfirmation",
                        m.requires_confirmation.map(Value::from),
                    ),
                    ("readOnly", m.read_only.map(Value::from)),
                    ("readOnlyInferred", m.read_only_inferred.map(Value::from)),
                ]);
                stringify(&seen).unwrap().as_str().into()
            }
        });
    }
    helper.stop();
    out.into()
}

#[test]
fn the_recorded_cases_replay() {
    let temp = Rc::new(TempDir::new("replay"));
    create_logger("debug", &temp.at("log")).unwrap();
    let stand = Rc::new(Stand {
        scenarios: Cell::new(0),
        definitions: RefCell::default(),
    });
    let path = fixtures().join("cases.json");
    let path = std::env::var("SB_CASES").map_or(path, PathBuf::from);
    assert_replay(&path, |case: &Case| {
        let input = case.input.clone();
        match case.op.as_str() {
            "scenario" => Outcome::ok(
                sb_rt::run(scenario(
                    case.name.trim_start_matches("scenario ").to_owned(),
                    input,
                    temp.clone(),
                    stand.clone(),
                ))
                .unwrap(),
            ),
            "definitions" => {
                let definitions = stand.definitions.borrow();
                let mut out = Object::new();
                for (id, definition) in definitions.iter() {
                    out.insert(id.as_str(), definition.as_str());
                }
                Outcome::ok(Value::Object(out))
            }
            "life" => Outcome::ok(sb_rt::run(life(input, temp.clone(), stand.clone())).unwrap()),
            _ => Outcome::ok(sb_rt::run(sequence(input, temp.clone())).unwrap()),
        }
    });
}
