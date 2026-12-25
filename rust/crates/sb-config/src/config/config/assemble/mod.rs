//! `validateConfig`: the schema, then the structured configuration, a module for each section.

mod agents;
mod channels;
mod daemon;
mod features;
mod integrations;
mod memory;
mod project;
mod providers;
mod services;

use sb_contracts::types::index::{ValidationError, ValidationResult};
use sb_js::JsString;
use sb_js::json::{Object, Value};

use super::capacity::{explicit_int, provider_account_count};
use super::loader::{ConfigError, Host, dotenv_check, process_host};
use crate::config::campaign_settings::campaign_config_from;
use crate::config::config_schema::config_schema;
use crate::config::config_types::Config;
use crate::config::model_selection_settings::model_config_from;
use crate::config::scope_gate_mode::parse_scope_gate_mode;

/// The fields of the record the schema returned. The schema has settled each field's type, so a
/// read that does not fit is a field the schema left unset.
pub(super) struct Fields(pub(super) Object);

impl Fields {
    pub(super) fn opt(&self, key: &str) -> Option<String> {
        self.0
            .get(key)
            .and_then(Value::as_str)
            .map(JsString::to_string_lossy)
    }

    pub(super) fn str(&self, key: &str) -> String {
        self.opt(key).unwrap_or_default()
    }

    pub(super) fn opt_num(&self, key: &str) -> Option<f64> {
        self.0.get(key).and_then(Value::as_number)
    }

    pub(super) fn num(&self, key: &str) -> f64 {
        self.opt_num(key).unwrap_or_default()
    }

    pub(super) fn flag(&self, key: &str) -> bool {
        self.0.get(key).and_then(Value::as_bool).unwrap_or_default()
    }

    pub(super) fn opt_strings(&self, key: &str) -> Option<Vec<String>> {
        let list = self.0.get(key)?.as_array()?;
        Some(
            list.iter()
                .filter_map(Value::as_str)
                .map(JsString::to_string_lossy)
                .collect(),
        )
    }

    pub(super) fn strings(&self, key: &str) -> Vec<String> {
        self.opt_strings(key).unwrap_or_default()
    }

    pub(super) fn opt_numbers(&self, key: &str) -> Option<Vec<f64>> {
        let list = self.0.get(key)?.as_array()?;
        Some(list.iter().filter_map(Value::as_number).collect())
    }

    /// One of an enumeration's values.
    pub(super) fn opt_pick<T>(&self, key: &str, parse: fn(&str) -> Option<T>) -> Option<T> {
        self.opt(key).and_then(|v| parse(&v))
    }

    pub(super) fn pick<T>(&self, key: &str, parse: fn(&str) -> Option<T>, unset: T) -> T {
        self.opt_pick(key, parse).unwrap_or(unset)
    }
}

/// `validateConfig(raw)` in this process.
pub fn validate_config(raw: &Value) -> Result<ValidationResult<Config>, ConfigError> {
    dotenv_check()?;
    validate_config_with(raw, &process_host())
}

fn invalid(path: &str, message: &str, code: &str) -> ValidationError {
    ValidationError {
        path: path.to_owned(),
        message: message.to_owned(),
        code: code.to_owned(),
    }
}

