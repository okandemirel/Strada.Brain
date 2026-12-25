//! `src/config/config.test.ts`, and the one `preset-cli.test.ts` case that asks `loadConfig`.

// Helpers of a test file are test code, which may unwrap.
#![allow(clippy::unwrap_used)]

mod support;

use std::fs;
use std::os::unix::fs::symlink;
use std::rc::Rc;

use sb_config::config::config::{
    ConfigCache, get_cached_config, load_config, load_config_safe, reset_config_cache,
    validate_config,
};
use sb_config::config::config_types::defaults::{DEFAULT_INTERACTION_CONFIG, DEFAULT_TASK_CONFIG};
use sb_config::config::config_types::types::integrations::ObsidianConfig;
use sb_config::config::config_types::types::memory::{
    DecayLambdas, MemoryBackend, MemoryConfig, MemoryConsolidationConfig, MemoryDecayConfig,
    MemoryTierLimits, UnifiedMemoryConfig,
};
use sb_config::config::config_types::types::providers::{
    AnthropicAuthMode, EmbeddingProvider, LogLevel, OpenAiAuthMode,
};
use sb_config::config::config_types::types::tasks::{
    EscalationPolicy, InteractionConfig, InteractionMode, TaskConfig,
};
use sb_contracts::config::subsystem_config_types::{
    ChainResilienceConfig, DaemonBudgetScope, DelegationVerbosity, ModelTier, UrgencyLevel,
};
use sb_contracts::types::index::ValidationResult;
use sb_js::json::{Object, Value};
use support::{KEY, Project};

fn text(value: &str) -> Option<String> {
    Some(value.to_owned())
}

fn texts(values: &[&str]) -> Vec<String> {
    values.iter().map(|v| (*v).to_owned()).collect()
}

fn record(record: &Option<Vec<(String, String)>>, key: &str) -> Option<String> {
    record
        .as_ref()?
        .iter()
        .find(|(k, _)| k == key)
        .map(|(_, v)| v.clone())
}

fn tier(tiers: &[(ModelTier, String)], wanted: ModelTier) -> &str {
    &tiers.iter().find(|(t, _)| *t == wanted).unwrap().1
}

fn assert_refused(project: &Project, pairs: &[(&str, &str)], said: &str) {
    let message = project.refusal(pairs);
    assert!(message.contains(said), "{message}");
}

#[test]
fn loads_valid_configuration() {
    let p = Project::new();
    let config = p.load(&[]);
    assert_eq!(config.anthropic_api_key, text(KEY));
    assert_eq!(config.unity_project_path, p.path("project"));
    assert_eq!(
        config.strada.core_repo_url,
        "https://github.com/okandemirel/Strada.Core.git"
    );
    assert_eq!(
        config.strada.modules_repo_url,
        "https://github.com/okandemirel/Strada.Modules.git"
    );
    assert_eq!(config.strada.mcp_path, None);
    assert_eq!(config.security.system_auth.jwt_secret, None);
    assert!(!config.security.system_auth.require_mfa);
    assert_eq!(config.llm_stream_initial_timeout_ms, 600_000.0);
    assert_eq!(config.llm_stream_stall_timeout_ms, 300_000.0);
    assert_eq!(config.interaction, DEFAULT_INTERACTION_CONFIG);
    let medium = config
        .notification
        .routing
        .iter()
        .find(|(level, _)| *level == UrgencyLevel::Medium)
        .unwrap();
    assert_eq!(medium.1, texts(&["dashboard"]));
}

#[test]
fn throws_when_anthropic_api_key_is_missing() {
    let p = Project::new();
    let error = p
        .load_env(&p.without("ANTHROPIC_API_KEY", &[]))
        .unwrap_err();
    assert!(error.to_string().contains("Invalid configuration"));
}

#[test]
fn accepts_claude_subscription_auth_without_an_anthropic_api_key() {
    let p = Project::new();
    let env = p.without(
        "ANTHROPIC_API_KEY",
        &[
            ("ANTHROPIC_AUTH_MODE", "claude-subscription"),
            ("ANTHROPIC_AUTH_TOKEN", "claude-subscription-token-123456"),
        ],
    );
    let config = p.load_env(&env).unwrap();
    assert_eq!(config.anthropic_api_key, None);
    assert_eq!(
        config.anthropic_auth_mode,
        Some(AnthropicAuthMode::ClaudeSubscription)
    );
    assert_eq!(
        config.anthropic_auth_token,
        text("claude-subscription-token-123456")
    );
}

#[test]
fn rejects_a_stale_claude_auth_token_when_auth_mode_is_api_key() {
    let p = Project::new();
    let env = p.without(
        "ANTHROPIC_API_KEY",
        &[
            ("ANTHROPIC_AUTH_MODE", "api-key"),
            (
                "ANTHROPIC_AUTH_TOKEN",
                "stale-claude-subscription-token-123456",
            ),
        ],
    );
    let error = p.load_env(&env).unwrap_err();
    assert!(error.to_string().contains("Invalid configuration"));
}

#[test]
fn throws_when_unity_project_path_is_missing() {
    let p = Project::new();
    let error = p
        .load_env(&p.without("UNITY_PROJECT_PATH", &[]))
        .unwrap_err();
    assert!(error.to_string().contains("Invalid configuration"));
}

#[test]
fn accepts_optional_telegram_bot_token() {
    assert_eq!(Project::new().load(&[]).telegram.bot_token, None);
}

#[test]
fn sets_telegram_bot_token_when_provided() {
    let config = Project::new().load(&[("TELEGRAM_BOT_TOKEN", "bot-token-123")]);
    assert_eq!(config.telegram.bot_token, text("bot-token-123"));
}

