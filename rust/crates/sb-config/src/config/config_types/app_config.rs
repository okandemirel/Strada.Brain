//! `Config`: the complete application configuration.

use sb_contracts::config::subsystem_config_types::{
    AgentConfig, BayesianConfig, CrossSessionConfig, DaemonConfig, DelegationConfig,
    DeploymentConfig, DigestConfig, NotificationConfig, QuietHoursConfig, SupervisorConfig,
    ToolChainConfig,
};

use super::types::channels::{DiscordConfig, SlackConfig, TeamsConfig, TelegramConfig};
use super::types::integrations::{McpServerConfigEntry, ObsidianConfig, VaultConfig};
use super::types::limits::{BudgetConfig, RateLimitConfig};
use super::types::memory::{MemoryConfig, RagConfig, ReRetrievalConfig};
use super::types::providers::{AnthropicAuthMode, Language, LogLevel, OpenAiAuthMode};
use super::types::security::SecurityConfig;
use super::types::services::{
    DashboardConfig, ModelIntelligenceConfig, PrometheusConfig, WebSocketDashboardConfig,
};
use super::types::strada::StradaDependencyConfig;
use super::types::tasks::{InteractionConfig, TaskConfig};
use crate::config::campaign_settings::CampaignConfig;
use crate::config::model_selection_settings::ModelSelectionConfig;

#[derive(Clone, Debug, PartialEq)]
pub struct WebConfig {
    pub port: f64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct LearningPipelineV2Config {
    pub confidence_weights: Vec<f64>,
    pub max_instincts: f64,
    pub detection_window_size: f64,
    pub periodic_extraction_interval: f64,
}

config_str_enum!(
    RoutingPreset {
        Budget = "budget",
        Balanced = "balanced",
        Performance = "performance",
    }
);

#[derive(Clone, Debug, PartialEq)]
pub struct RoutingConfig {
    pub preset: RoutingPreset,
    pub phase_switching: bool,
}

config_str_enum!(
    ConsensusMode {
        Auto = "auto",
        CriticalOnly = "critical-only",
        Always = "always",
        Disabled = "disabled",
    }
);

#[derive(Clone, Debug, PartialEq)]
pub struct ConsensusConfig {
    pub mode: ConsensusMode,
    pub threshold: f64,
    pub max_providers: f64,
}

config_str_enum!(
    UpdateChannel {
        Stable = "stable",
        Latest = "latest",
    }
);

#[derive(Clone, Debug, PartialEq)]
pub struct AutoUpdateConfig {
    pub enabled: bool,
    pub interval_hours: f64,
    pub idle_timeout_min: f64,
    /// Minutes each post-pull install or build step may take.
    pub build_timeout_min: Option<f64>,
    pub channel: UpdateChannel,
    pub notify: bool,
    pub auto_restart: bool,
}

/// The complete application configuration.
#[derive(Clone, Debug, PartialEq)]
pub struct Config {
    // AI providers
    pub anthropic_api_key: Option<String>,
    pub anthropic_auth_mode: Option<AnthropicAuthMode>,
    pub anthropic_auth_token: Option<String>,
    pub openai_api_key: Option<String>,
    pub openai_auth_mode: OpenAiAuthMode,
    pub openai_chatgpt_auth_file: Option<String>,
    pub openai_subscription_access_token: Option<String>,
    pub openai_subscription_account_id: Option<String>,
    pub deepseek_api_key: Option<String>,
    pub qwen_api_key: Option<String>,
    pub kimi_api_key: Option<String>,
    pub minimax_api_key: Option<String>,
    pub groq_api_key: Option<String>,
    pub mistral_api_key: Option<String>,
    pub together_api_key: Option<String>,
    pub fireworks_api_key: Option<String>,
    pub gemini_api_key: Option<String>,
    pub opencode_api_key: Option<String>,
    pub opencode2_api_key: Option<String>,
    pub opencode3_api_key: Option<String>,
    pub opencode_base_url: Option<String>,
    pub opencode_default_model: Option<String>,
    /// Sibling seats may point at a different endpoint and model; unset inherits opencode's.
    pub opencode2_base_url: Option<String>,
    pub opencode2_default_model: Option<String>,
    pub opencode3_base_url: Option<String>,
    pub opencode3_default_model: Option<String>,
    pub openrouter_api_key: Option<String>,
    pub ollama_base_url: Option<String>,
    /// Comma-separated provider names for the fallback chain.
    pub provider_chain: Option<String>,
    /// Per-provider model overrides (`{PROVIDER}_MODEL`), in the order they were set.
    pub provider_models: Option<Vec<(String, String)>>,
    /// Per-provider base-URL overrides, keyed by canonical provider name.
    pub provider_base_urls: Option<Vec<(String, String)>>,

