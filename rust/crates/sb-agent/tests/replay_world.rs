//! `fixtures/sb-agent/W8-AG1/world.ts`.

#![allow(clippy::unwrap_used)]

mod common;

use std::cell::RefCell;
use std::path::Path;
use std::rc::Rc;

use common::*;
use hashlink::LinkedHashMap;
use sb_agent::agents::orchestrator::{Orchestrator, WorkerToolMetadata};
use sb_config::config::strada_deps::StradaDepsStatus;
use sb_contracts::AppError;
use sb_contracts::vault::vault_interface::{
    IVault, VaultFile, VaultFileKind, VaultFileLang, VaultKind, VaultQuery, VaultQueryResult,
    VaultStats, VaultSyncResult, VaultUpdate,
};
use sb_js::JsString;
use sb_js::json::Value;
use sb_records::identity::crash_recovery::CrashRecoveryContext;
use sb_records::identity::identity_state::IdentityState;
use sb_replay::Outcome;
use sb_retrieval::vault::vault_registry::VaultRegistry;

struct Vault(Value);

#[async_trait::async_trait(?Send)]
impl IVault for Vault {
    fn id(&self) -> String {
        text(&self.0, "id").unwrap()
    }
    fn kind(&self) -> VaultKind {
        VaultKind::UnityProject
    }
    fn root_path(&self) -> String {
        text(&self.0, "root").unwrap()
    }
    async fn init(&self) -> Result<(), AppError> {
        Ok(())
    }
    async fn sync(&self) -> Result<VaultSyncResult, AppError> {
        Err(AppError::new("unused"))
    }
    async fn query(&self, _: VaultQuery) -> Result<VaultQueryResult, AppError> {
        Err(AppError::new("unused"))
    }
    async fn stats(&self) -> Result<VaultStats, AppError> {
        Err(AppError::new("unused"))
    }
    async fn dispose(&self) -> Result<(), AppError> {
        Ok(())
    }
    fn list_files(&self) -> Result<Vec<VaultFile>, AppError> {
        if truthy(&self.0, "unreadable") {
            return Err(AppError::new("unreadable"));
        }
        Ok(list(&self.0, "files")
            .iter()
            .map(|path| VaultFile {
                path: path.as_str().unwrap().to_string_lossy(),
                blob_hash: String::new(),
                mtime_ms: 0.0,
                size: 0.0,
                lang: VaultFileLang::Csharp,
                kind: VaultFileKind::Source,
                indexed_at: 0.0,
            })
            .collect())
    }
    async fn read_file(&self, _: &str) -> Result<String, AppError> {
        Err(AppError::new("unused"))
    }
    fn on_update(&self, _: Rc<dyn Fn(VaultUpdate)>) -> Result<Rc<dyn Fn()>, AppError> {
        Ok(Rc::new(|| {}))
    }
}

fn register(registry: &VaultRegistry, spec: &Value) {
    let vault: Rc<dyn IVault> = Rc::new(Vault(spec.clone()));
    registry
        .register(vault.clone(), text(spec, "name").as_deref())
        .unwrap();
    if truthy(spec, "indexing") {
        registry.track_init(&vault, sb_rt::Task::pending());
    }
}

fn number(v: &Value, key: &str) -> f64 {
    v.get(key).and_then(Value::as_number).unwrap()
}

fn deps(v: &Value) -> StradaDepsStatus {
    let path = |key| v.get(key).and_then(Value::as_str).cloned();
    let version = |key| v.get(key).cloned().unwrap_or(Value::Null);
    StradaDepsStatus {
        core_installed: truthy(v, "coreInstalled"),
        core_path: path("corePath"),
        core_version: version("coreVersion"),
        modules_installed: truthy(v, "modulesInstalled"),
        modules_path: path("modulesPath"),
        modules_version: version("modulesVersion"),
        ..StradaDepsStatus::default()
    }
}

fn identity(v: &Value) -> IdentityState {
    IdentityState {
        agent_uuid: text(v, "agentUuid").unwrap(),
        agent_name: text(v, "agentName").unwrap(),
        first_boot_ts: number(v, "firstBootTs"),
        boot_count: number(v, "bootCount"),
        cumulative_uptime_ms: number(v, "cumulativeUptimeMs"),
        last_activity_ts: number(v, "lastActivityTs"),
        total_messages: number(v, "totalMessages"),
        total_tasks: number(v, "totalTasks"),
        project_context: JsString::from(text(v, "projectContext").unwrap().as_str()),
        clean_shutdown: truthy(v, "cleanShutdown"),
        previous_session_activity_ts: None,
    }
}