#[test]
fn loads_task_delegation_env_vars_into_runtime_config() {
    let config = Project::new().load(&[
        ("TASK_DELEGATION_ENABLED", "true"),
        ("AGENT_MAX_DELEGATION_DEPTH", "4"),
        ("AGENT_MAX_CONCURRENT_DELEGATIONS", "5"),
        ("DELEGATION_TIER_LOCAL", "ollama:llama3.3"),
        ("DELEGATION_TIER_CHEAP", "deepseek:deepseek-chat"),
        (
            "DELEGATION_TIER_STANDARD",
            "claude:claude-sonnet-4-6-20250514",
        ),
        ("DELEGATION_TIER_PREMIUM", "claude:claude-opus-4-6-20250514"),
        ("DELEGATION_VERBOSITY", "verbose"),
        (
            "DELEGATION_TYPES",
            r#"[{"name":"analysis","tier":"cheap","timeoutMs":30000,"maxIterations":7}]"#,
        ),
    ]);
    let delegation = &config.delegation;
    assert!(delegation.enabled);
    assert_eq!(delegation.max_depth, 4.0);
    assert_eq!(delegation.max_concurrent_per_parent, 5.0);
    assert_eq!(
        tier(&delegation.tiers, ModelTier::Cheap),
        "deepseek:deepseek-chat"
    );
    assert_eq!(delegation.verbosity, DelegationVerbosity::Verbose);
    assert_eq!(delegation.types.len(), 1);
    assert_eq!(delegation.types[0].name, "analysis");
    assert_eq!(delegation.types[0].max_iterations, 7.0);
}

#[test]
fn loads_strada_dependency_config_into_structured_runtime_config() {
    let config = Project::new().load(&[
        ("STRADA_CORE_REPO_URL", "https://example.com/core.git"),
        ("STRADA_MODULES_REPO_URL", "https://example.com/modules.git"),
        ("STRADA_MCP_PATH", "/opt/strada-mcp"),
    ]);
    assert_eq!(config.strada.core_repo_url, "https://example.com/core.git");
    assert_eq!(
        config.strada.modules_repo_url,
        "https://example.com/modules.git"
    );
    assert_eq!(config.strada.mcp_path, text("/opt/strada-mcp"));
}

#[test]
fn mirrors_claude_model_across_the_claude_and_anthropic_provider_model_keys() {
    let config = Project::new().load(&[("CLAUDE_MODEL", "claude-opus-4-6-20250514")]);
    let model = text("claude-opus-4-6-20250514");
    assert_eq!(record(&config.provider_models, "claude"), model);
    assert_eq!(record(&config.provider_models, "anthropic"), model);
}

#[test]
fn wires_opencode_default_model_into_provider_models_opencode() {
    let config = Project::new().load(&[("OPENCODE_DEFAULT_MODEL", "opencode/grok-code")]);
    assert_eq!(config.opencode_default_model, text("opencode/grok-code"));
    assert_eq!(
        record(&config.provider_models, "opencode"),
        text("opencode/grok-code")
    );
}

#[test]
fn lets_a_sibling_seat_name_its_own_endpoint_and_model() {
    let config = Project::new().load(&[
        ("OPENCODE_BASE_URL", "https://opencode.ai/zen/v1"),
        ("OPENCODE_DEFAULT_MODEL", "muse-spark-1.3-contributor-free"),
        ("OPENCODE2_BASE_URL", "https://opencode.ai/zen/go/v1"),
        ("OPENCODE2_DEFAULT_MODEL", "omen-alpha"),
    ]);
    let urls = &config.provider_base_urls;
    let models = &config.provider_models;
    assert_eq!(record(urls, "opencode"), text("https://opencode.ai/zen/v1"));
    assert_eq!(
        record(urls, "opencode2"),
        text("https://opencode.ai/zen/go/v1")
    );
    assert_eq!(
        record(models, "opencode"),
        text("muse-spark-1.3-contributor-free")
    );
    assert_eq!(record(models, "opencode2"), text("omen-alpha"));
    assert_eq!(
        record(urls, "opencode3"),
        text("https://opencode.ai/zen/v1")
    );
    assert_eq!(
        record(models, "opencode3"),
        text("muse-spark-1.3-contributor-free")
    );
}

#[test]
fn wires_opencode_base_url_into_provider_base_urls_opencode() {
    let config = Project::new().load(&[("OPENCODE_BASE_URL", "https://opencode.ai/go/v1")]);
    let url = text("https://opencode.ai/go/v1");
    assert_eq!(config.opencode_base_url, url);
    assert_eq!(record(&config.provider_base_urls, "opencode"), url);
}

#[test]
fn omits_provider_base_urls_opencode_when_opencode_base_url_is_unset() {
    let config = Project::new().load(&[]);
    assert_eq!(record(&config.provider_base_urls, "opencode"), None);
}

#[test]
fn loads_openrouter_api_key_and_openrouter_model_into_runtime_config() {
    let config = Project::new().load(&[
        ("OPENROUTER_API_KEY", "sk-or-test-key-123"),
        ("OPENROUTER_MODEL", "anthropic/claude-sonnet-4"),
    ]);
    assert_eq!(config.openrouter_api_key, text("sk-or-test-key-123"));
    assert_eq!(
        record(&config.provider_models, "openrouter"),
        text("anthropic/claude-sonnet-4")
    );
}

#[test]
fn accepts_openrouter_as_the_sole_provider_key() {
    let p = Project::new();
    let env = p.without(
        "ANTHROPIC_API_KEY",
        &[
            ("OPENROUTER_API_KEY", "sk-or-test-key-123"),
            ("PROVIDER_CHAIN", "openrouter"),
        ],
    );
    let config = p.load_env(&env).unwrap();
    assert_eq!(config.openrouter_api_key, text("sk-or-test-key-123"));
    assert_eq!(config.anthropic_api_key, None);
}

#[test]
fn loads_streaming_timeout_config_into_runtime_config() {
    let config = Project::new().load(&[
        ("LLM_STREAM_INITIAL_TIMEOUT_MS", "1500"),
        ("LLM_STREAM_STALL_TIMEOUT_MS", "750"),
    ]);
    assert_eq!(config.llm_stream_initial_timeout_ms, 1500.0);
    assert_eq!(config.llm_stream_stall_timeout_ms, 750.0);
}

#[test]
fn loads_model_intelligence_provider_source_registry_path_into_runtime_config() {
    let config = Project::new().load(&[(
        "MODEL_INTELLIGENCE_PROVIDER_SOURCES_PATH",
        "/opt/strada/provider-sources.json",
    )]);
    assert_eq!(
        config.model_intelligence.provider_sources_path,
        "/opt/strada/provider-sources.json"
    );
}