    // Channels
    pub telegram: TelegramConfig,
    pub discord: DiscordConfig,
    pub slack: SlackConfig,
    pub teams: TeamsConfig,

    pub security: SecurityConfig,
    pub tasks: TaskConfig,
    pub interaction: InteractionConfig,

    // Project
    pub unity_project_path: String,
    pub strada: StradaDependencyConfig,

    pub dashboard: DashboardConfig,
    pub websocket_dashboard: WebSocketDashboardConfig,
    pub prometheus: PrometheusConfig,
    pub model_intelligence: ModelIntelligenceConfig,
    pub model_selection: ModelSelectionConfig,

    pub memory: MemoryConfig,
    pub rag: RagConfig,

    // Features
    pub streaming_enabled: bool,
    pub shell_enabled: bool,
    pub llm_stream_initial_timeout_ms: f64,
    pub llm_stream_stall_timeout_ms: f64,
    /// Per-attempt first-response timeout of the provider fallback chain.
    pub llm_provider_first_response_timeout_ms: f64,

    pub rate_limit: RateLimitConfig,
    pub web: WebConfig,
    /// Address every HTTP listener binds to; loopback unless `BIND_HOST` says otherwise.
    pub bind_host: String,
    pub log_level: LogLevel,
    pub log_file: String,
    pub plugin_dirs: Vec<String>,
    pub bayesian: BayesianConfig,
    pub learning_pipeline_v2: LearningPipelineV2Config,
    pub goal_max_depth: f64,
    /// Most HTTP calls in flight at once per provider.
    pub provider_max_concurrent_requests: f64,
    /// Retired settings the environment still sets; the boot names each one.
    pub retired_settings: Option<Vec<String>>,
    pub tool_chain: ToolChainConfig,
    pub cross_session: CrossSessionConfig,
    pub agent_name: String,
    pub language: Language,
    pub daemon: DaemonConfig,
    pub re_retrieval: ReRetrievalConfig,
    pub notification: NotificationConfig,
    pub quiet_hours: QuietHoursConfig,
    pub digest: DigestConfig,
    pub agent: AgentConfig,
    pub delegation: DelegationConfig,
    pub deployment: DeploymentConfig,
    pub autonomous_default_enabled: bool,
    /// Hours of autonomous mode when no duration is given.
    pub autonomous_default_hours: f64,
    pub provider_chain_strict: bool,
    pub conformance_enabled: bool,
    pub conformance_framework_paths_only: bool,
    pub loop_fingerprint_threshold: f64,
    pub loop_fingerprint_window: f64,
    pub loop_density_threshold: f64,
    pub loop_density_window: f64,
    pub loop_max_recovery_episodes: f64,
    pub loop_stale_analysis_threshold: f64,
    pub loop_hard_cap_replan: f64,
    pub loop_hard_cap_block: f64,
    pub progress_assessment_enabled: bool,
    pub daemon_full_autonomy: bool,
    pub routing: RoutingConfig,
    pub consensus: ConsensusConfig,
    pub auto_update: AutoUpdateConfig,
    pub supervisor: SupervisorConfig,
    pub budget: BudgetConfig,
    pub vault: VaultConfig,
    pub mcp_servers: Vec<McpServerConfigEntry>,
    pub obsidian: ObsidianConfig,
    pub campaign: CampaignConfig,
}