/// `validateConfig(raw)`. An unreadable `DELEGATION_TYPES` is an error of its own, as the
/// original throws it.
pub fn validate_config_with(
    raw: &Value,
    host: &Host,
) -> Result<ValidationResult<Config>, ConfigError> {
    let parsed = match config_schema().safe_parse(raw.clone()) {
        Ok(parsed) => parsed,
        Err(issues) => {
            let errors = (0..issues.issues().len())
                .map(|at| ValidationError {
                    path: issues.path_of(at).to_string_lossy(),
                    message: issues
                        .message_of(at)
                        .map(JsString::to_string_lossy)
                        .unwrap_or_default(),
                    code: issues.code_of(at),
                })
                .collect();
            return Ok(ValidationResult::Invalid { errors });
        }
    };
    let f = Fields(parsed.as_object().cloned().unwrap_or_default());
    let accounts = provider_account_count(&f);
    let parallel_nodes = explicit_int(raw, "stradaSupervisorMaxParallelNodes");
    let delegations = explicit_int(raw, "agentMaxConcurrentDelegations");
    // An unreadable gate mode boots with the gate off and says which setting it ignored.
    let gate = parse_scope_gate_mode(f.opt("campaignScopeGate").as_deref());
    if let Some(warning) = &gate.warning {
        host.warn(warning);
    }

    let (model_intelligence, model_selection) = model_config_from(&f.0);
    let daemon = daemon::daemon(&f);
    let delegation = agents::delegation(&f, delegations, accounts)?;
    let replan = f.num("loopHardCapReplan");
    let config = Config {
        anthropic_api_key: f.opt("anthropicApiKey"),
        anthropic_auth_mode: providers::anthropic_auth_mode(&f),
        anthropic_auth_token: f.opt("anthropicAuthToken"),
        openai_api_key: f.opt("openaiApiKey"),
        openai_auth_mode: providers::openai_auth_mode(&f),
        openai_chatgpt_auth_file: f.opt("openaiChatgptAuthFile"),
        openai_subscription_access_token: f.opt("openaiSubscriptionAccessToken"),
        openai_subscription_account_id: f.opt("openaiSubscriptionAccountId"),
        deepseek_api_key: f.opt("deepseekApiKey"),
        qwen_api_key: f.opt("qwenApiKey"),
        kimi_api_key: f.opt("kimiApiKey"),
        minimax_api_key: f.opt("minimaxApiKey"),
        groq_api_key: f.opt("groqApiKey"),
        mistral_api_key: f.opt("mistralApiKey"),
        together_api_key: f.opt("togetherApiKey"),
        fireworks_api_key: f.opt("fireworksApiKey"),
        gemini_api_key: f.opt("geminiApiKey"),
        opencode_api_key: f.opt("opencodeApiKey"),
        opencode2_api_key: f.opt("opencode2ApiKey"),
        opencode3_api_key: f.opt("opencode3ApiKey"),
        opencode_base_url: f.opt("opencodeBaseUrl"),
        opencode_default_model: f.opt("opencodeDefaultModel"),
        opencode2_base_url: f.opt("opencode2BaseUrl"),
        opencode2_default_model: f.opt("opencode2DefaultModel"),
        opencode3_base_url: f.opt("opencode3BaseUrl"),
        opencode3_default_model: f.opt("opencode3DefaultModel"),
        openrouter_api_key: f.opt("openrouterApiKey"),
        ollama_base_url: f.opt("ollamaBaseUrl"),
        provider_chain: f.opt("providerChain"),
        provider_models: None,
        provider_base_urls: None,

        telegram: channels::telegram(&f),
        discord: channels::discord(&f),
        slack: channels::slack(&f),
        teams: channels::teams(&f),

        security: project::security(&f),
        tasks: project::tasks(&f),
        interaction: project::interaction(&f),

        unity_project_path: f.str("unityProjectPath"),
        strada: project::strada(&f),

        dashboard: services::dashboard(&f),
        websocket_dashboard: services::websocket_dashboard(&f),
        prometheus: services::prometheus(&f),
        model_intelligence,
        model_selection,

        memory: memory::memory(&f),
        rag: memory::rag(&f),

        streaming_enabled: f.flag("streamingEnabled"),
        shell_enabled: f.flag("shellEnabled"),
        llm_stream_initial_timeout_ms: f.num("llmStreamInitialTimeoutMs"),
        llm_stream_stall_timeout_ms: f.num("llmStreamStallTimeoutMs"),
        llm_provider_first_response_timeout_ms: f.num("llmProviderFirstResponseTimeoutMs"),

        rate_limit: features::rate_limit(&f),
        web: features::web(&f),
        bind_host: f.str("bindHost"),
        log_level: providers::log_level(&f),
        log_file: f.str("logFile"),
        plugin_dirs: f.strings("pluginDirs"),
        bayesian: features::bayesian(&f),
        learning_pipeline_v2: features::learning_pipeline(&f),
        goal_max_depth: f.num("goalMaxDepth"),
        provider_max_concurrent_requests: f.num("providerMaxConcurrentRequests"),
        retired_settings: None,
        tool_chain: features::tool_chain(&f),
        cross_session: features::cross_session(&f),
        agent_name: f.str("agentName"),
        language: providers::language(&f),

        re_retrieval: memory::re_retrieval(&f),
        notification: daemon::notification(&f),
        quiet_hours: daemon::quiet_hours(&f, host),
        digest: daemon::digest(&f, host),
        daemon,
        agent: agents::agent(&f),
        delegation,
        deployment: agents::deployment(&f),
        autonomous_default_enabled: f.flag("autonomousDefaultEnabled"),
        autonomous_default_hours: f.num("autonomousDefaultHours"),
        provider_chain_strict: f.flag("providerChainStrict"),
        conformance_enabled: f.flag("conformanceEnabled"),
        conformance_framework_paths_only: f.flag("conformanceFrameworkPathsOnly"),
        loop_fingerprint_threshold: f.num("loopFingerprintThreshold"),
        loop_fingerprint_window: f.num("loopFingerprintWindow"),
        loop_density_threshold: f.num("loopDensityThreshold"),
        loop_density_window: f.num("loopDensityWindow"),
        loop_max_recovery_episodes: f.num("loopMaxRecoveryEpisodes"),
        loop_stale_analysis_threshold: f.num("loopStaleAnalysisThreshold"),
        loop_hard_cap_replan: replan,
        loop_hard_cap_block: f.num("loopHardCapBlock").max(replan + 1.0),
        progress_assessment_enabled: f.flag("progressAssessmentEnabled"),
        daemon_full_autonomy: f.flag("daemonFullAutonomy"),
        routing: features::routing(&f),
        consensus: features::consensus(&f),
        auto_update: features::auto_update(&f),
        supervisor: agents::supervisor(&f, parallel_nodes, accounts),
        budget: features::budget(&f),

        vault: integrations::vault(&f),
        mcp_servers: integrations::mcp_servers(&f),
        obsidian: integrations::obsidian(&f),

        campaign: campaign_config_from(&f.0, gate.mode),
    };

    // The two dashboards cannot share a port.
    if config.dashboard.enabled
        && config.websocket_dashboard.enabled
        && config.dashboard.port == config.websocket_dashboard.port
    {
        return Ok(ValidationResult::Invalid {
            errors: vec![invalid(
                "websocketDashboardPort",
                "dashboardPort and websocketDashboardPort must be different when both are enabled",
                "custom",
            )],
        });
    }

    Ok(ValidationResult::Valid { value: config })
}