#[test]
fn loads_interaction_policy_env_vars_into_runtime_config() {
    let config = Project::new().load(&[
        ("INTERACTION_MODE", "standard"),
        ("INTERACTION_HEARTBEAT_AFTER_MS", "15000"),
        ("INTERACTION_HEARTBEAT_INTERVAL_MS", "45000"),
        ("INTERACTION_ESCALATION_POLICY", "standard"),
    ]);
    assert_eq!(
        config.interaction,
        InteractionConfig {
            mode: InteractionMode::Standard,
            heartbeat_after_ms: 15_000.0,
            heartbeat_interval_ms: 45_000.0,
            escalation_policy: EscalationPolicy::Standard,
        }
    );
}

#[test]
fn accepts_openai_chatgpt_codex_subscription_auth_without_an_openai_api_key() {
    let p = Project::new();
    let env = p.without(
        "ANTHROPIC_API_KEY",
        &[
            ("OPENAI_AUTH_MODE", "chatgpt-subscription"),
            ("OPENAI_CHATGPT_AUTH_FILE", "~/.codex/auth.json"),
        ],
    );
    let config = p.load_env(&env).unwrap();
    assert_eq!(config.openai_auth_mode, OpenAiAuthMode::ChatgptSubscription);
    assert_eq!(config.openai_chatgpt_auth_file, text("~/.codex/auth.json"));
    assert_eq!(config.openai_api_key, None);
}

#[test]
fn loads_manual_openai_subscription_token_overrides_into_runtime_config() {
    let p = Project::new();
    let env = p.without(
        "ANTHROPIC_API_KEY",
        &[
            ("OPENAI_AUTH_MODE", "chatgpt-subscription"),
            ("OPENAI_SUBSCRIPTION_ACCESS_TOKEN", "access-token"),
            ("OPENAI_SUBSCRIPTION_ACCOUNT_ID", "account-id"),
        ],
    );
    let config = p.load_env(&env).unwrap();
    assert_eq!(config.openai_auth_mode, OpenAiAuthMode::ChatgptSubscription);
    assert_eq!(
        config.openai_subscription_access_token,
        text("access-token")
    );
    assert_eq!(config.openai_subscription_account_id, text("account-id"));
}

#[test]
fn loads_task_routing_env_vars_into_runtime_config() {
    let config = Project::new().load(&[
        ("TASK_MAX_CONCURRENT", "4"),
        ("TASK_MESSAGE_BURST_WINDOW_MS", "500"),
        ("TASK_MESSAGE_BURST_MAX_MESSAGES", "6"),
        ("TASK_INTERACTIVE_MAX_ITERATIONS", "60"),
        ("TASK_BACKGROUND_EPOCH_MAX_ITERATIONS", "75"),
        ("TASK_BACKGROUND_AUTO_CONTINUE", "false"),
        ("TASK_BACKGROUND_MAX_EPOCHS", "3"),
    ]);
    assert_eq!(
        config.tasks,
        TaskConfig {
            concurrency_limit: 4.0,
            message_burst_window_ms: 500.0,
            message_burst_max_messages: 6.0,
            interactive_max_iterations: 60.0,
            interactive_token_budget: 500_000.0,
            background_epoch_max_iterations: 75.0,
            background_auto_continue: false,
            interactive_auto_continue: false,
            background_max_epochs: 3.0,
        }
    );
}

#[test]
fn parses_csv_user_ids_correctly() {
    let config = Project::new().load(&[("ALLOWED_TELEGRAM_USER_IDS", "1,2,3")]);
    assert_eq!(config.telegram.allowed_user_ids, [1.0, 2.0, 3.0]);
}

#[test]
fn ignores_trailing_comma_blank_tokens_in_csv_user_ids() {
    let config = Project::new().load(&[("ALLOWED_TELEGRAM_USER_IDS", "1,2,,")]);
    assert_eq!(config.telegram.allowed_user_ids, [1.0, 2.0]);
}

#[test]
fn still_rejects_genuinely_non_numeric_user_ids() {
    let p = Project::new();
    assert_refused(
        &p,
        &[("ALLOWED_TELEGRAM_USER_IDS", "1,abc")],
        "Invalid configuration",
    );
}

#[test]
fn does_not_pair_a_user_embedding_provider_with_the_preset_embedding_model() {
    let config = Project::new().load(&[
        ("SYSTEM_PRESET", "budget"),
        ("EMBEDDING_PROVIDER", "ollama"),
    ]);
    assert_eq!(config.rag.provider, EmbeddingProvider::Ollama);
    assert_ne!(config.rag.model, text("gemini-embedding-exp-03-07"));
    assert_ne!(
        config.rag.base_url,
        text("https://generativelanguage.googleapis.com/v1beta/openai")
    );
}

#[test]
fn applies_preset_embedding_provider_model_base_url_without_an_override() {
    let config = Project::new().load(&[("SYSTEM_PRESET", "budget")]);
    assert_eq!(config.rag.provider, EmbeddingProvider::Gemini);
    assert_eq!(config.rag.model, text("gemini-embedding-exp-03-07"));
    assert_eq!(
        config.rag.base_url,
        text("https://generativelanguage.googleapis.com/v1beta/openai")
    );
}

#[test]
fn boots_system_preset_free_with_no_api_key() {
    let p = Project::new();
    let env = p.without("ANTHROPIC_API_KEY", &[("SYSTEM_PRESET", "free")]);
    let config = p.load_env(&env).unwrap();
    assert_eq!(config.provider_chain, text("ollama"));
    for wanted in [ModelTier::Local, ModelTier::Premium] {
        assert!(tier(&config.delegation.tiers, wanted).starts_with("ollama"));
    }
}

#[test]
fn explicit_provider_chain_still_wins_over_the_preset_chain() {
    let config = Project::new().load(&[("SYSTEM_PRESET", "free"), ("PROVIDER_CHAIN", "claude")]);
    assert_eq!(config.provider_chain, text("claude"));
}

#[test]
fn still_rejects_an_unknown_system_preset_by_name() {
    let p = Project::new();
    assert_refused(
        &p,
        &[("SYSTEM_PRESET", "gold")],
        "Invalid SYSTEM_PRESET \"gold\"",
    );
}

// The two `hasRequiredApiKeys` assertions went with that function (A3).
#[test]
fn counts_a_sibling_opencode_account_as_a_credential_at_the_boot_gate() {
    let p = Project::new();
    let only2 = p.load_env(&p.without("ANTHROPIC_API_KEY", &[("OPENCODE2_API_KEY", "oc2-key")]));
    assert_eq!(only2.unwrap().opencode2_api_key, text("oc2-key"));
    let only3 = p.load_env(&p.without("ANTHROPIC_API_KEY", &[("OPENCODE3_API_KEY", "oc3-key")]));
    assert_eq!(only3.unwrap().opencode3_api_key, text("oc3-key"));
}

