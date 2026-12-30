//! `dashboard/`: the data side of the portal. See `RECORD-W10-WEB2.md`, and for the
//! metrics exporter and the WebSocket dashboard `RECORD-W10-WEB4.md`.

pub mod canvas_routes;
pub mod canvas_storage;
pub mod change_review_routes;
mod clock;
pub mod daemon_jobs;
pub mod episode_goal_roots;
pub mod json_body;
pub mod json_views;
pub mod learning_workspace_bridge;
mod listener;
pub mod monitor_bridge;
pub mod monitor_lifecycle;
pub mod monitor_read_scope;
pub mod monitor_routes;
pub mod plugins_stats;
pub mod project_history_routes;
pub mod prometheus;
mod reply;
pub mod route_segment;
pub mod server;
pub mod server_daemon_control_routes;
pub mod server_daemon_routes;
pub mod server_mcp_routes;
pub mod server_personality_routes;
pub mod server_provider_routes;
pub mod server_settings_routes;
pub mod server_skills_routes;
pub mod server_system_rest;
pub mod server_system_routes;
pub mod server_types;
pub mod server_vault_routes;
pub mod task_workspace_bridge;
pub mod templates;
#[cfg(any(test, feature = "test-hooks"))]
pub mod test_hooks;
pub mod websocket_server;
pub mod workspace_event_json;
pub mod workspace_routes;
pub mod workspace_runtime_bridge;
