//! The `DEFAULT_*` constants of `config-types.ts`.

use super::types::tasks::{EscalationPolicy, InteractionConfig, InteractionMode, TaskConfig};

pub const DEFAULT_STRADA_CORE_REPO_URL: &str = "https://github.com/okandemirel/Strada.Core.git";
pub const DEFAULT_STRADA_MODULES_REPO_URL: &str =
    "https://github.com/okandemirel/Strada.Modules.git";
pub const DEFAULT_STRADA_MCP_REPO_URL: &str = "https://github.com/okandemirel/Strada.MCP.git";
pub const DEFAULT_LLM_STREAM_INITIAL_TIMEOUT_MS: f64 = 10.0 * 60.0 * 1000.0;
pub const DEFAULT_LLM_STREAM_STALL_TIMEOUT_MS: f64 = 5.0 * 60.0 * 1000.0;
/// How long one provider may stay silent before the chain fails over.
pub const DEFAULT_LLM_PROVIDER_FIRST_RESPONSE_TIMEOUT_MS: f64 = 90.0 * 1000.0;
/// How long a task may go without a progress update.
pub const DEFAULT_TASK_INACTIVITY_TIMEOUT_MS: f64 = 10.0 * 60.0 * 1000.0;

pub const DEFAULT_INTERACTION_CONFIG: InteractionConfig = InteractionConfig {
    mode: InteractionMode::PhaseDriven,
    heartbeat_after_ms: 120_000.0,
    heartbeat_interval_ms: 300_000.0,
    escalation_policy: EscalationPolicy::HardBlockersOnly,
};

pub const DEFAULT_TASK_CONFIG: TaskConfig = TaskConfig {
    concurrency_limit: 3.0,
    message_burst_window_ms: 350.0,
    message_burst_max_messages: 8.0,
    interactive_max_iterations: 25.0,
    interactive_token_budget: 500_000.0,
    background_epoch_max_iterations: 50.0,
    background_auto_continue: true,
    interactive_auto_continue: false,
    background_max_epochs: 3.0,
};