#[test]
fn still_refuses_a_config_with_no_credential_at_all() {
    let p = Project::new();
    let error = p
        .load_env(&p.without("ANTHROPIC_API_KEY", &[]))
        .unwrap_err();
    assert!(
        error
            .to_string()
            .contains("At least one AI provider API key is required")
    );
}

#[test]
fn counts_subscription_authenticated_accounts_toward_derived_parallelism() {
    let p = Project::new();
    let subscriptions = p.without(
        "ANTHROPIC_API_KEY",
        &[
            ("ANTHROPIC_AUTH_MODE", "claude-subscription"),
            ("ANTHROPIC_AUTH_TOKEN", "sub-token"),
            ("OPENAI_AUTH_MODE", "chatgpt-subscription"),
            ("OPENAI_CHATGPT_AUTH_FILE", "/test/auth.json"),
        ],
    );
    let two_subscriptions = p.load_env(&subscriptions).unwrap();
    let two_api_keys = p.load(&[("ANTHROPIC_API_KEY", "sk-a"), ("OPENAI_API_KEY", "sk-o")]);
    for config in [two_api_keys, two_subscriptions] {
        assert_eq!(config.supervisor.max_parallel_nodes, 6.0);
        assert_eq!(config.delegation.max_concurrent_per_parent, 4.0);
    }
}

#[test]
fn does_not_double_count_a_provider_that_has_both_a_key_and_a_subscription() {
    let p = Project::new();
    let env = p.without(
        "ANTHROPIC_API_KEY",
        &[
            ("OPENAI_API_KEY", "sk-o"),
            ("OPENAI_AUTH_MODE", "chatgpt-subscription"),
            ("OPENAI_CHATGPT_AUTH_FILE", "/test/auth.json"),
        ],
    );
    let config = p.load_env(&env).unwrap();
    assert_eq!(config.supervisor.max_parallel_nodes, 4.0);
    assert_eq!(config.delegation.max_concurrent_per_parent, 3.0);
}

#[test]
fn loads_channel_auth_configuration_into_structured_runtime_config() {
    let config = Project::new().load(&[
        ("ALLOWED_DISCORD_USER_IDS", "user-1,user-2"),
        ("ALLOWED_DISCORD_ROLE_IDS", "role-1,role-2"),
        ("TEAMS_APP_ID", "teams-app-id"),
        ("TEAMS_APP_PASSWORD", "teams-app-password"),
        ("TEAMS_APP_TYPE", "SingleTenant"),
        ("TEAMS_APP_TENANT_ID", "tenant-abc"),
        ("TEAMS_ALLOWED_USER_IDS", "user-a,user-b"),
        ("TEAMS_ALLOW_OPEN_ACCESS", "true"),
        ("TEAMS_OWNER_USER_IDS", "user-a"),
        ("ALLOWED_TELEGRAM_USER_IDS", "1,2"),
        ("TELEGRAM_OWNER_USER_IDS", "1"),
        ("DISCORD_OWNER_USER_IDS", "user-2"),
        ("SLACK_OWNER_USER_IDS", "U1, U2"),
    ]);
    assert_eq!(config.discord.allowed_user_ids, ["user-1", "user-2"]);
    assert_eq!(config.discord.allowed_role_ids, ["role-1", "role-2"]);
    let teams = &config.teams;
    assert_eq!(teams.app_id, text("teams-app-id"));
    assert_eq!(teams.app_password, text("teams-app-password"));
    assert_eq!(teams.app_type.map(|t| t.as_str()), Some("SingleTenant"));
    assert_eq!(teams.app_tenant_id, text("tenant-abc"));
    assert_eq!(teams.allowed_user_ids, ["user-a", "user-b"]);
    assert!(teams.allow_open_access);
    assert_eq!(teams.owner_user_ids, Some(texts(&["user-a"])));
    assert_eq!(config.telegram.owner_user_ids, Some(vec![1.0]));
    assert_eq!(config.discord.owner_user_ids, Some(texts(&["user-2"])));
    assert_eq!(config.slack.owner_user_ids, Some(texts(&["U1", "U2"])));
}

#[test]
fn applies_default_values() {
    let config = Project::new().load(&[]);
    assert!(config.security.require_edit_confirmation);
    assert!(!config.security.read_only_mode);
    assert_eq!(config.tasks, DEFAULT_TASK_CONFIG);
    assert_eq!(config.log_level, LogLevel::Info);
    assert_eq!(config.log_file, "strada-brain.log");
}

#[test]
fn parses_boolean_strings_correctly() {
    let config = Project::new().load(&[
        ("JWT_SECRET", "super-secret-for-tests"),
        ("REQUIRE_MFA", "true"),
        ("REQUIRE_EDIT_CONFIRMATION", "false"),
        ("READ_ONLY_MODE", "true"),
    ]);
    assert_eq!(
        config.security.system_auth.jwt_secret,
        text("super-secret-for-tests")
    );
    assert!(config.security.system_auth.require_mfa);
    assert!(!config.security.require_edit_confirmation);
    assert!(config.security.read_only_mode);
}

#[test]
fn keeps_the_schema_default_for_an_empty_boolean_value() {
    let config =
        Project::new().load(&[("REQUIRE_EDIT_CONFIRMATION", ""), ("READ_ONLY_MODE", "  ")]);
    assert!(config.security.require_edit_confirmation);
    assert!(!config.security.read_only_mode);
}

#[test]
fn accepts_on_off_spellings_for_boolean_values() {
    let config = Project::new().load(&[
        ("REQUIRE_EDIT_CONFIRMATION", "off"),
        ("READ_ONLY_MODE", " On "),
    ]);
    assert!(!config.security.require_edit_confirmation);
    assert!(config.security.read_only_mode);
}

#[test]
fn rejects_an_unrecognised_boolean_value_instead_of_reading_it_as_false() {
    let p = Project::new();
    for (variable, value, field) in [
        ("READ_ONLY_MODE", "maybe", "readOnlyMode"),
        (
            "REQUIRE_EDIT_CONFIRMATION",
            "enabled",
            "requireEditConfirmation",
        ),
    ] {
        let message = p.refusal(&[(variable, value)]);
        assert!(message.starts_with("Invalid configuration"), "{message}");
        assert!(message.contains(field), "{message}");
    }
}

