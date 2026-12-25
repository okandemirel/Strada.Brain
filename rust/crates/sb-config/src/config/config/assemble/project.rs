//! Security, tasks, interaction and the Strada dependency.

use super::Fields;
use crate::config::config_types::defaults::{DEFAULT_INTERACTION_CONFIG, DEFAULT_TASK_CONFIG};
use crate::config::config_types::types::security::{SecurityConfig, SystemAuthConfig};
use crate::config::config_types::types::strada::StradaDependencyConfig;
use crate::config::config_types::types::tasks::{
    EscalationPolicy, InteractionConfig, InteractionMode, TaskConfig,
};

pub(super) fn security(f: &Fields) -> SecurityConfig {
    SecurityConfig {
        system_auth: SystemAuthConfig {
            jwt_secret: f.opt("jwtSecret"),
            require_mfa: f.flag("requireMfa"),
        },
        require_edit_confirmation: f.flag("requireEditConfirmation"),
        read_only_mode: f.flag("readOnlyMode"),
    }
}

pub(super) fn tasks(f: &Fields) -> TaskConfig {
    TaskConfig {
        concurrency_limit: f.num("taskMaxConcurrent"),
        message_burst_window_ms: f.num("taskMessageBurstWindowMs"),
        message_burst_max_messages: f.num("taskMessageBurstMaxMessages"),
        interactive_max_iterations: f.num("taskInteractiveMaxIterations"),
        interactive_token_budget: f.num("taskInteractiveTokenBudget"),
        background_epoch_max_iterations: f.num("taskBackgroundEpochMaxIterations"),
        background_auto_continue: f.flag("taskBackgroundAutoContinue"),
        interactive_auto_continue: f.flag("taskInteractiveAutoContinue"),
        background_max_epochs: f
            .opt_num("taskBackgroundMaxEpochs")
            .unwrap_or(DEFAULT_TASK_CONFIG.background_max_epochs),
    }
}

pub(super) fn interaction(f: &Fields) -> InteractionConfig {
    InteractionConfig {
        mode: f.pick(
            "interactionMode",
            InteractionMode::parse,
            DEFAULT_INTERACTION_CONFIG.mode,
        ),
        heartbeat_after_ms: f.num("interactionHeartbeatAfterMs"),
        heartbeat_interval_ms: f.num("interactionHeartbeatIntervalMs"),
        escalation_policy: f.pick(
            "interactionEscalationPolicy",
            EscalationPolicy::parse,
            DEFAULT_INTERACTION_CONFIG.escalation_policy,
        ),
    }
}

pub(super) fn strada(f: &Fields) -> StradaDependencyConfig {
    StradaDependencyConfig {
        core_repo_url: f.str("stradaCoreRepoUrl"),
        modules_repo_url: f.str("stradaModulesRepoUrl"),
        mcp_repo_url: f.str("stradaMcpRepoUrl"),
        mcp_path: f.opt("stradaMcpPath"),
        mcp_allow_project_local: f
            .0
            .get("stradaMcpAllowProjectLocal")
            .and_then(sb_js::json::Value::as_bool),
        core_path: f.opt("stradaCorePath"),
        modules_path: f.opt("stradaModulesPath"),
        unity_bridge_port: f.num("unityBridgePort"),
        unity_bridge_auto_connect: f.flag("unityBridgeAutoConnect"),
        unity_bridge_timeout: f.num("unityBridgeTimeout"),
        unity_editor_path: f.opt("unityEditorPath"),
        script_execute_enabled: f.flag("scriptExecuteEnabled"),
        reflection_invoke_enabled: f.flag("reflectionInvokeEnabled"),
        framework_sync: None,
    }
}
