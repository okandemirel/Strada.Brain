//! `config/subsystem-config-types.ts`: the shapes of the Config sections whose subsystems sit
//! above config. Types only.

use sb_js::JsString;

use crate::str_union::str_union;

str_union!(ModelTier {
    Local = "local",
    Cheap = "cheap",
    Standard = "standard",
    Premium = "premium",
});
str_union!(DelegationVerbosity {
    Quiet = "quiet",
    Normal = "normal",
    Verbose = "verbose",
});

#[derive(Clone, Debug, PartialEq)]
pub struct AgentConfig {
    pub enabled: bool,
    pub default_budget_usd: f64,
    pub max_concurrent: f64,
    pub idle_timeout_ms: f64,
    pub max_memory_entries: f64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct DelegationTypeConfig {
    pub name: String,
    pub tier: ModelTier,
    pub timeout_ms: f64,
    pub max_iterations: f64,
    /// A JSON escape can leave half of a surrogate pair in it.
    pub system_prompt: Option<JsString>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct DelegationConfig {
    pub enabled: bool,
    pub max_depth: f64,
    pub max_concurrent_per_parent: f64,
    /// `Record<ModelTier, string>`, in the record's own order.
    pub tiers: Vec<(ModelTier, String)>,
    pub types: Vec<DelegationTypeConfig>,
    pub verbosity: DelegationVerbosity,
}

// ── Daemon ─────────────────────────────────────────────────────────────────

#[derive(Clone, Debug, PartialEq)]
pub struct DaemonHeartbeatConfig {
    pub interval_ms: f64,
    pub heartbeat_file: String,
    pub idle_pause: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct DaemonSecurityConfig {
    pub approval_timeout_min: f64,
    pub auto_approve_tools: Vec<String>,
}

str_union!(DaemonBudgetScope {
    Daemon = "daemon",
    System = "system",
});

#[derive(Clone, Debug, PartialEq)]
pub struct DaemonBudgetConfig {
    pub daily_budget_usd: Option<f64>,
    pub warn_pct: f64,
    /// Defaults to "system" when absent.
    pub limit_scope: Option<DaemonBudgetScope>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct DaemonBackoffConfig {
    pub base_cooldown_ms: f64,
    pub max_cooldown_ms: f64,
    pub failure_threshold: f64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct DaemonTriggersConfig {
    pub webhook_secret: Option<String>,
    pub webhook_rate_limit: String,
    pub dedup_window_ms: f64,
    pub default_debounce_ms: f64,
    pub checklist_morning_hour: f64,
    pub checklist_afternoon_hour: f64,
    pub checklist_evening_hour: f64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct DaemonConfig {
    pub heartbeat: DaemonHeartbeatConfig,
    pub security: DaemonSecurityConfig,
    pub budget: DaemonBudgetConfig,
    pub backoff: DaemonBackoffConfig,
    pub timezone: String,
    pub triggers: DaemonTriggersConfig,
    pub trigger_fire_retention_days: f64,
}

str_union!(UrgencyLevel {
    Silent = "silent",
    Low = "low",
    Medium = "medium",
    High = "high",
    Critical = "critical",
});

#[derive(Clone, Debug, PartialEq)]
pub struct NotificationConfig {
    pub min_level: UrgencyLevel,
    /// `Record<UrgencyLevel, string[]>`, in the record's own order.
    pub routing: Vec<(UrgencyLevel, Vec<String>)>,
    pub grouping_window_ms: f64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct QuietHoursConfig {
    pub enabled: bool,
    pub start_hour: f64,
    pub end_hour: f64,
    pub timezone: String,
    pub buffer_max: f64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct DigestConfig {
    pub enabled: bool,
    pub schedule: String,
    pub timezone: String,
    pub dashboard_history_depth: f64,
}

str_union!(DeploymentUrgency {
    Low = "low",
    Medium = "medium",
    High = "high",
    Critical = "critical",
});

#[derive(Clone, Debug, PartialEq)]
pub struct DeploymentConfig {
    pub enabled: bool,
    pub script_path: Option<String>,
    pub test_command: String,
    pub target_branch: String,
    pub require_clean_git: bool,
    pub test_timeout_ms: f64,
    pub execution_timeout_ms: f64,
    pub cooldown_minutes: f64,
    pub notification_urgency: DeploymentUrgency,
    pub post_script_path: Option<String>,
    pub rollback_script_path: Option<String>,
}

// ── Learning ───────────────────────────────────────────────────────────────

str_union!(ScopeFilterMode {
    ProjectOnly = "project-only",
    ProjectAndUniversal = "project+universal",
    All = "all",
});

#[derive(Clone, Debug, PartialEq)]
pub struct CrossSessionConfig {
    pub enabled: bool,
    pub max_age_days: f64,
    pub scope_filter: ScopeFilterMode,
    pub recency_boost: f64,
    pub scope_boost: f64,
    pub promotion_threshold: f64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct BayesianConfig {
    pub enabled: bool,
    pub deprecated_threshold: f64,
    pub active_threshold: f64,
    pub evolution_threshold: f64,
    pub auto_evolve_threshold: f64,
    pub max_initial: f64,
    pub cooling_period_days: f64,
    pub cooling_min_observations: f64,
    pub cooling_max_failures: f64,
    pub promotion_min_observations: f64,
    pub verdict_clean_success: f64,
    pub verdict_retry_success: f64,
    pub verdict_failure: f64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ChainResilienceConfig {
    pub rollback_enabled: bool,
    pub parallel_enabled: bool,
    pub max_parallel_branches: f64,
    pub compensation_timeout_ms: f64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ToolChainConfig {
    pub enabled: bool,
    pub min_occurrences: f64,
    pub success_rate_threshold: f64,
    pub max_active: f64,
    pub max_age_days: f64,
    pub llm_budget_per_cycle: f64,
    pub min_chain_length: f64,
    pub max_chain_length: f64,
    pub detection_interval_ms: f64,
    pub resilience: ChainResilienceConfig,
}

// ── Supervisor ─────────────────────────────────────────────────────────────

str_union!(VerificationMode {
    Always = "always",
    CriticalOnly = "critical-only",
    Sampling = "sampling",
    Disabled = "disabled",
});

#[derive(Clone, Debug, PartialEq)]
pub struct VerificationConfig {
    pub mode: VerificationMode,
    pub sampling_rate: f64,
    pub prefer_different_provider: bool,
    pub max_verification_cost: f64,
}

str_union!(ComplexityThreshold {
    Moderate = "moderate",
    Complex = "complex",
});

#[derive(Clone, Debug, PartialEq)]
pub struct SupervisorConfig {
    pub enabled: bool,
    pub complexity_threshold: ComplexityThreshold,
    pub max_parallel_nodes: f64,
    pub node_timeout_ms: f64,
    pub verification_mode: VerificationMode,
    pub verification_budget_pct: f64,
    pub triage_provider: String,
    pub max_failure_budget: f64,
    pub diversity_cap: f64,
}
