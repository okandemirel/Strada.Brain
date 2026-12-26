//! `core/boot-report.ts`: what this boot really has, as opposed to what its config declares.

use std::fs;
use std::path::Path;

use sb_config::config::config_types::Config;
use sb_config::config::strada_deps::{
    FrameworkKind, StradaDepsStatus, describe_framework_checkout,
};
use sb_js::json::Value;
use sb_js::{date, number, path};
use sb_log::runtime_paths::{self, Env, RuntimePathOptions};
use sb_rt::date_now;
use sb_values::channels::channel_spec::parse_channel_spec;
use sb_values::common::capability_contract::{
    BootReport, BootStageId, BootStageReport, BootStageStatus, CapabilityDescriptor,
    CapabilityStatus, CapabilityTier, CapabilityTruth, GoldenPath,
};
use sb_values::common::constants::SupportedChannelType;

use crate::core::auto_updater::js;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EmbeddingState {
    Disabled,
    Active,
    Degraded,
}

#[derive(Clone, Debug)]
pub struct EmbeddingStatusLike {
    pub state: EmbeddingState,
    pub verified: bool,
    pub using_hash_fallback: bool,
    pub notice: Option<String>,
}

#[derive(Clone, Debug)]
pub struct RefusedCopy {
    pub path: String,
    pub reason: String,
}

#[derive(Clone, Debug, Default)]
pub struct StradaMcpRuntimeStatusLike {
    pub installed: bool,
    pub source_path: Option<String>,
    pub version: Option<String>,
    pub tool_count: Option<f64>,
    pub resource_count: Option<f64>,
    pub prompt_count: Option<f64>,
    pub bridge_configured: bool,
    pub bridge_connected: bool,
    pub bridge_state: String,
    pub available_tool_count: f64,
    pub unavailable_tool_count: f64,
    pub active_editor_port: Option<f64>,
    pub active_editor_instance_id: Option<String>,
    pub active_editor_project_name: Option<String>,
    pub editor_selection_source: Option<String>,
    pub editor_discovery_count: Option<f64>,
    pub bridge_unavailable_reason: Option<String>,
    pub last_error: Option<String>,
    pub install_source: Option<String>,
    pub refused_copy: Option<RefusedCopy>,
}

#[derive(Clone, Debug)]
pub struct McpLoadFailure {
    pub refused: bool,
    pub detail: String,
}

/// Whether a `SupervisorBrain` was built: measured by a boot, or a caller that never boots.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SupervisorWired {
    Yes,
    No,
    NotMeasured,
}

#[derive(Clone, Copy, Debug)]
pub struct VaultRetrieval {
    pub registered: f64,
    pub semantic: bool,
    pub pending: Option<bool>,
}

/// Where the report reads files from: `process.env` and the folder of the original's module.
#[derive(Clone, Debug)]
pub struct Surroundings {
    pub env: Env,
    pub module_dir: String,
}

impl Surroundings {
    fn runtime_paths(&self) -> runtime_paths::RuntimePaths {
        runtime_paths::resolve_runtime_paths(&RuntimePathOptions {
            env: Some(self.env.clone()),
            module_dir: Some(self.module_dir.clone()),
            ..RuntimePathOptions::default()
        })
    }
}

#[derive(Clone)]
pub struct CapabilitySnapshotOptions<'a> {
    pub config: &'a Config,
    pub surroundings: Surroundings,
    pub install_root: Option<String>,
    pub channel_type: String,
    pub channel_healthy: Option<bool>,
    pub daemon_mode: bool,
    pub provider_healthy: Option<bool>,
    pub embedding_status: Option<EmbeddingStatusLike>,
    pub deployment_wired: bool,
    pub alerting_wired: bool,
    pub backup_wired: bool,
    pub strada_mcp_runtime: Option<StradaMcpRuntimeStatusLike>,
    pub strada_mcp_load_failure: Option<McpLoadFailure>,
    /// The boot's dependency scan; absent when the caller did not scan.
    pub strada_deps: Option<&'a StradaDepsStatus>,
    pub primary_provider_supports_streaming: Option<bool>,
    /// Absent when a boot did not report.
    pub supervisor_wired: Option<SupervisorWired>,
    pub multi_agent_wired: Option<bool>,
    pub delegation_wired: Option<bool>,
    pub vault_retrieval: Option<VaultRetrieval>,
}

