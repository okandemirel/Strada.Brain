//! Generated from the TypeScript declarations: a probe of the type closure for `cargo check`.
//! The W1 port of this crate replaces it.
// Signatures are the source's, however long.
#![allow(clippy::type_complexity, clippy::too_many_arguments)]

pub mod agent_core_control_budget;
pub mod agent_core_control_run_clock;
pub mod agent_core_routing_routing_types;
pub mod agent_core_runner_agent_runner;
pub mod agents_autonomy_terminal_key;
pub mod agents_multi_workspace_commit_result;
pub mod agents_multi_workspace_lease_manager;
pub mod agents_orchestrator_runtime_utils;
pub mod agents_providers_billed_call;
pub mod agents_providers_provider_core_interface;
pub mod agents_providers_provider_health;
pub mod agents_providers_provider_preferences;
pub mod agents_providers_provider_source_registry;
pub mod agents_providers_selection_run_evidence;
pub mod agents_supervisor_supervisor_types;
pub mod agents_tools_tool_core_interface;
pub mod agents_tools_tool_interface;
pub mod channels_channel_messages_interface;
pub mod channels_web_instance_access;
pub mod common_fetch_with_retry;
pub mod core_auto_updater;
pub mod core_bootstrap_stages_stage_runtime;
pub mod core_tool_registry_types;
pub mod daemon_daemon_types;
pub mod daemon_real_tree_guardian;
pub mod goals_types;
pub mod intelligence_strada_analyzer;
pub mod learning_feedback_response_attribution;
pub mod learning_hooks_error_learning_hooks;
pub mod learning_types;
pub mod supervisor_supervisor_types;
pub mod tasks_command_handler;
pub mod tasks_orchestrator_contract;
pub mod tasks_test_verdict;
pub mod tasks_types;
pub mod traits;
pub mod types_index;
pub mod utils_diff_generator;
pub mod vault_vault_interface;
pub mod vault_vault_registry;

/// The error of section 3, reduced to what the probe needs.
#[derive(Clone, Debug)]
pub struct AppError {
    pub name: String,
    pub message: String,
}