fn crash(v: &Value) -> CrashRecoveryContext {
    CrashRecoveryContext {
        was_crash: true,
        downtime_ms: number(v, "downtimeMs"),
        last_activity_ts: number(v, "lastActivityTs"),
        boot_count: number(v, "bootCount"),
        interrupted_trees: Vec::new(),
        interrupted_trees_measured: truthy(v, "interruptedTreesMeasured"),
    }
}

struct Framework(Value);

impl sb_agent::agents::orchestrator::FrameworkKnowledge for Framework {
    fn build_framework_knowledge_section(
        &self,
    ) -> Result<Option<JsString>, sb_agent::error::AgentError> {
        Ok(text(&self.0, "section")
            .filter(|s| !s.is_empty())
            .map(|s| JsString::from(s.as_str())))
    }

    fn get_last_trim(
        &self,
    ) -> Option<sb_codeintel::intelligence::framework::framework_prompt_generator::Trim> {
        let trim = self.0.get("trim").and_then(Value::as_object)?;
        let number = |key: &str| trim.get(key).and_then(Value::as_number).unwrap();
        Some(
            sb_codeintel::intelligence::framework::framework_prompt_generator::Trim {
                density: number("density"),
                untrimmed_chars: number("untrimmedChars") as usize,
                chars: number("chars") as usize,
            },
        )
    }
}

/// The orchestrator of a case, with the tools registered as the original registered them.
fn make(input: &Value, registered: Recorded, live: Option<LiveMap>) -> Rc<Orchestrator> {
    let tools: Vec<_> = list(input, "tools").iter().map(Tool::of).collect();
    let mut opts = options(
        Rc::new(Providers(Scripted::silent())),
        tools,
        Rc::default(),
        "/project",
    );
    opts.test_hooks = register_as_recorded(registered);
    opts.read_only = truthy(input, "readOnly");
    opts.source_project_path = text(input, "sourceProjectPath");
    opts.strada_deps = input.get("deps").map(deps);
    if let Some(state) = input.get("identity").map(identity) {
        opts.get_identity_state = Some(Rc::new(move || state.clone()));
    }
    opts.crash_recovery_context = input.get("crash").map(crash);
    if let Some(vaults) = input.get("vaults").and_then(Value::as_array) {
        let registry = VaultRegistry::new();
        for spec in vaults {
            register(&registry, spec);
        }
        opts.vault_registry = Some(registry);
    }
    match live {
        Some(live) => opts.live_tool_metadata = Some(live),
        None => {
            if let Some(record) = input.get("record").and_then(Value::as_object) {
                opts.tool_metadata_record = record
                    .iter()
                    .map(|(name, m)| (name.to_string_lossy(), metadata_of(m)))
                    .collect();
            }
        }
    }
    Orchestrator::new(opts).unwrap()
}

type Recorded = Rc<RefCell<Vec<Value>>>;
type LiveMap = Rc<RefCell<LinkedHashMap<String, WorkerToolMetadata>>>;

/// `JSON.parse(JSON.stringify(metadata))`.
fn metadata_value(m: &WorkerToolMetadata) -> Value {
    let mut entries = Vec::new();
    let mut flag = |key: &'static str, value: Option<bool>| {
        if let Some(value) = value {
            entries.push((key, Value::from(value)));
        }
    };
    flag("readOnly", m.read_only);
    flag("controlPlaneOnly", m.control_plane_only);
    flag("requiresBridge", m.requires_bridge);
    flag("available", m.available);
    if let Some(reason) = &m.availability_reason {
        entries.push(("availabilityReason", s(reason)));
    }
    obj(entries)
}

