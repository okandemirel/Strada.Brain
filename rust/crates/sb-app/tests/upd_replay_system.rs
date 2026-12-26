//! The process-list readers, the death notice, a crash loop under the real supervisor and boot
//! reports, as `rust/fixtures/sb-app/W10-UPD1/record-system.ts` recorded them.

// Helpers of a test file are test code, which may unwrap.
#![allow(clippy::unwrap_used, clippy::disallowed_methods, clippy::string_slice)]
#![cfg(unix)]

use std::cell::RefCell;
use std::fs;
use std::path::Path;
use std::rc::Rc;

use sb_app::core::auto_updater::{
    parse_lsof_cwd, parse_ps_runtime_processes, parse_windows_runtime_processes,
};
use sb_app::core::boot_report::{
    CapabilitySnapshotOptions, EmbeddingState, EmbeddingStatusLike, McpLoadFailure, RefusedCopy,
    StradaMcpRuntimeStatusLike, SupervisorWired, Surroundings, VaultRetrieval, build_boot_report,
};
use sb_app::gateway::daemon::{Daemon, DaemonOptions, DaemonSurroundings, SystemProcess};
use sb_app::gateway::supervisor_death::{
    LastExit, SupervisorDeathOptions, SupervisorDeathReport, TelegramTarget,
    announce_supervisor_death, describe_supervisor_death, telegram_chat_ids_from_env,
};
use sb_config::config::config::{load_config, reset_config_cache};
use sb_js::JsString;
use sb_js::json::{self, Object, Value};
use sb_log::logger::create_logger;
use sb_log::runtime_paths::Env;
use sb_net::net::{Fetch, Headers, RequestInit, Response, Thrown};
use sb_replay::{Case, Outcome, TempDir, assert_replay};
use sb_rt::Task;
use sb_security::security::browser_security::FetchBody;
use sb_values::common::capability_contract::BootReport;

fn get<'a>(value: &'a Value, key: &str) -> &'a Value {
    static NULL: Value = Value::Null;
    value.get(key).unwrap_or(&NULL)
}

fn text(value: &Value) -> String {
    value
        .as_str()
        .map(|s| s.to_string_lossy())
        .unwrap_or_default()
}

fn flag(value: &Value) -> Option<bool> {
    match value {
        Value::Bool(b) => Some(*b),
        _ => None,
    }
}

fn string(s: &str) -> Value {
    Value::from(s)
}

fn list(items: Vec<Value>) -> Value {
    Value::from(items)
}

fn object(pairs: Vec<(&str, Value)>) -> Value {
    let mut out = Object::new();
    for (key, value) in pairs {
        out.insert(JsString::from(key), value);
    }
    Value::from(out)
}

fn processes(lines: Vec<sb_app::core::auto_updater::ProcessLine>) -> Value {
    list(
        lines
            .into_iter()
            .map(|p| {
                object(vec![
                    ("pid", Value::Number(p.pid)),
                    ("command", string(&p.command)),
                ])
            })
            .collect(),
    )
}

struct Chats {
    statuses: Vec<f64>,
    requests: RefCell<Vec<String>>,
}

impl Fetch for Chats {
    fn fetch(&self, url: &str, init: RequestInit) -> Task<Result<Response, Thrown>> {
        let body = match init.body {
            Some(FetchBody::Text(text)) => text,
            _ => String::new(),
        };
        let mut requests = self.requests.borrow_mut();
        let status = self.statuses[requests.len() % self.statuses.len()];
        requests.push(format!("{url} {body}"));
        let done = Task::pending();
        done.settle(if status == 0.0 {
            Err(Thrown::type_error("offline"))
        } else {
            Ok(Response::new(status, Headers::new(), None))
        });
        done
    }
}

fn report_of(value: &Value) -> SupervisorDeathReport {
    let last = get(value, "lastExit");
    SupervisorDeathReport {
        at: text(get(value, "at")),
        restarts: get(value, "restarts").as_number().unwrap(),
        max_restarts: get(value, "maxRestarts").as_number().unwrap(),
        last_exit: LastExit {
            code: get(last, "code").as_number(),
            signal: get(last, "signal").as_str().map(|s| s.to_string_lossy()),
        },
        entry_point: text(get(value, "entryPoint")),
        log_hint: text(get(value, "logHint")),
    }
}