#[test]
fn reads_the_deploy_variables_into_the_deployment_config() {
    let p = Project::new();
    let config = p.load(&[
        ("DEPLOY_ENABLED", "true"),
        ("DEPLOY_TARGET_BRANCH", "release"),
        ("DEPLOY_COOLDOWN_MINUTES", "45"),
    ]);
    assert!(config.deployment.enabled);
    assert_eq!(config.deployment.target_branch, "release");
    assert_eq!(config.deployment.cooldown_minutes, 45.0);
    assert!(!p.load(&[]).deployment.enabled);
}

#[test]
fn leaves_project_local_strada_mcp_loading_off_unless_opted_in() {
    let p = Project::new();
    assert_eq!(p.load(&[]).strada.mcp_allow_project_local, Some(false));
    let on = p.load(&[("STRADA_MCP_ALLOW_PROJECT_LOCAL", "true")]);
    assert_eq!(on.strada.mcp_allow_project_local, Some(true));
}

#[test]
fn reads_strada_core_path_and_strada_modules_path_into_the_dependency_config() {
    let p = Project::new();
    let unset = p.load(&[]);
    assert_eq!(unset.strada.core_path, None);
    assert_eq!(unset.strada.modules_path, None);
    let set = p.load(&[
        ("STRADA_CORE_PATH", "/work/Strada.Core"),
        ("STRADA_MODULES_PATH", "/work/Strada.Modules"),
    ]);
    assert_eq!(set.strada.core_path, text("/work/Strada.Core"));
    assert_eq!(set.strada.modules_path, text("/work/Strada.Modules"));
}

#[test]
fn caches_config_on_subsequent_calls() {
    let p = Project::new();
    let cache = ConfigCache::default();
    let first = cache.load(None, || p.host(p.env(&[]))).unwrap();
    let second = cache.load(None, || p.host(p.env(&[]))).unwrap();
    assert!(Rc::ptr_eq(&first, &second));
}

#[test]
fn resets_cache_with_reset_config_cache() {
    let p = Project::new();
    let cache = ConfigCache::default();
    let first = cache.load(None, || p.host(p.env(&[]))).unwrap();
    cache.reset();
    assert!(cache.get().is_none());
    let second = cache.load(None, || p.host(p.env(&[]))).unwrap();
    assert!(!Rc::ptr_eq(&first, &second));
}

/// The process's own entry points, which the originals' cache tests call.
#[test]
fn an_override_is_loaded_but_not_cached() {
    let p = Project::new();
    reset_config_cache();
    let config = load_config(Some(&p.env(&[]))).unwrap();
    assert_eq!(config.unity_project_path, p.path("project"));
    assert!(get_cached_config().is_none());
    // Whatever this machine's own environment says, the two entry points agree.
    assert_eq!(load_config_safe().is_ok(), load_config(None).is_ok());
}

#[test]
fn throws_when_project_path_does_not_exist() {
    let p = Project::new();
    let missing = p.path("missing");
    assert_refused(&p, &[("UNITY_PROJECT_PATH", &missing)], "does not exist");
}

#[test]
fn throws_when_project_path_is_not_a_directory() {
    let p = Project::new();
    let file = p.path("file");
    fs::write(&file, "x").unwrap();
    assert_refused(&p, &[("UNITY_PROJECT_PATH", &file)], "not a directory");
}

#[test]
fn resolves_symlinked_project_path() {
    let p = Project::new();
    let link = p.path("link");
    symlink(p.path("project"), &link).unwrap();
    let config = p.load(&[("UNITY_PROJECT_PATH", &link)]);
    assert_eq!(config.unity_project_path, p.path("project"));
}

#[test]
fn includes_backend_field_with_default_agentdb() {
    let config = Project::new().load(&[]);
    assert_eq!(config.memory.backend, MemoryBackend::Agentdb);
}

fn default_unified() -> UnifiedMemoryConfig {
    UnifiedMemoryConfig {
        dimensions: 1536.0,
        auto_tiering: false,
        auto_tiering_interval_ms: 300_000.0,
        promotion_threshold: 5.0,
        demotion_timeout_days: 7.0,
        tier_limits: MemoryTierLimits {
            working: 100.0,
            ephemeral: 1000.0,
            persistent: 10_000.0,
        },
        ephemeral_ttl_hours: 24.0,
    }
}

#[test]
fn includes_unified_sub_object_with_correct_defaults() {
    assert_eq!(Project::new().load(&[]).memory.unified, default_unified());
}

#[test]
fn accepts_memory_backend_agentdb() {
    let config = Project::new().load(&[("MEMORY_BACKEND", "agentdb")]);
    assert_eq!(config.memory.backend, MemoryBackend::Agentdb);
}

#[test]
fn accepts_memory_backend_file() {
    let config = Project::new().load(&[("MEMORY_BACKEND", "file")]);
    assert_eq!(config.memory.backend, MemoryBackend::File);
}

fn refused(pairs: &[(&str, &str)]) {
    assert_refused(&Project::new(), pairs, "Invalid configuration");
}

#[test]
fn rejects_invalid_memory_backend_value() {
    refused(&[("MEMORY_BACKEND", "invalid")]);
}

#[test]
fn validates_memory_dimensions_range_64_4096() {
    let config = Project::new().load(&[("MEMORY_DIMENSIONS", "768")]);
    assert_eq!(config.memory.unified.dimensions, 768.0);
}

#[test]
fn rejects_memory_dimensions_below_minimum() {
    refused(&[("MEMORY_DIMENSIONS", "32")]);
}

#[test]
fn rejects_memory_dimensions_above_maximum() {
    refused(&[("MEMORY_DIMENSIONS", "5000")]);
}

#[test]
fn rejects_non_numeric_memory_dimensions() {
    refused(&[("MEMORY_DIMENSIONS", "abc")]);
}

#[test]
fn converts_memory_auto_tiering_string_to_boolean() {
    let config = Project::new().load(&[("MEMORY_AUTO_TIERING", "true")]);
    assert!(config.memory.unified.auto_tiering);
}

#[test]
fn defaults_memory_auto_tiering_to_false() {
    assert!(!Project::new().load(&[]).memory.unified.auto_tiering);
}