/// The same properties whatever their order: the original's order is that of each object.
fn same_metadata(held: &Orchestrator, expected: &[Value]) -> Value {
    let held = held.tool_metadata_for_tests();
    assert_eq!(held.len(), expected.len());
    Value::Array(
        held.iter()
            .zip(expected)
            .map(|((name, m), pair)| {
                let pair = pair.as_array().unwrap();
                let value = if metadata_of(&pair[1]) == *m {
                    pair[1].clone()
                } else {
                    metadata_value(m)
                };
                Value::Array(vec![s(name), value])
            })
            .collect(),
    )
}

/// The entries of the tools the original holds: one it refused may still have seeded metadata.
fn of_held(entries: &[Value], held: &[Value]) -> Vec<Value> {
    entries
        .iter()
        .filter(|e| held.contains(&e.as_array().unwrap()[0]))
        .cloned()
        .collect()
}

fn state(o: &Orchestrator, names: &[String]) -> Value {
    let definitions = o
        .build_worker_tool_definitions()
        .unwrap()
        .into_iter()
        .map(|d| {
            obj(vec![
                ("name", s(&d.name)),
                ("description", s(&d.description)),
                ("input_schema", Value::Object(d.input_schema)),
            ])
        })
        .collect();
    let verdicts = names
        .iter()
        .map(|name| {
            let offer = o.tool_offered_now(name);
            let mut entries = vec![("offered", Value::from(offer.offered))];
            if let Some(reason) = offer.reason {
                entries.push(("reason", s(&reason)));
            }
            Value::Array(vec![s(name), obj(entries)])
        })
        .collect();
    obj(vec![
        ("definitions", Value::Array(definitions)),
        ("offered", strings(o.offered_tool_names())),
        ("verdicts", Value::Array(verdicts)),
    ])
}

fn tool_names(input: &Value) -> Vec<String> {
    list(input, "tools")
        .iter()
        .map(|t| text(t, "name").unwrap())
        .collect()
}

fn prompt(o: &Orchestrator) -> Value {
    Value::String(o.system_prompt().unwrap())
}

fn run(op: &str, input: &Value, expected: &Value) -> Value {
    let registered = list(expected, "registered");
    match op {
        "prompt" => {
            mark();
            let o = make(input, Recorded::default(), None);
            if let Some(framework) = input.get("framework") {
                o.set_framework_prompt_generator(Rc::new(Framework(framework.clone())))
                    .unwrap();
            }
            obj(vec![("prompt", prompt(&o)), ("logs", logs())])
        }
        "vault-arrives" => {
            let registry = VaultRegistry::new();
            let mut opts = options(
                Rc::new(Providers(Scripted::silent())),
                Vec::new(),
                Rc::default(),
                "/project",
            );
            opts.vault_registry = Some(registry.clone());
            let o = Orchestrator::new(opts).unwrap();
            let before = prompt(&o);
            register(
                &registry,
                &obj(vec![
                    ("id", s("late")),
                    ("root", s("/project")),
                    ("files", strings(["a.cs".to_owned()])),
                ]),
            );
            obj(vec![("before", before), ("after", prompt(&o))])
        }
        "tools" => {
            mark();
            let known: Recorded =
                Rc::new(RefCell::new(of_held(registered, list(expected, "held"))));
            let o = make(input, known.clone(), None);
            let mut names = tool_names(input);
            names.push("nothing_registered".to_owned());
            let after_construction = same_metadata(&o, registered);
            let held_first = o.held_tools_for_tests();
            let first = state(&o, &names);
            let second = state(&o, &names);
            o.remove_tool("file_read");
            // A tool added later is registered with what the original made of it.
            known.replace(of_held(
                list(expected, "later"),
                list(expected, "heldLater"),
            ));
            let added = |name: &str, description: Option<&str>| {
                let description = description.map_or_else(
                    || format!("Does {name}. {}", "x".repeat(sb_js::len16(name) * 7)),
                    str::to_owned,
                );
                let schema = list(input, "tools")[0].get("inputSchema").cloned().unwrap();
                Tool::of(&obj(vec![
                    ("name", s(name)),
                    ("description", s(&description)),
                    ("inputSchema", schema),
                ]))
            };
            o.add_tool(added("late_tool", None), None).unwrap();
            o.add_tool(added("file_write", Some("again")), None)
                .unwrap();
            names.push("late_tool".to_owned());
            let after = state(&o, &names);
            obj(vec![
                ("registered", after_construction),
                ("held", strings(held_first)),
                ("first", first),
                ("second", second),
                ("later", same_metadata(&o, list(expected, "later"))),
                ("heldLater", strings(o.held_tools_for_tests())),
                ("after", after),
                ("logs", logs()),
            ])
        }
        "live" => {
            let record = input.get("record").and_then(Value::as_object).unwrap();
            let live: LiveMap = Rc::new(RefCell::new(
                record
                    .iter()
                    .map(|(name, m)| (name.to_string_lossy(), metadata_of(m)))
                    .collect(),
            ));
            let o = make(
                input,
                Rc::new(RefCell::new(of_held(registered, list(expected, "held")))),
                Some(live.clone()),
            );
            let held = same_metadata(&o, registered);
            let names = tool_names(input);
            let before = state(&o, &names);
            let set = |name: &str, read_only, available, reason: Option<&str>| {
                live.borrow_mut().replace(
                    name.to_owned(),
                    WorkerToolMetadata {
                        read_only: Some(read_only),
                        available: Some(available),
                        availability_reason: reason.map(str::to_owned),
                        ..WorkerToolMetadata::default()
                    },
                );
            };
            set("unity_compile", true, true, None);
            set("file_read", true, false, Some("gone"));
            set("aa_first", false, false, Some("live reason"));
            obj(vec![
                ("registered", held),
                ("held", strings(o.held_tools_for_tests())),
                ("before", before),
                ("after", state(&o, &names)),
            ])
        }
        "breaker" => breaker(input),
        "paths" => paths(input),
        other => panic!("unknown op {other}"),
    }
}