fn announce(input: &Value) -> Value {
    let temp = TempDir::new().unwrap();
    let marker = Path::new(&temp.path()).join("a/b/marker.json");
    let strings =
        |k: &str| -> Vec<String> { get(input, k).as_array().unwrap().iter().map(text).collect() };
    let chats = Rc::new(Chats {
        statuses: get(input, "statuses")
            .as_array()
            .unwrap()
            .iter()
            .map(|s| s.as_number().unwrap())
            .collect(),
        requests: RefCell::default(),
    });
    let report = report_of(get(input, "report"));
    let described = describe_supervisor_death(&report);
    let chat_ids = strings("chats");
    let options = SupervisorDeathOptions {
        marker_path: marker.to_str().unwrap().to_owned(),
        telegram: (!chat_ids.is_empty()).then(|| TelegramTarget {
            token: "tok".to_owned(),
            chat_ids,
        }),
        fetch: chats.clone(),
        timeout_ms: None,
    };
    let outcome =
        sb_rt::run(async move { announce_supervisor_death(report, options).await }).unwrap();
    let folder: Vec<Value> = fs::read_dir(marker.parent().unwrap())
        .unwrap()
        .map(|e| string(e.unwrap().file_name().to_str().unwrap()))
        .collect();
    object(vec![
        (
            "outcome",
            list(vec![
                Value::Bool(outcome.marker_written),
                Value::Number(outcome.telegram_attempted),
                Value::Number(outcome.telegram_delivered),
            ]),
        ),
        (
            "requests",
            list(chats.requests.borrow().iter().map(|r| string(r)).collect()),
        ),
        ("marker", string(&fs::read_to_string(&marker).unwrap())),
        ("folder", list(folder)),
        ("text", string(&described)),
    ])
}

/// The recorded runs need the `node` that runs the recordings.
fn crash_loop(input: &Value) -> Value {
    let temp = TempDir::new().unwrap();
    let root = fs::canonicalize(temp.path()).unwrap();
    let root_text = root.to_str().unwrap().to_owned();
    let entry = root.join("child.cjs");
    fs::write(&entry, text(get(input, "script"))).unwrap();
    let runs = root.join("runs");
    let marker = root.join("marker.json");
    let mut env: Env = std::env::vars().collect();
    env.remove("TELEGRAM_BOT_TOKEN");
    env.insert("LOG_FILE".to_owned(), "the-log".to_owned());
    let process = Rc::new(SystemProcess::new(env, "node".to_owned(), Vec::new()));
    let marker_text = marker.to_str().unwrap().to_owned();
    let options = DaemonOptions {
        entry_point: Some(entry.to_str().unwrap().to_owned()),
        args: Some(vec![runs.to_str().unwrap().to_owned(), "start".to_owned()]),
        max_restarts: get(input, "maxRestarts").as_number(),
        base_delay: Some(5.0),
        max_delay: Some(8.0),
        platform: None,
    };
    let around = DaemonSurroundings {
        process: process.clone(),
        module_dir: root_text.clone(),
        marker_path: Rc::new(move || marker_text.clone()),
        fetch: Rc::new(Chats {
            statuses: vec![200.0],
            requests: RefCell::default(),
        }),
    };
    let watched = marker.clone();
    let running = sb_rt::run(async move {
        let daemon = Daemon::new(options, around);
        daemon.start().await.unwrap();
        while !watched.exists() {
            let tick: Task<()> = Task::pending();
            let done = tick.clone();
            sb_rt::set_timeout(10.0, move || done.settle(()));
            tick.await;
        }
        daemon.is_running()
    })
    .unwrap();
    let mut written = fs::read_to_string(&marker)
        .unwrap()
        .replace(&root_text, "$S");
    let at = written.find("\"at\": \"").unwrap() + 7;
    let end = at + written[at..].find('"').unwrap();
    written.replace_range(at..end, "AT");
    object(vec![
        ("runs", string(&fs::read_to_string(&runs).unwrap())),
        ("running", Value::Bool(running)),
        ("exitCode", Value::Number(f64::from(process.exit_code()))),
        ("marker", string(&written)),
    ])
}

