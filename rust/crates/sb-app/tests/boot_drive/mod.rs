//! What a recorded boot report is made from, and its value.

// Each test file uses a part of it.
#![allow(dead_code)]

use sb_app::core::boot_report::{
    CapabilitySnapshotOptions, EmbeddingState, EmbeddingStatusLike, McpLoadFailure, RefusedCopy,
    StradaMcpRuntimeStatusLike, SupervisorWired, Surroundings, VaultRetrieval,
};
use sb_config::config::config_types::Config;
use sb_config::config::strada_deps::StradaDepsStatus;
use sb_js::JsString;
use sb_js::json::{Object, Value};
use sb_values::common::capability_contract::BootReport;

pub fn get<'a>(value: &'a Value, key: &str) -> &'a Value {
    static NULL: Value = Value::Null;
    value.get(key).unwrap_or(&NULL)
}

pub fn text(value: &Value) -> String {
    value
        .as_str()
        .map(|s| s.to_string_lossy())
        .unwrap_or_default()
}

pub fn flag(value: &Value) -> Option<bool> {
    match value {
        Value::Bool(b) => Some(*b),
        _ => None,
    }
}

pub fn string(s: &str) -> Value {
    Value::from(s)
}

pub fn list(items: Vec<Value>) -> Value {
    Value::from(items)
}

pub fn object(pairs: Vec<(&str, Value)>) -> Value {
    let mut out = Object::new();
    for (key, value) in pairs {
        out.insert(JsString::from(key), value);
    }
    Value::from(out)
}

pub fn report_value(report: &BootReport) -> Value {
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

/// The options a case names, over the files of `install`.
pub fn snapshot_options<'a>(
    config: &'a Config,
    surroundings: Surroundings,
    install: String,
    options: &Value,
    deps: Option<&'a StradaDepsStatus>,
) -> CapabilitySnapshotOptions<'a> {
    let mut snapshot =
        CapabilitySnapshotOptions::new(config, surroundings, &text(get(options, "channelType")));
    snapshot.install_root = Some(install);
    snapshot.channel_healthy = flag(get(options, "channelHealthy"));
    snapshot.daemon_mode = flag(get(options, "daemonMode")) == Some(true);
    snapshot.provider_healthy = flag(get(options, "providerHealthy"));
    snapshot.embedding_status = options.get("embeddingStatus").and_then(|e| {
        e.get("state").map(|state| EmbeddingStatusLike {
            state: match text(state).as_str() {
                "degraded" => EmbeddingState::Degraded,
                "disabled" => EmbeddingState::Disabled,
                _ => EmbeddingState::Active,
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
    snapshot.strada_deps = deps;
    snapshot
}