#[test]
fn validates_memory_tier_working_max_as_positive_integer() {
    let config = Project::new().load(&[("MEMORY_TIER_WORKING_MAX", "200")]);
    assert_eq!(config.memory.unified.tier_limits.working, 200.0);
}

#[test]
fn validates_memory_tier_ephemeral_max_as_positive_integer() {
    let config = Project::new().load(&[("MEMORY_TIER_EPHEMERAL_MAX", "5000")]);
    assert_eq!(config.memory.unified.tier_limits.ephemeral, 5000.0);
}

#[test]
fn validates_memory_tier_persistent_max_as_positive_integer() {
    let config = Project::new().load(&[("MEMORY_TIER_PERSISTENT_MAX", "50000")]);
    assert_eq!(config.memory.unified.tier_limits.persistent, 50_000.0);
}

#[test]
fn validates_memory_ephemeral_ttl_hours_as_positive_integer() {
    let config = Project::new().load(&[("MEMORY_EPHEMERAL_TTL_HOURS", "48")]);
    assert_eq!(config.memory.unified.ephemeral_ttl_hours, 48.0);
}

#[test]
fn default_config_produces_valid_memory_config_with_all_unified_fields() {
    let p = Project::new();
    let kept = p.path("work/.strada-memory");
    fs::create_dir_all(&kept).unwrap();
    let home = p.path("app-home");
    let config = p.load(&[("STRADA_HOME", &home)]);
    assert_eq!(
        config.memory,
        MemoryConfig {
            enabled: true,
            db_path: kept,
            backend: MemoryBackend::Agentdb,
            unified: default_unified(),
            decay: MemoryDecayConfig {
                enabled: true,
                lambdas: DecayLambdas {
                    working: 0.1,
                    ephemeral: 0.05,
                    persistent: 0.01,
                },
                exempt_domains: texts(&["instinct", "analysis-cache"]),
                timeout_ms: 30_000.0,
            },
            consolidation: MemoryConsolidationConfig {
                enabled: true,
                idle_minutes: 5.0,
                threshold: 0.85,
                batch_size: 50.0,
                min_cluster_size: 2.0,
                max_depth: 3.0,
                model_tier: "cheap".to_owned(),
            },
        }
    );
    assert!(p.said().contains("left from before STRADA_HOME was set"));
}

#[test]
fn validates_with_sensible_defaults_bayesian() {
    let mut raw = Object::new();
    raw.insert("anthropicApiKey", KEY);
    raw.insert("unityProjectPath", "/test/project");
    let result = validate_config(&Value::Object(raw)).unwrap();
    let ValidationResult::Valid { value } = result else {
        panic!("{result:?}");
    };
    let b = &value.bayesian;
    assert!(b.enabled);
    assert_eq!(
        [
            b.deprecated_threshold,
            b.active_threshold,
            b.evolution_threshold,
            b.auto_evolve_threshold,
            b.max_initial,
            b.cooling_period_days,
            b.cooling_min_observations,
            b.cooling_max_failures,
            b.promotion_min_observations,
            b.verdict_clean_success,
            b.verdict_retry_success,
            b.verdict_failure,
        ],
        [
            0.3, 0.7, 0.9, 0.95, 0.5, 7.0, 10.0, 3.0, 25.0, 0.9, 0.6, 0.2
        ]
    );
    // A record that names no obsidian section gets the empty one.
    assert_eq!(
        value.obsidian,
        ObsidianConfig {
            enabled: false,
            api_url: "https://127.0.0.1:27124".to_owned(),
            api_key: String::new(),
            vault_path: String::new(),
            cert_path: None,
        }
    );
}

#[test]
fn rejects_invalid_threshold_ordering() {
    refused(&[
        ("BAYESIAN_DEPRECATED_THRESHOLD", "0.8"),
        ("BAYESIAN_ACTIVE_THRESHOLD", "0.5"),
    ]);
}

#[test]
fn accepts_custom_threshold_values_within_range() {
    let config = Project::new().load(&[
        ("BAYESIAN_DEPRECATED_THRESHOLD", "0.2"),
        ("BAYESIAN_ACTIVE_THRESHOLD", "0.6"),
        ("BAYESIAN_EVOLUTION_THRESHOLD", "0.85"),
        ("BAYESIAN_AUTO_EVOLVE_THRESHOLD", "0.92"),
        ("BAYESIAN_MAX_INITIAL", "0.4"),
    ]);
    assert_eq!(config.bayesian.deprecated_threshold, 0.2);
    assert_eq!(config.bayesian.active_threshold, 0.6);
    assert_eq!(config.bayesian.max_initial, 0.4);
}

#[test]
fn validates_with_sensible_defaults_daemon() {
    let daemon = Project::new().load(&[]).daemon.clone();
    assert_eq!(daemon.heartbeat.interval_ms, 60_000.0);
    assert_eq!(daemon.budget.warn_pct, 0.8);
    assert_eq!(daemon.security.approval_timeout_min, 30.0);
    assert_eq!(daemon.backoff.base_cooldown_ms, 60_000.0);
    assert_eq!(daemon.backoff.max_cooldown_ms, 3_600_000.0);
    assert_eq!(daemon.backoff.failure_threshold, 3.0);
}

#[test]
fn rejects_an_unknown_daemon_timezone() {
    let p = Project::new();
    assert_refused(
        &p,
        &[("STRADA_DAEMON_TIMEZONE", "Europe/Istambul")],
        "STRADA_DAEMON_TIMEZONE must be an IANA time zone",
    );
}

#[test]
fn rejects_interval_ms_below_10000() {
    refused(&[("STRADA_DAEMON_INTERVAL_MS", "5000")]);
}

#[test]
fn rejects_interval_ms_above_300000() {
    refused(&[("STRADA_DAEMON_INTERVAL_MS", "500000")]);
}

#[test]
fn rejects_daily_budget_of_zero_or_less_when_provided() {
    refused(&[("STRADA_DAEMON_DAILY_BUDGET", "0")]);
}

#[test]
fn accepts_comma_separated_strada_daemon_auto_approve_tools() {
    let config = Project::new().load(&[(
        "STRADA_DAEMON_AUTO_APPROVE_TOOLS",
        "file_read,git_status,search",
    )]);
    assert_eq!(
        config.daemon.security.auto_approve_tools,
        ["file_read", "git_status", "search"]
    );
}