fn report_value(report: &BootReport) -> Value {
    let stages = report
        .stages
        .iter()
        .map(|s| {
            let mut pairs = vec![
                ("id", string(s.id.as_str())),
                ("label", string(&s.label)),
                ("status", string(s.status.as_str())),
                ("detail", string(&s.detail)),
            ];
            if let Some(notices) = &s.notices {
                pairs.push(("notices", list(notices.iter().map(|n| string(n)).collect())));
            }
            object(pairs)
        })
        .collect();
    let capabilities = report
        .capabilities
        .iter()
        .map(|c| {
            object(vec![
                ("id", string(&c.id)),
                ("name", string(&c.name)),
                ("area", string(&c.area)),
                ("tier", string(c.tier.as_str())),
                ("status", string(c.status.as_str())),
                ("truth", string(c.truth.as_str())),
                ("detail", string(&c.detail)),
                ("defaultSurface", Value::Bool(c.default_surface)),
            ])
        })
        .collect();
    let golden = &report.golden_path;
    object(vec![
        ("generatedAt", string("AT")),
        ("channelType", string(&report.channel_type)),
        ("stages", list(stages)),
        ("capabilities", list(capabilities)),
        (
            "goldenPath",
            object(vec![
                (
                    "channels",
                    list(golden.channels.iter().map(|c| string(c)).collect()),
                ),
                ("recommendedPreset", string(golden.recommended_preset)),
                (
                    "protectedWorkflows",
                    list(
                        golden
                            .protected_workflows
                            .iter()
                            .map(|w| string(w))
                            .collect(),
                    ),
                ),
            ]),
        ),
        (
            "startupNotices",
            list(report.startup_notices.iter().map(|n| string(n)).collect()),
        ),
    ])
}

fn boot(input: &Value) -> Value {
    let temp = TempDir::new().unwrap();
    let root = fs::canonicalize(temp.path()).unwrap();
    let root_text = root.to_str().unwrap().to_owned();
    for dir in ["unity/Assets", "home", "install"] {
        fs::create_dir_all(root.join(dir)).unwrap();
    }
    let mut package = vec![];
    if flag(get(input, "deps")) == Some(true) {
        package.push(("dependencies", object(vec![("nodemailer", string("1"))])));
    }
    if flag(get(input, "scripts")) == Some(true) {
        package.push((
            "scripts",
            object(vec![
                ("test:pentest", string("x")),
                ("test:security", string("y")),
            ]),
        ));
    }
    fs::write(
        root.join("install/package.json"),
        json::stringify(&object(package)).unwrap().to_string(),
    )
    .unwrap();
    let mut env = Env::new();
    env.insert("STRADA_HOME".to_owned(), format!("{root_text}/home"));
    env.insert(
        "ANTHROPIC_API_KEY".to_owned(),
        format!("sk-{}", "ant-api03-invented"),
    );
    env.insert(
        "UNITY_PROJECT_PATH".to_owned(),
        format!("{root_text}/unity"),
    );
    if let Value::Object(envs) = get(input, "envs") {
        for (k, v) in envs.iter() {
            env.insert(k.to_string_lossy(), text(v));
        }
    }
    let surroundings = Surroundings {
        env: env.clone(),
        module_dir: format!("{root_text}/install/dist/core"),
    };
    let marker = surroundings.supervisor_death_marker_path();
    if let Some(body) = get(input, "marker").as_str() {
        fs::create_dir_all(Path::new(&marker).parent().unwrap()).unwrap();
        fs::write(&marker, body.to_string_lossy()).unwrap();
    }
    reset_config_cache();
    let config = load_config(Some(&env)).unwrap();
    let options = get(input, "options");
    let mut snapshot =
        CapabilitySnapshotOptions::new(&config, surroundings, &text(get(options, "channelType")));
    snapshot.install_root = Some(format!("{root_text}/install"));
    snapshot.channel_healthy = flag(get(options, "channelHealthy"));
    snapshot.daemon_mode = flag(get(options, "daemonMode")) == Some(true);
    snapshot.provider_healthy = flag(get(options, "providerHealthy"));
    snapshot.embedding_status = options.get("embeddingStatus").and_then(|e| {
        e.get("state").map(|state| EmbeddingStatusLike {
            state: if text(state) == "degraded" {
                EmbeddingState::Degraded
            } else {
                EmbeddingState::Active
            },
            verified: flag(get(e, "verified")) == Some(true),
            using_hash_fallback: flag(get(e, "usingHashFallback")) == Some(true),
            notice: get(e, "notice").as_str().map(|n| n.to_string_lossy()),
        })
    });
    snapshot.deployment_wired = flag(get(options, "deploymentWired")) == Some(true);
    snapshot.alerting_wired = flag(get(options, "alertingWired")) == Some(true);
    snapshot.backup_wired = flag(get(options, "backupWired")) == Some(true);
    snapshot.primary_provider_supports_streaming =
        flag(get(options, "primaryProviderSupportsStreaming"));
    snapshot.supervisor_wired = match get(options, "supervisorWired") {
        Value::Bool(true) => Some(SupervisorWired::Yes),
        Value::Bool(false) => Some(SupervisorWired::No),
        Value::String(_) => Some(SupervisorWired::NotMeasured),
        _ => None,
    };
    snapshot.multi_agent_wired = flag(get(options, "multiAgentWired"));
    snapshot.delegation_wired = flag(get(options, "delegationWired"));
    let number = |v: &Value, k: &str| get(v, k).as_number().unwrap();
    snapshot.vault_retrieval = options.get("vaultRetrieval").and_then(|v| {
        v.get("registered").map(|_| VaultRetrieval {
            registered: number(v, "registered"),
            semantic: flag(get(v, "semantic")) == Some(true),
            pending: flag(get(v, "pending")),
        })
    });
    let opt_text = |v: &Value, k: &str| get(v, k).as_str().map(|s| s.to_string_lossy());
    snapshot.strada_mcp_runtime = options.get("stradaMcpRuntime").and_then(|v| {
        v.get("installed")
            .map(|installed| StradaMcpRuntimeStatusLike {
                installed: flag(installed) == Some(true),
                source_path: opt_text(v, "sourcePath"),
                version: opt_text(v, "version"),
                tool_count: get(v, "toolCount").as_number(),
                resource_count: get(v, "resourceCount").as_number(),
                prompt_count: get(v, "promptCount").as_number(),
                bridge_configured: flag(get(v, "bridgeConfigured")) == Some(true),
                bridge_connected: flag(get(v, "bridgeConnected")) == Some(true),
                bridge_state: text(get(v, "bridgeState")),
                available_tool_count: number(v, "availableToolCount"),
                unavailable_tool_count: number(v, "unavailableToolCount"),
                active_editor_port: get(v, "activeEditorPort").as_number(),
                active_editor_instance_id: opt_text(v, "activeEditorInstanceId"),
                active_editor_project_name: opt_text(v, "activeEditorProjectName"),
                editor_selection_source: opt_text(v, "editorSelectionSource"),
                editor_discovery_count: get(v, "editorDiscoveryCount").as_number(),
                bridge_unavailable_reason: opt_text(v, "bridgeUnavailableReason"),
                last_error: opt_text(v, "lastError"),
                install_source: opt_text(v, "installSource"),
                refused_copy: v.get("refusedCopy").and_then(|c| {
                    c.get("path").map(|path| RefusedCopy {
                        path: text(path),
                        reason: text(get(c, "reason")),
                    })
                }),
            })
    });
    snapshot.strada_mcp_load_failure = options.get("stradaMcpLoadFailure").and_then(|v| {
        v.get("detail").map(|detail| McpLoadFailure {
            refused: flag(get(v, "refused")) == Some(true),
            detail: text(detail),
        })
    });
    let notices = get(options, "startupNotices")
        .as_array()
        .map(|a| a.iter().map(text).collect());
    let report = build_boot_report(&snapshot, notices);
    let written = json::stringify(&report_value(&report))
        .unwrap()
        .to_string()
        .replace(&root_text, "$S");
    object(vec![
        ("report", string(&written)),
        ("markerLeft", Value::Bool(Path::new(&marker).exists())),
    ])
}

