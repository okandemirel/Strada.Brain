//! Agents, delegation, deployment and the supervisor.

use std::sync::LazyLock;

use sb_contracts::config::subsystem_config_types::{
    AgentConfig, ComplexityThreshold, DelegationConfig, DelegationTypeConfig, DelegationVerbosity,
    DeploymentConfig, DeploymentUrgency, ModelTier, SupervisorConfig, VerificationMode,
};
use sb_js::JsString;
use sb_js::json::{self, Value};
use sb_js::zod::{self, Schema};

use super::Fields;
use crate::config::config::loader::ConfigError;

pub(super) fn agent(f: &Fields) -> AgentConfig {
    AgentConfig {
        enabled: f.flag("multiAgentEnabled"),
        default_budget_usd: f.num("agentDefaultBudgetUsd"),
        max_concurrent: f.num("agentMaxConcurrent"),
        idle_timeout_ms: f.num("agentIdleTimeoutMs"),
        max_memory_entries: f.num("agentMaxMemoryEntries"),
    }
}

/// The schema of the `DELEGATION_TYPES` variable.
fn types_schema() -> Schema {
    zod::array(zod::object([
        ("name", zod::string().regex("^[a-z][a-z0-9_]*$", "")),
        (
            "tier",
            zod::enumeration(["local", "cheap", "standard", "premium"]),
        ),
        ("timeoutMs", zod::number().int().min(5000).max(300_000)),
        ("maxIterations", zod::number().int().min(1).max(50)),
        ("systemPrompt", zod::string().optional()),
    ]))
}

fn delegation_types(raw: &str) -> Result<Vec<DelegationTypeConfig>, ConfigError> {
    static SCHEMA: LazyLock<Schema> = LazyLock::new(types_schema);
    let parsed = json::parse(raw)
        .map_err(|_| ConfigError::DelegationTypesJson(JsString::from(raw).slice(0, Some(100))))?;
    let list = SCHEMA
        .safe_parse(parsed)
        .map_err(|issues| ConfigError::DelegationTypesInvalid(issues.message()))?;
    let types = list.as_array().unwrap_or_default();
    Ok(types
        .iter()
        .map(|entry| {
            let text = |key: &str| {
                entry
                    .get(key)
                    .and_then(Value::as_str)
                    .map(JsString::to_string_lossy)
            };
            let number = |key: &str| {
                entry
                    .get(key)
                    .and_then(Value::as_number)
                    .unwrap_or_default()
            };
            DelegationTypeConfig {
                name: text("name").unwrap_or_default(),
                tier: text("tier")
                    .and_then(|tier| ModelTier::parse(&tier))
                    .unwrap_or(ModelTier::Standard),
                timeout_ms: number("timeoutMs"),
                max_iterations: number("maxIterations"),
                system_prompt: entry.get("systemPrompt").and_then(Value::as_str).cloned(),
            }
        })
        .collect())
}

pub(super) fn delegation(
    f: &Fields,
    explicit: Option<f64>,
    accounts: f64,
) -> Result<DelegationConfig, ConfigError> {
    Ok(DelegationConfig {
        enabled: f.flag("taskDelegationEnabled"),
        max_depth: f.num("agentMaxDelegationDepth"),
        // One concurrent delegation per account, floor 3; an explicit setting wins.
        max_concurrent_per_parent: explicit.unwrap_or_else(|| (accounts * 2.0).clamp(3.0, 10.0)),
        tiers: [
            (ModelTier::Local, "delegationTierLocal"),
            (ModelTier::Cheap, "delegationTierCheap"),
            (ModelTier::Standard, "delegationTierStandard"),
            (ModelTier::Premium, "delegationTierPremium"),
        ]
        .map(|(tier, key)| (tier, f.str(key)))
        .into(),
        // The default types are applied at run time.
        types: match f.opt("delegationTypes").filter(|raw| !raw.is_empty()) {
            Some(raw) => delegation_types(&raw)?,
            None => Vec::new(),
        },
        verbosity: f.pick(
            "delegationVerbosity",
            DelegationVerbosity::parse,
            DelegationVerbosity::Normal,
        ),
    })
}

pub(super) fn deployment(f: &Fields) -> DeploymentConfig {
    DeploymentConfig {
        enabled: f.flag("deployEnabled"),
        script_path: f.opt("deployScriptPath"),
        test_command: f.str("deployTestCommand"),
        target_branch: f.str("deployTargetBranch"),
        require_clean_git: f.flag("deployRequireCleanGit"),
        test_timeout_ms: f.num("deployTestTimeoutMs"),
        execution_timeout_ms: f.num("deployExecutionTimeoutMs"),
        cooldown_minutes: f.num("deployCooldownMinutes"),
        notification_urgency: f.pick(
            "deployNotificationUrgency",
            DeploymentUrgency::parse,
            DeploymentUrgency::Medium,
        ),
        post_script_path: f.opt("deployPostScriptPath"),
        rollback_script_path: f.opt("deployRollbackScriptPath"),
    }
}

pub(super) fn supervisor(f: &Fields, explicit: Option<f64>, accounts: f64) -> SupervisorConfig {
    SupervisorConfig {
        enabled: f.flag("stradaSupervisorEnabled"),
        complexity_threshold: f.pick(
            "stradaSupervisorComplexityThreshold",
            ComplexityThreshold::parse,
            ComplexityThreshold::Complex,
        ),
        // Parallelism follows capacity, 3 nodes per account with a floor of 4, but only where
        // the operator set nothing: a setting can lower it as well as raise it.
        max_parallel_nodes: explicit.unwrap_or_else(|| (accounts * 3.0).clamp(4.0, 16.0)),
        node_timeout_ms: f.num("stradaSupervisorNodeTimeoutMs"),
        verification_mode: f.pick(
            "stradaSupervisorVerificationMode",
            VerificationMode::parse,
            VerificationMode::CriticalOnly,
        ),
        verification_budget_pct: f.num("stradaSupervisorVerificationBudgetPct"),
        triage_provider: f.str("stradaSupervisorTriageProvider"),
        max_failure_budget: f.num("stradaSupervisorMaxFailureBudget"),
        diversity_cap: f.num("stradaSupervisorDiversityCap"),
    }
}