#[test]
fn returns_config_with_daemon_property_matching_daemon_config_shape() {
    let daemon = Project::new().load(&[]).daemon.clone();
    assert_eq!(daemon.heartbeat.interval_ms, 60_000.0);
    assert_eq!(daemon.heartbeat.heartbeat_file, "./HEARTBEAT.md");
    assert!(!daemon.heartbeat.idle_pause);
    assert_eq!(daemon.security.approval_timeout_min, 30.0);
    assert!(daemon.security.auto_approve_tools.is_empty());
    assert_eq!(daemon.budget.daily_budget_usd, None);
    assert_eq!(daemon.budget.limit_scope, Some(DaemonBudgetScope::System));
    assert_eq!(daemon.budget.warn_pct, 0.8);
    assert_eq!(daemon.backoff.base_cooldown_ms, 60_000.0);
    assert_eq!(daemon.backoff.max_cooldown_ms, 3_600_000.0);
    assert_eq!(daemon.backoff.failure_threshold, 3.0);
    assert_eq!(daemon.timezone, "");
    let triggers = &daemon.triggers;
    assert_eq!(triggers.webhook_secret, None);
    assert_eq!(triggers.webhook_rate_limit, "10/min");
    assert_eq!(triggers.dedup_window_ms, 300_000.0);
    assert_eq!(triggers.default_debounce_ms, 500.0);
    assert_eq!(triggers.checklist_morning_hour, 9.0);
    assert_eq!(triggers.checklist_afternoon_hour, 14.0);
    assert_eq!(triggers.checklist_evening_hour, 18.0);
    assert_eq!(daemon.trigger_fire_retention_days, 30.0);
}

#[test]
fn defaults_strada_daemon_timezone_to_empty_string() {
    assert_eq!(Project::new().load(&[]).daemon.timezone, "");
}

#[test]
fn accepts_custom_daemon_values() {
    let config = Project::new().load(&[
        ("STRADA_DAEMON_INTERVAL_MS", "30000"),
        ("STRADA_DAEMON_TIMEZONE", "America/New_York"),
        ("STRADA_DAEMON_HEARTBEAT_FILE", "./custom.md"),
        ("STRADA_DAEMON_DAILY_BUDGET", "10.50"),
        ("STRADA_DAEMON_BUDGET_WARN_PCT", "0.9"),
        ("STRADA_DAEMON_APPROVAL_TIMEOUT_MINUTES", "60"),
        ("STRADA_DAEMON_BACKOFF_BASE", "30000"),
        ("STRADA_DAEMON_BACKOFF_MAX", "7200000"),
        ("STRADA_DAEMON_FAILURE_THRESHOLD", "5"),
        ("STRADA_DAEMON_IDLE_PAUSE", "true"),
    ]);
    let daemon = &config.daemon;
    assert_eq!(daemon.heartbeat.interval_ms, 30_000.0);
    assert_eq!(daemon.timezone, "America/New_York");
    assert_eq!(daemon.heartbeat.heartbeat_file, "./custom.md");
    assert_eq!(daemon.budget.daily_budget_usd, Some(10.5));
    assert_eq!(daemon.budget.limit_scope, Some(DaemonBudgetScope::Daemon));
    assert_eq!(daemon.budget.warn_pct, 0.9);
    assert_eq!(daemon.security.approval_timeout_min, 60.0);
    assert_eq!(daemon.backoff.base_cooldown_ms, 30_000.0);
    assert_eq!(daemon.backoff.max_cooldown_ms, 7_200_000.0);
    assert_eq!(daemon.backoff.failure_threshold, 5.0);
    assert!(daemon.heartbeat.idle_pause);
}

#[test]
fn ignores_legacy_daemon_env_aliases() {
    let config = Project::new().load(&[
        ("STRATA_DAEMON_INTERVAL_MS", "30000"),
        ("STRATA_DAEMON_TIMEZONE", "America/New_York"),
    ]);
    assert_eq!(config.daemon.heartbeat.interval_ms, 60_000.0);
    assert_eq!(config.daemon.timezone, "");
}

#[test]
fn parses_autonomous_defaults() {
    let config = Project::new().load(&[
        ("AUTONOMOUS_DEFAULT_ENABLED", "true"),
        ("AUTONOMOUS_DEFAULT_HOURS", "36"),
    ]);
    assert!(config.autonomous_default_enabled);
    assert_eq!(config.autonomous_default_hours, 36.0);
}

#[test]
fn ignores_legacy_memory_env_aliases() {
    let config = Project::new().load(&[
        ("STRATA_MEMORY_RERETRIEVAL_INTERVAL", "3"),
        ("STRATA_MEMORY_TOPIC_SHIFT_THRESHOLD", "0.6"),
    ]);
    assert_eq!(config.re_retrieval.interval, 5.0);
    assert_eq!(config.re_retrieval.topic_shift_threshold, 0.4);
}

fn resilience(pairs: &[(&str, &str)]) -> ChainResilienceConfig {
    Project::new().load(pairs).tool_chain.resilience.clone()
}

#[test]
fn validates_with_sensible_defaults_chain_resilience() {
    assert_eq!(
        resilience(&[]),
        ChainResilienceConfig {
            rollback_enabled: false,
            parallel_enabled: false,
            max_parallel_branches: 4.0,
            compensation_timeout_ms: 30_000.0,
        }
    );
}

#[test]
fn accepts_chain_rollback_enabled_false() {
    assert!(!resilience(&[("CHAIN_ROLLBACK_ENABLED", "false")]).rollback_enabled);
}

#[test]
fn accepts_chain_parallel_enabled_false() {
    assert!(!resilience(&[("CHAIN_PARALLEL_ENABLED", "false")]).parallel_enabled);
}

#[test]
fn accepts_chain_max_parallel_branches_within_range() {
    let read = resilience(&[("CHAIN_MAX_PARALLEL_BRANCHES", "8")]);
    assert_eq!(read.max_parallel_branches, 8.0);
}

#[test]
fn rejects_chain_max_parallel_branches_below_1() {
    refused(&[("CHAIN_MAX_PARALLEL_BRANCHES", "0")]);
}

#[test]
fn rejects_chain_max_parallel_branches_above_10() {
    refused(&[("CHAIN_MAX_PARALLEL_BRANCHES", "11")]);
}

#[test]
fn accepts_chain_compensation_timeout_ms_within_range() {
    let read = resilience(&[("CHAIN_COMPENSATION_TIMEOUT_MS", "60000")]);
    assert_eq!(read.compensation_timeout_ms, 60_000.0);
}