fn breaker(input: &Value) -> Value {
    let o = plain();
    let results = list(input, "calls")
        .iter()
        .map(|call| {
            let call = call.as_array().unwrap();
            let part = |i: usize| call[i].as_str().map(JsString::to_string_lossy);
            let (op, scope, name) = (part(0).unwrap(), part(1).unwrap(), part(2).unwrap());
            let target = call[3].as_str().cloned();
            if op != "broken" {
                o.track_tool_error(&scope, &name, op == "error", target.as_ref());
                return Value::from(o.breaker_scopes_for_tests() as f64);
            }
            let now = call[4].as_number().unwrap();
            match o.tool_is_circuit_broken(&scope, &name, target.as_ref(), Some(now)) {
                None => Value::Null,
                Some(v) => obj(vec![
                    ("count", Value::from(v.count)),
                    ("measured", s(v.measured.as_str())),
                    ("retryAfterMs", Value::from(v.retry_after_ms)),
                ]),
            }
        })
        .collect();
    Value::Array(results)
}

fn paths(input: &Value) -> Value {
    let o = plain();
    for grant in list(input, "grants") {
        let grant = grant.as_array().unwrap();
        let paths: Vec<String> = grant[1]
            .as_array()
            .unwrap()
            .iter()
            .map(|p| p.as_str().unwrap().to_string_lossy())
            .collect();
        o.seed_user_authorized_paths(&grant[0].as_str().unwrap().to_string_lossy(), &paths);
    }
    let store = o
        .authorization_store()
        .borrow()
        .iter()
        .map(|(chat, paths)| Value::Array(vec![s(chat), strings(paths.clone())]))
        .collect();
    let snapshots = ["a", "b", "c", "none"]
        .iter()
        .map(|chat| strings(o.user_authorized_paths_snapshot(chat)))
        .collect();
    obj(vec![
        ("store", Value::Array(store)),
        ("snapshots", Value::Array(snapshots)),
    ])
}

#[test]
fn the_recorded_world_replays_equal() {
    let logs = sb_replay::TempDir::new().unwrap();
    sb_log::create_logger("debug", &format!("{}/world.log", logs.path())).unwrap();
    let fixture =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/sb-agent/W8-AG1/world.json");
    let cases = sb_replay::load(&fixture).unwrap();
    let report = sb_replay::replay(&cases, |case| {
        let (op, input) = (case.op.clone(), case.input.clone());
        let expected = match &case.expect {
            Outcome::Ok(v) => v.clone(),
            Outcome::Err { .. } => Value::Null,
        };
        Outcome::Ok(sb_rt::run(async move { run(&op, &input, &expected) }).unwrap())
    });
    assert!(report.failed == 0, "{report}");
}