impl<'a> CapabilitySnapshotOptions<'a> {
    pub fn new(config: &'a Config, surroundings: Surroundings, channel_type: &str) -> Self {
        Self {
            config,
            surroundings,
            install_root: None,
            channel_type: channel_type.to_owned(),
            channel_healthy: None,
            daemon_mode: false,
            provider_healthy: None,
            embedding_status: None,
            deployment_wired: false,
            alerting_wired: false,
            backup_wired: false,
            strada_mcp_runtime: None,
            strada_mcp_load_failure: None,
            strada_deps: None,
            primary_provider_supports_streaming: None,
            supervisor_wired: None,
            multi_agent_wired: None,
            delegation_wired: None,
            vault_retrieval: None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HealthStatus {
    Pass,
    Warn,
    Fail,
}

#[derive(Clone, Debug, PartialEq)]
pub struct CapabilityHealthSummary {
    pub status: HealthStatus,
    pub detail: String,
    pub fix: Option<String>,
}

const REQUIRED_PENTEST_SCRIPTS: [&str; 5] = [
    "pentest/scripts/run-all-tests.sh",
    "pentest/scripts/test-sast.sh",
    "pentest/scripts/test-path-traversal.sh",
    "pentest/scripts/test-command-injection.sh",
    "pentest/scripts/test-ssrf.sh",
];

use CapabilityStatus as Status;
use CapabilityTier as Tier;
use CapabilityTruth as Truth;

#[allow(clippy::too_many_arguments)]
fn capability(
    id: &str,
    name: &str,
    area: &str,
    tier: Tier,
    status: Status,
    truth: Truth,
    detail: impl Into<String>,
    default_surface: bool,
) -> CapabilityDescriptor {
    CapabilityDescriptor {
        id: id.to_owned(),
        name: name.to_owned(),
        area: area.to_owned(),
        tier,
        status,
        truth,
        detail: detail.into(),
        default_surface,
    }
}

fn has_package_dependency(install_root: &str, package_name: &str) -> bool {
    if Path::new(&path::join(&[install_root, "node_modules", package_name])).exists() {
        return true;
    }
    js::read_json(&path::join(&[install_root, "package.json"])).is_some_and(|package| {
        ["dependencies", "devDependencies"]
            .iter()
            .any(|key| js::truthy(package.get(key).and_then(|d| d.get(package_name))))
    })
}

fn has_required_pentest_scripts(install_root: &str) -> bool {
    REQUIRED_PENTEST_SCRIPTS
        .iter()
        .all(|script| Path::new(&path::join(&[install_root, script])).exists())
}

fn non_empty(text: Option<&str>) -> Option<&str> {
    text.filter(|t| !t.is_empty())
}

/// Strada.Modules, said one of four ways: installed in the project, present but not loaded by
/// Unity, available beside the install, or nowhere.
fn modules_capability(deps: Option<&StradaDepsStatus>) -> CapabilityDescriptor {
    let make = |status, truth, detail: String| {
        capability(
            "strada-modules",
            "Strada.Modules",
            "Unity",
            Tier::Beta,
            status,
            truth,
            detail,
            false,
        )
    };
    let Some(deps) = deps else {
        return make(
            Status::Inactive,
            Truth::DeclaredOnly,
            "Strada.Modules was not looked for: this caller ran no dependency scan.".to_owned(),
        );
    };
    if deps.modules_installed {
        let at = deps
            .modules_path
            .as_ref()
            .filter(|p| !p.is_empty())
            .map(|p| format!(" at {}", p.to_string_lossy()))
            .unwrap_or_default();
        let version = if js::truthy(Some(&deps.modules_version)) {
            format!(" (v{})", js::text(&deps.modules_version).to_string_lossy())
        } else {
            String::new()
        };
        return make(
            Status::Active,
            Truth::Wired,
            format!("Strada.Modules is installed in the project{at}{version}."),
        );
    }
    let not_loaded = match &deps.modules_incomplete {
        Some(text) => Some(text.to_string_lossy()),
        None => deps.modules_unreferenced.clone(),
    };
    let mut parts = Vec::new();
    if let Some(not_loaded) = not_loaded.filter(|n| !n.is_empty()) {
        parts.push(format!("Strada.Modules is not installed: {not_loaded}."));
    }
    if let Some(checkout) = &deps.modules_checkout {
        parts.push(format!(
            "{}.",
            describe_framework_checkout(FrameworkKind::Modules, checkout)
        ));
    }
    make(
        Status::Inactive,
        Truth::Wired,
        if parts.is_empty() {
            "Strada.Modules is not installed in the project, and no checkout was found (STRADA_MODULES_PATH, or ../Strada.Modules beside this install).".to_owned()
        } else {
            parts.join(" ")
        },
    )
}

pub fn build_capability_snapshot(
    options: &CapabilitySnapshotOptions<'_>,
) -> Vec<CapabilityDescriptor> {
    let config = options.config;
    let install_root = options
        .install_root
        .clone()
        .unwrap_or_else(|| options.surroundings.runtime_paths().install_root);
    let nodemailer = has_package_dependency(&install_root, "nodemailer");
    let pentest_ready = has_required_pentest_scripts(&install_root);
    let embedding = options.embedding_status.as_ref();
    let embedding_state = embedding.map(|e| e.state);
    let degraded_embedding = embedding_state == Some(EmbeddingState::Degraded);
    let rag_status = if !config.rag.enabled {
        Status::Inactive
    } else if degraded_embedding {
        Status::Degraded
    } else {
        Status::Active
    };
    let rag_truth = if !config.rag.enabled {
        Truth::Wired
    } else if embedding.is_some_and(|e| e.verified) {
        Truth::HealthChecked
    } else if embedding_state == Some(EmbeddingState::Active) {
        Truth::Wired
    } else {
        Truth::DeclaredOnly
    };
    let set = |t: &Option<String>| non_empty(t.as_deref()).is_some();
    let extended_channels = set(&config.telegram.bot_token)
        || set(&config.discord.bot_token)
        || set(&config.slack.bot_token)
        || set(&config.teams.app_id);
    let mcp = options.strada_mcp_runtime.as_ref();
    let mcp_installed = mcp.is_some_and(|m| m.installed);
    let connected = mcp.is_some_and(|m| m.bridge_connected);
    let multi_agent_configured = config.agent.enabled;
    let multi_agent_not_built = multi_agent_configured && options.multi_agent_wired == Some(false);
    let multi_agent_enabled = multi_agent_configured && !multi_agent_not_built;
    let supervisor_enabled = config.supervisor.enabled;
    let delegation_configured = multi_agent_configured && config.delegation.enabled;
    let delegation_not_built = delegation_configured && options.delegation_wired == Some(false);
    let delegation_enabled = delegation_configured && !delegation_not_built;
    let delegation_blocked = !multi_agent_configured && config.delegation.enabled;
    let not_built_reason = if options.daemon_mode {
        "see the startup notices"
    } else {
        "it is built only in daemon mode, and STRADA_DAEMON_ENABLED=false"
    };
    let bridge_status = if !mcp_installed {
        Status::Inactive
    } else if connected {
        Status::Active
    } else {
        Status::Degraded
    };
    let bridge_truth = if connected {
        Truth::HealthChecked
    } else if mcp_installed {
        Truth::Wired
    } else {
        Truth::DeclaredOnly
    };
    let load_failure = if mcp_installed {
        None
    } else {
        options.strada_mcp_load_failure.as_ref()
    };
    let absence = load_failure.map(|f| {
        format!(
            "Strada.MCP {} (see Strada.MCP Runtime)",
            if f.refused {
                "was refused at load"
            } else {
                "failed to load"
            }
        )
    });
    let unlock = |what: &str| match &absence {
        Some(absence) => format!("{absence}; it is what unlocks {what}."),
        None => format!("Install Strada.MCP to unlock {what}."),
    };
    let bridge_detail = if !mcp_installed {
        match &absence {
            Some(absence) => format!("{absence}, so live Unity bridge features are unavailable."),
            None => "Strada.MCP is not installed, so live Unity bridge features are unavailable."
                .to_owned(),
        }
    } else {
        match mcp {
            Some(m) if m.bridge_connected => {
                let to = non_empty(m.active_editor_project_name.as_deref())
                    .map(|n| format!(" to {n}"))
                    .unwrap_or_default();
                let port = m
                    .active_editor_port
                    .filter(|p| *p != 0.0 && !p.is_nan())
                    .map(|p| format!(" on port {}", number::number_to_string(p)))
                    .unwrap_or_default();
                let via = non_empty(m.editor_selection_source.as_deref())
                    .map(|s| format!(" via {s}"))
                    .unwrap_or_default();
                format!(
                    "Unity bridge is connected ({}){to}{port}{via}.",
                    m.bridge_state
                )
            }
            _ => mcp
                .and_then(|m| m.bridge_unavailable_reason.clone())
                .unwrap_or_else(|| {
                    "Strada.MCP is installed, but the Unity bridge is not connected.".to_owned()
                }),
        }
    };
    // The surfaces on top of the bridge follow it.
    let (surface_status, surface_truth) = (bridge_status, bridge_truth);
    let surface =
        |id: &str, name: &str, live: &str, offline: &str, unlocks: &str, default_surface: bool| {
            capability(
                id,
                name,
                "Unity",
                Tier::Beta,
                surface_status,
                surface_truth,
                if !mcp_installed {
                    unlock(unlocks)
                } else if connected {
                    live.to_owned()
                } else {
                    offline.to_owned()
                },
                default_surface,
            )
        };

    let runtime_detail = if mcp_installed {
        let count = |n: Option<f64>| number::number_to_string(n.unwrap_or(0.0));
        let editors = mcp
            .and_then(|m| m.editor_discovery_count)
            .map(|n| {
                format!(
                    " across {} discovered Unity editor instance(s)",
                    number::number_to_string(n)
                )
            })
            .unwrap_or_default();
        let mut detail = format!(
            "Strada.MCP is installed with {} tools, {} resources, and {} prompts{editors}.",
            count(mcp.and_then(|m| m.tool_count)),
            count(mcp.and_then(|m| m.resource_count)),
            count(mcp.and_then(|m| m.prompt_count)),
        );
        if let Some((m, refused)) = mcp.and_then(|m| Some((m, m.refused_copy.as_ref()?))) {
            detail.push_str(&format!(
                " Loaded from {} ({}); the copy inside the project at {} was refused: {}",
                m.source_path.as_deref().unwrap_or("null"),
                m.install_source.as_deref().unwrap_or("unrecorded source"),
                refused.path,
                refused.reason
            ));
        }
        detail
    } else {
        match load_failure {
            Some(f) if f.refused => format!(
                "Strada.MCP was found but REFUSED, not missing: {} None of its Unity tools are registered.",
                f.detail
            ),
            Some(f) => format!(
                "Strada.MCP was found but failed to load: {}. None of its Unity tools are registered.",
                f.detail
            ),
            None => {
                "Install Strada.MCP to expose the Unity runtime surface inside Brain.".to_owned()
            }
        }
    };

    let vault = options.vault_retrieval;
    let vault_pending = vault.is_some_and(|v| v.pending == Some(true));
    let vault_detail = match vault {
        None => "Vault retrieval mode was not measured on this path.".to_owned(),
        // The registry fills after this snapshot, so "0 vaults" would be untrue.
        Some(_) if vault_pending => "Vault registration had not settled when this report was taken — the boot log line '[vault] retrieval mode' names the mode.".to_owned(),
        Some(v) if v.registered == 0.0 => {
            "No vault is registered, so nothing is retrieved from one.".to_owned()
        }
        Some(v) if v.semantic => format!(
            "Semantic: {} vault(s) answer from vectors fused with FTS/BM25, wikilinks and the symbol graph.",
            number::number_to_string(v.registered)
        ),
        Some(v) => format!(
            "Lexical only: {} vault(s) answer from FTS/BM25, wikilinks and the symbol graph — no vectors are queried, whatever embedding provider is configured.",
            number::number_to_string(v.registered)
        ),
    };

    let active_if = |on: bool| if on { Status::Active } else { Status::Inactive };
    let wired_if = |on: bool| {
        if on {
            Truth::Wired
        } else {
            Truth::DeclaredOnly
        }
    };
    let either = |on: bool, yes: &str, no: &str| if on { yes } else { no }.to_owned();
    let provider_truth = if options.provider_healthy == Some(true) {
        Truth::HealthChecked
    } else {
        Truth::Wired
    };

    vec![
        capability(
            "strada-mcp-runtime",
            "Strada.MCP Runtime",
            "Unity",
            Tier::Beta,
            if mcp_installed {
                Status::Active
            } else if load_failure.is_some() {
                Status::Degraded
            } else {
                Status::Inactive
            },
            wired_if(mcp_installed || load_failure.is_some()),
            runtime_detail,
            true,
        ),
        modules_capability(options.strada_deps),
        capability(
            "unity-bridge",
            "Unity Bridge",
            "Unity",
            Tier::Beta,
            bridge_status,
            bridge_truth,
            bridge_detail,
            true,
        ),
        surface(
            "unity-console",
            "Unity Console",
            "Live Unity console reads and error analysis are available.",
            "Live bridge console access is unavailable until the bridge connects; static console snapshot and analysis can still fall back to local project diagnostics.",
            "live Unity console reads and analysis",
            true,
        ),
        surface(
            "unity-build",
            "Unity Build Pipeline",
            "Multi-platform Unity build execution is available through the live bridge.",
            "Unity build pipeline tools are installed but unavailable until the live bridge connects.",
            "Unity build execution",
            false,
        ),
        surface(
            "unity-package-manager",
            "Unity Package Manager",
            "Unity Package Manager operations are available through the live bridge.",
            "Unity Package Manager tools are installed but unavailable until the live bridge connects.",
            "Unity package management",
            false,
        ),
        surface(
            "unity-project-settings",
            "Unity Project Settings",
            "Typed Unity project and player/build/quality settings access is available.",
            "File-based project settings reads remain available; typed player, build, and quality settings tools require a live bridge.",
            "live Unity settings control",
            false,
        ),
        surface(
            "unity-editor-preferences",
            "Unity Editor Preferences",
            "Unity EditorPrefs/Preferences access is available.",
            "Unity editor preference tools are installed but unavailable until the live bridge connects.",
            "Unity editor preferences control",
            false,
        ),
        capability(
            "web-surface",
            "Web Surface",
            "Golden Path",
            Tier::Production,
            active_if(config.dashboard.enabled),
            wired_if(config.dashboard.enabled),
            either(
                config.dashboard.enabled,
                "Local web chat and dashboard are enabled for the default recovery path.",
                "Web surface is disabled in config.",
            ),
            true,
        ),
        capability(
            "cli-surface",
            "CLI Surface",
            "Golden Path",
            Tier::Production,
            Status::Active,
            Truth::Wired,
            "Interactive CLI remains available as the fallback protected surface.",
            true,
        ),
        capability(
            "strada-coding-loop",
            "Strada Coding Loop",
            "Golden Path",
            Tier::Production,
            Status::Active,
            provider_truth,
            "Core orchestration, tool execution, and Strada-aware coding flow are online.",
            true,
        ),
        capability(
            "response-workers",
            "Response Workers",
            "Providers",
            Tier::Production,
            if options.provider_healthy == Some(false) {
                Status::Degraded
            } else {
                Status::Active
            },
            provider_truth,
            either(
                options.provider_healthy == Some(false),
                "Primary provider chain booted, but the runtime health check failed.",
                "Primary provider chain is configured for the current runtime.",
            ),
            true,
        ),
        capability(
            "rag-search",
            "RAG Search",
            "Knowledge",
            Tier::Beta,
            rag_status,
            rag_truth,
            if !config.rag.enabled {
                "Semantic retrieval is disabled in the current config.".to_owned()
            } else if degraded_embedding {
                embedding.and_then(|e| e.notice.clone()).unwrap_or_else(|| {
                    "RAG is configured but the embedding path degraded.".to_owned()
                })
            } else {
                "Semantic retrieval is available for the coding loop.".to_owned()
            },
            false,
        ),
        capability(
            "codebase-vault",
            "Codebase Vault Retrieval",
            "Knowledge",
            Tier::Beta,
            // A lexical vault is active: only an unmeasured or empty one is not.
            active_if(vault.is_some_and(|v| v.registered != 0.0)),
            if vault.is_none() || vault_pending {
                Truth::DeclaredOnly
            } else {
                Truth::HealthChecked
            },
            vault_detail,
            false,
        ),
        capability(
            "daemon-automation",
            "Daemon Automation",
            "Operations",
            Tier::Beta,
            active_if(options.daemon_mode),
            Truth::Wired,
            either(
                options.daemon_mode,
                "Daemon mode is active in this runtime.",
                "Daemon automation is available but remains opt-in during recovery.",
            ),
            false,
        ),
        capability(
            "extended-channels",
            "Extended Channels",
            "Channels",
            Tier::Beta,
            active_if(extended_channels),
            Truth::Wired,
            either(
                extended_channels,
                "At least one non-default channel is configured.",
                "Non-default channels remain outside the protected recovery surface.",
            ),
            false,
        ),
        // The goal-DAG planner. Beta, not production: a supervisor disabled in config is a
        // choice; a degraded one turns the boot summary into a warning that names it.
        capability(
            "supervisor",
            "Supervisor Brain (goal DAG planning)",
            "Execution",
            Tier::Beta,
            if !supervisor_enabled {
                Status::Inactive
            } else if options.supervisor_wired == Some(SupervisorWired::No) {
                Status::Degraded
            } else {
                Status::Active
            },
            wired_if(options.supervisor_wired.is_some()),
            if !supervisor_enabled {
                "Disabled in current config (STRADA_SUPERVISOR_ENABLED=false)."
            } else {
                match options.supervisor_wired {
                    Some(SupervisorWired::No) => {
                        "Enabled but NOT constructed this boot — see the startup notices. Complex tasks and campaign milestones run as a single direct worker: no goal DAG, no wave dispatch, no cross-provider node verification."
                    }
                    Some(SupervisorWired::NotMeasured) => {
                        "Enabled in current config. This check reads static config and does not boot, so construction was NOT verified here — the boot report is what measures it."
                    }
                    None => {
                        "Enabled in current config; construction was not reported to this snapshot."
                    }
                    Some(SupervisorWired::Yes) => {
                        "Supervisor Brain constructed; goal decomposition and wave dispatch are online."
                    }
                }
            },
            false,
        ),
        capability(
            "multi-agent",
            "Multi-Agent Orchestration",
            "Execution",
            Tier::Experimental,
            active_if(multi_agent_enabled),
            Truth::Wired,
            if multi_agent_not_built {
                format!(
                    "Enabled in config but NOT built this boot ({not_built_reason}). Chats run on the single-agent path, without per-chat agents."
                )
            } else if multi_agent_enabled {
                either(
                    options.multi_agent_wired == Some(true),
                    "Multi-agent orchestration is built and routing chats in this runtime.",
                    "Multi-agent orchestration is enabled in current config.",
                )
            } else {
                "Disabled in current config (MULTI_AGENT_ENABLED=false). Multi-agent is outside the protected recovery surface.".to_owned()
            },
            false,
        ),
        capability(
            "delegation",
            "Sub-Agent Delegation",
            "Execution",
            Tier::Experimental,
            active_if(delegation_enabled),
            Truth::Wired,
            if delegation_not_built {
                format!(
                    "Enabled in config but NOT built this boot ({not_built_reason}). No delegate or swarm tools exist in this runtime."
                )
            } else if delegation_enabled {
                either(
                    options.delegation_wired == Some(true),
                    "Delegation is built; delegate and swarm tools are offered in this runtime.",
                    "Delegation is enabled in current config.",
                )
            } else if delegation_blocked {
                "Delegation is configured, but multi-agent orchestration is disabled, so it will not initialize in this runtime.".to_owned()
            } else {
                "Disabled in current config (TASK_DELEGATION_ENABLED=false). Delegation is outside the protected recovery surface.".to_owned()
            },
            false,
        ),
        capability(
            "deployment",
            "Deployment Automation",
            "Operations",
            Tier::Experimental,
            if !config.deployment.enabled {
                Status::Inactive
            } else if options.deployment_wired {
                Status::Active
            } else {
                Status::Degraded
            },
            wired_if(options.deployment_wired),
            if !config.deployment.enabled {
                "Deployment automation remains experimental and off by default."
            } else if options.deployment_wired {
                "Deployment automation is wired into the current runtime."
            } else {
                "Deployment is enabled in config but not fully wired into the protected runtime path."
            },
            false,
        ),
        capability(
            "alerting",
            "Alerting Stack",
            "Operations",
            Tier::Experimental,
            active_if(options.alerting_wired),
            wired_if(options.alerting_wired),
            either(
                options.alerting_wired,
                "Alerting is wired into this runtime.",
                "Alerting code exists but is not wired into bootstrap yet.",
            ),
            false,
        ),
        capability(
            "backup",
            "Backup Monitoring",
            "Operations",
            Tier::Experimental,
            active_if(options.backup_wired),
            wired_if(options.backup_wired),
            either(
                options.backup_wired,
                "Backup monitoring is wired into this runtime.",
                "Backup monitoring remains outside the default runtime wiring.",
            ),
            false,
        ),
        capability(
            "email-alerts",
            "Email Alert Delivery",
            "Operations",
            Tier::Experimental,
            active_if(nodemailer),
            wired_if(nodemailer),
            either(
                nodemailer,
                "Optional email delivery dependency is present.",
                "Email alert delivery remains experimental until the optional dependency is installed.",
            ),
            false,
        ),
        capability(
            "pentest-scripts",
            "Security Test Scripts",
            "Operations",
            Tier::Experimental,
            if pentest_ready {
                Status::Active
            } else {
                Status::Degraded
            },
            wired_if(pentest_ready),
            either(
                pentest_ready,
                "Package scripts resolve to repository-backed security smoke checks.",
                "Advertised security scripts are missing from the install root.",
            ),
            false,
        ),
        capability(
            "siem-export",
            "SIEM Export",
            "Operations",
            Tier::Experimental,
            Status::Inactive,
            Truth::DeclaredOnly,
            "SIEM export remains explicitly experimental until the audit sink is fully implemented.",
            false,
        ),
    ]
}

fn names<T>(items: &[&T], name: impl Fn(&T) -> &str) -> String {
    items
        .iter()
        .map(|item| name(item))
        .collect::<Vec<_>>()
        .join(", ")
}

fn stage(id: BootStageId, label: &str, degraded: bool, detail: String) -> BootStageReport {
    BootStageReport {
        id,
        label: label.to_owned(),
        status: if degraded {
            BootStageStatus::Degraded
        } else {
            BootStageStatus::Ready
        },
        detail,
        notices: None,
    }
}

fn operations_stage(capabilities: &[CapabilityDescriptor]) -> BootStageReport {
    let blocking: Vec<&CapabilityDescriptor> = capabilities
        .iter()
        .filter(|c| c.tier == Tier::Experimental && c.status == Status::Degraded)
        .collect();
    let detail = if blocking.is_empty() {
        "Default runtime operations are within the protected recovery surface.".to_owned()
    } else {
        format!(
            "Experimental operations still need truthfulness work: {}.",
            names(&blocking, |c| &c.name)
        )
    };
    stage(
        BootStageId::Ops,
        "Operations Surface",
        !blocking.is_empty(),
        detail,
    )
}

/// Written under the config root's `.strada/` when the supervisor gives up.
pub const SUPERVISOR_DEATH_MARKER: &str = "supervisor-dead.json";

/// Where the supervisor leaves the marker and the next boot looks for it.
pub fn supervisor_death_marker_path(config_root: &str) -> String {
    path::resolve(&[config_root, ".strada", SUPERVISOR_DEATH_MARKER], || {
        std::env::current_dir()
            .map(|d| d.to_string_lossy().into_owned())
            .unwrap_or_default()
    })
}

impl Surroundings {
    /// The marker's path under this install's config root.
    pub fn supervisor_death_marker_path(&self) -> String {
        supervisor_death_marker_path(&self.runtime_paths().config_root)
    }
}

/// Reads and removes the supervisor-death marker; the sentence for the boot report.
pub fn take_supervisor_death_marker(marker_path: &str) -> Option<String> {
    if !Path::new(marker_path).exists() {
        return None;
    }
    let raw = js::read_json(marker_path)?;
    crate::core::crash::point("unlink", marker_path);
    match fs::remove_file(marker_path) {
        Err(error) if error.kind() != std::io::ErrorKind::NotFound => return None,
        _ => {}
    }
    // `null.lastExit` throws, once the marker is gone.
    if matches!(raw, Value::Null) {
        return None;
    }
    let last = raw.get("lastExit");
    let signal = last.and_then(|l| l.get("signal"));
    let exit = match signal.filter(|s| js::truthy(Some(s))) {
        Some(signal) => format!("signal {}", js::text(signal).to_string_lossy()),
        None => format!(
            "exit code {}",
            js::present(last.and_then(|l| l.get("code")))
                .map_or_else(|| "unknown".to_owned(), |c| js::text(c).to_string_lossy())
        ),
    };
    let or = |key: &str, missing: &str| {
        js::present(raw.get(key))
            .map_or_else(|| missing.to_owned(), |v| js::text(v).to_string_lossy())
    };
    let restarts = match js::present(raw.get("restarts")) {
        None => "1".to_owned(),
        Some(Value::Number(n)) => number::number_to_string(n + 1.0),
        Some(Value::Bool(b)) => number::number_to_string(f64::from(u8::from(*b)) + 1.0),
        Some(other) => format!("{}1", js::text(other).to_string_lossy()),
    };
    let at = match raw {
        // Text and arrays have an `at` of their own.
        Value::String(_) | Value::Array(_) => "function at() { [native code] }".to_owned(),
        _ => or("at", "time unknown"),
    };
    Some(format!(
        "The supervisor gave up before this boot ({at}): the daemon exited {restarts} times (limit {}), last with {exit}. Whatever crashed it may still be there — read the log from that time before trusting this boot.",
        or("maxRestarts", "?")
    ))
}

pub fn collect_config_warnings(options: &CapabilitySnapshotOptions<'_>) -> Vec<String> {
    let config = options.config;
    let mut warnings = Vec::new();
    // The supervisor gave up before this boot: said once, here, and the marker is cleared.
    let marker = options.surroundings.supervisor_death_marker_path();
    if let Some(death) = take_supervisor_death_marker(&marker) {
        warnings.push(death);
    }

    if config.streaming_enabled && options.primary_provider_supports_streaming == Some(false) {
        warnings.push("Streaming enabled but primary provider may not support it — will fall back to non-streaming".to_owned());
    }

    if (config.rag.enabled || config.vault.enabled)
        && options
            .embedding_status
            .as_ref()
            .is_some_and(|e| e.using_hash_fallback)
    {
        let dependents: Vec<&str> = [
            config.rag.enabled.then_some("RAG"),
            config.vault.enabled.then_some("vault"),
        ]
        .into_iter()
        .flatten()
        .collect();
        warnings.push(format!(
            "{} enabled but no embedding provider available — using hash fallback embeddings (retrieval is non-semantic)",
            dependents.join(" + ")
        ));
    }

    // The vault answers lexically while an embedding provider is configured.
    if options
        .vault_retrieval
        .is_some_and(|v| v.pending != Some(true) && v.registered > 0.0 && !v.semantic)
    {
        warnings.push("Vault retrieval is LEXICAL ONLY (FTS/BM25 + wikilinks + symbol graph) — the vector store wired at boot is a non-semantic placeholder, so no embeddings are queried".to_owned());
    }

    if !config.memory.enabled {
        warnings.push(
            "Memory is disabled — conversations will not be persisted across sessions".to_owned(),
        );
    }
    warnings
}

pub fn build_boot_report(
    options: &CapabilitySnapshotOptions<'_>,
    startup_notices: Option<Vec<String>>,
) -> BootReport {
    let config = options.config;
    let capabilities = build_capability_snapshot(options);
    let provider_failed = options.provider_healthy == Some(false);
    let mut provider_detail = if provider_failed {
        "Provider chain booted but the runtime health probe failed."
    } else {
        "Primary provider chain booted successfully."
    }
    .to_owned();
    // Which call mode the engine runs in.
    if !config.streaming_enabled {
        provider_detail.push_str(" Provider streaming is off (STREAMING_ENABLED=false): model turns use non-streaming calls.");
    }
    let embedding = options.embedding_status.as_ref();
    let degraded_embedding = embedding.is_some_and(|e| e.state == EmbeddingState::Degraded);
    let knowledge_detail = if !config.rag.enabled {
        "Semantic retrieval is disabled; memory remains available.".to_owned()
    } else if degraded_embedding {
        embedding.and_then(|e| e.notice.clone()).unwrap_or_else(|| {
            "Embeddings degraded; semantic retrieval is not fully available.".to_owned()
        })
    } else {
        "Memory and semantic retrieval initialized for the current runtime.".to_owned()
    };
    // A hub is only as protected as its most exposed member.
    let members = parse_channel_spec(Some(&options.channel_type));
    let protected = !members.is_empty()
        && members
            .iter()
            .all(|m| matches!(m, SupportedChannelType::Web | SupportedChannelType::Cli));
    let surface = if protected { "protected" } else { "extended" };
    let channel_failed = options.channel_healthy == Some(false);
    let channel_detail = if channel_failed {
        format!(
            "Current channel '{}' started but did not report healthy.",
            options.channel_type
        )
    } else {
        format!(
            "Current channel '{}' is online on the {surface} runtime surface.",
            options.channel_type
        )
    };

    let generated_at = date::to_iso_string(date_now()).unwrap_or_default();
    let stages = vec![
        stage(
            BootStageId::Runtime,
            "Runtime",
            false,
            "Bootstrap completed and Strada accepted work on the current runtime.".to_owned(),
        ),
        stage(
            BootStageId::Providers,
            "Response Workers",
            provider_failed,
            provider_detail,
        ),
        stage(
            BootStageId::Knowledge,
            "Memory / RAG",
            degraded_embedding,
            knowledge_detail,
        ),
        stage(
            BootStageId::Channel,
            "User Surface",
            channel_failed,
            channel_detail,
        ),
        operations_stage(&capabilities),
    ];
    let mut notices: Vec<String> = Vec::new();
    for notice in startup_notices
        .unwrap_or_default()
        .into_iter()
        .chain(collect_config_warnings(options))
    {
        if !notice.is_empty() && !notices.contains(&notice) {
            notices.push(notice);
        }
    }
    BootReport {
        generated_at,
        channel_type: options.channel_type.clone(),
        stages,
        capabilities,
        golden_path: GoldenPath {
            channels: vec!["web".to_owned(), "cli".to_owned()],
            recommended_preset: "balanced",
            protected_workflows: vec![
                "Strada-aware coding loop".to_owned(),
                "Provider preflight and startup diagnostics".to_owned(),
                "Fresh setup to first chat handoff".to_owned(),
            ],
        },
        startup_notices: notices,
    }
}

pub fn summarize_boot_report(report: &BootReport) -> String {
    let stages: Vec<&BootStageReport> = report
        .stages
        .iter()
        .filter(|s| s.status != BootStageStatus::Ready)
        .collect();
    let capabilities: Vec<&CapabilityDescriptor> = report
        .capabilities
        .iter()
        .filter(|c| c.status == Status::Degraded)
        .collect();
    if stages.is_empty() && capabilities.is_empty() {
        return "Boot report clean: protected surfaces are active and no capability truth gaps are currently degrading runtime behavior.".to_owned();
    }
    let mut parts = Vec::new();
    if !stages.is_empty() {
        parts.push(format!("degraded stages: {}", names(&stages, |s| &s.label)));
    }
    if !capabilities.is_empty() {
        parts.push(format!(
            "degraded capabilities: {}",
            names(&capabilities, |c| &c.name)
        ));
    }
    format!("Boot report warnings: {}.", parts.join("; "))
}

pub fn summarize_capability_health(
    capabilities: &[CapabilityDescriptor],
) -> CapabilityHealthSummary {
    let blocking: Vec<&CapabilityDescriptor> = capabilities
        .iter()
        .filter(|c| {
            c.tier == Tier::Production
                && (c.status != Status::Active || c.truth == Truth::DeclaredOnly)
        })
        .collect();
    if !blocking.is_empty() {
        return CapabilityHealthSummary {
            status: HealthStatus::Fail,
            detail: format!(
                "Protected runtime capabilities are not fully trustworthy: {}.",
                names(&blocking, |c| &c.name)
            ),
            fix: Some("Restore the protected web/CLI coding loop to active, wired status before expanding platform breadth.".to_owned()),
        };
    }
    let warnings: Vec<&CapabilityDescriptor> = capabilities
        .iter()
        .filter(|c| {
            c.status == Status::Degraded
                || (c.status != Status::Inactive
                    && c.tier == Tier::Beta
                    && c.truth == Truth::DeclaredOnly)
        })
        .collect();
    if !warnings.is_empty() {
        return CapabilityHealthSummary {
            status: HealthStatus::Warn,
            detail: format!(
                "Some non-core capabilities still need truthfulness work: {}.",
                names(&warnings, |c| &c.name)
            ),
            fix: Some("Either wire these features into the runtime and CI path, or keep them explicitly experimental and off by default.".to_owned()),
        };
    }
    CapabilityHealthSummary {
        status: HealthStatus::Pass,
        detail: "Capability tiers are internally consistent: protected surfaces are active and opt-in surfaces remain clearly scoped.".to_owned(),
        fix: None,
    }
}