#[test]
fn rejects_chain_compensation_timeout_ms_below_1000() {
    refused(&[("CHAIN_COMPENSATION_TIMEOUT_MS", "500")]);
}

#[test]
fn rejects_chain_compensation_timeout_ms_above_300000() {
    refused(&[("CHAIN_COMPENSATION_TIMEOUT_MS", "500000")]);
}

#[test]
fn produces_a_stable_top_level_structure_from_a_fixed_env() {
    let p = Project::new();
    let cfg = p.load(&[("ANTHROPIC_API_KEY", "sk-test-key-snapshot")]);
    assert_eq!(cfg.anthropic_api_key, text("sk-test-key-snapshot"));
    assert_eq!(cfg.openai_api_key, None);
    assert_eq!(cfg.openai_auth_mode, OpenAiAuthMode::ApiKey);

    assert_eq!(cfg.telegram.bot_token, None);
    assert!(cfg.telegram.allowed_user_ids.is_empty());
    assert_eq!(cfg.telegram.owner_user_ids, None);
    assert_eq!(cfg.discord.bot_token, None);
    assert_eq!(cfg.discord.guild_id, None);
    assert!(cfg.discord.allowed_user_ids.is_empty());
    assert!(cfg.discord.allowed_role_ids.is_empty());
    assert!(cfg.slack.socket_mode);
    assert!(cfg.teams.allowed_user_ids.is_empty());
    assert!(!cfg.teams.allow_open_access);

    assert!(cfg.security.require_edit_confirmation);
    assert!(!cfg.security.read_only_mode);
    assert!(!cfg.security.system_auth.require_mfa);

    assert_eq!((cfg.dashboard.enabled, cfg.dashboard.port), (false, 3100.0));
    let websocket = &cfg.websocket_dashboard;
    assert_eq!((websocket.enabled, websocket.port), (false, 3101.0));
    assert_eq!(
        (cfg.prometheus.enabled, cfg.prometheus.port),
        (false, 9090.0)
    );

    assert!(cfg.memory.enabled);
    assert_eq!(cfg.memory.backend, MemoryBackend::Agentdb);
    assert_eq!(cfg.memory.unified.dimensions, 1536.0);
    assert!(cfg.memory.decay.enabled);
    let lambdas = &cfg.memory.decay.lambdas;
    assert_eq!(
        [lambdas.working, lambdas.ephemeral, lambdas.persistent],
        [0.10, 0.05, 0.01]
    );
    assert!(cfg.memory.consolidation.enabled);

    assert!(cfg.rag.enabled);
    assert_eq!(cfg.rag.provider, EmbeddingProvider::Auto);
    assert_eq!(cfg.rag.context_max_tokens, 4000.0);

    assert!(cfg.streaming_enabled);
    assert!(cfg.shell_enabled);
    assert_eq!(cfg.llm_stream_initial_timeout_ms, 600_000.0);
    assert_eq!(cfg.llm_stream_stall_timeout_ms, 300_000.0);

    let limits = &cfg.rate_limit;
    assert!(!limits.enabled);
    assert_eq!(
        [
            limits.messages_per_minute,
            limits.messages_per_hour,
            limits.tokens_per_day,
            limits.daily_budget_usd,
            limits.monthly_budget_usd,
        ],
        [None; 5]
    );

    assert_eq!(cfg.routing.preset.as_str(), "balanced");
    assert!(cfg.routing.phase_switching);
    assert_eq!(cfg.consensus.mode.as_str(), "auto");

    let budget = &cfg.budget;
    assert_eq!(
        [
            budget.daily_limit_usd,
            budget.monthly_limit_usd,
            budget.warn_pct
        ],
        [-1.0, -1.0, 0.8]
    );

    assert_eq!(
        cfg.strada.core_repo_url,
        "https://github.com/okandemirel/Strada.Core.git"
    );
    assert_eq!(cfg.strada.unity_bridge_port, 7691.0);
    assert!(cfg.strada.unity_bridge_auto_connect);
    assert!(!cfg.strada.script_execute_enabled);
    assert!(!cfg.strada.reflection_invoke_enabled);
    assert_eq!(cfg.unity_project_path, p.path("project"));
}

#[test]
fn rate_limit_an_explicit_0_is_kept_and_unset_or_empty_stays_unset() {
    let cfg = Project::new().load(&[
        ("RATE_LIMIT_ENABLED", "true"),
        ("RATE_LIMIT_DAILY_BUDGET_USD", "0"),
        ("RATE_LIMIT_MESSAGES_PER_MINUTE", "0"),
        ("RATE_LIMIT_TOKENS_PER_DAY", ""),
        ("RATE_LIMIT_MONTHLY_BUDGET_USD", "12.5"),
    ]);
    let limits = &cfg.rate_limit;
    assert!(limits.enabled);
    assert_eq!(limits.messages_per_minute, Some(0.0));
    assert_eq!(limits.messages_per_hour, None);
    assert_eq!(limits.tokens_per_day, None);
    assert_eq!(limits.daily_budget_usd, Some(0.0));
    assert_eq!(limits.monthly_budget_usd, Some(12.5));
}

#[test]
fn rate_limit_a_negative_limit_is_still_refused() {
    let p = Project::new();
    assert_refused(
        &p,
        &[("RATE_LIMIT_DAILY_BUDGET_USD", "-1")],
        "rateLimitDailyBudgetUsd",
    );
}

/// `preset-cli.test.ts`: a prototype key is no preset.
#[test]
fn rejects_a_prototype_key_instead_of_loading_a_preset_of_undefined_fields() {
    let p = Project::new();
    assert_refused(
        &p,
        &[("SYSTEM_PRESET", "toString")],
        "Invalid SYSTEM_PRESET",
    );
}

/// The text is kept as the UTF-16 it was, as the original keeps it.
#[test]
fn a_lone_surrogate_in_a_delegation_system_prompt_survives() {
    let config = Project::new().load(&[(
        "DELEGATION_TYPES",
        r#"[{"name":"a","tier":"cheap","timeoutMs":5000,"maxIterations":1,"systemPrompt":"x\ud800"}]"#,
    )]);
    let prompt = config.delegation.types[0].system_prompt.as_ref().unwrap();
    assert_eq!(prompt.units(), [u16::from(b'x'), 0xD800]);
}