fn answer(case: &Case) -> Value {
    let input = &case.input;
    let listing = || text(input);
    match case.op.as_str() {
        "parsePsRuntimeProcesses" => processes(parse_ps_runtime_processes(&listing())),
        "parseWindowsRuntimeProcesses" => processes(parse_windows_runtime_processes(&listing())),
        "parseLsofCwd" => parse_lsof_cwd(&listing()).map_or(Value::Null, |c| string(&c)),
        "ids" => {
            let env: Env = match input {
                Value::Object(o) => o
                    .iter()
                    .map(|(k, v)| (k.to_string_lossy(), text(v)))
                    .collect(),
                _ => Env::new(),
            };
            telegram_chat_ids_from_env(&env).map_or(Value::Null, |t| {
                object(vec![
                    ("token", string(&t.token)),
                    (
                        "chatIds",
                        list(t.chat_ids.iter().map(|c| string(c)).collect()),
                    ),
                ])
            })
        }
        "announce" => announce(input),
        "daemon" => crash_loop(input),
        _ => boot(input),
    }
}

#[test]
fn the_recorded_system_cases_replay_equal() {
    let logs = TempDir::new().unwrap();
    create_logger("error", &format!("{}/log.txt", logs.path())).unwrap();
    let fixture =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/sb-app/W10-UPD1/system.json");
    let report = assert_replay(&fixture, |case: &Case| Outcome::ok(answer(case)));
    assert!(report.total >= 150, "{report}");
}
