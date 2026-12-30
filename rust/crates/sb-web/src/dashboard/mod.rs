//! `dashboard/`: the data side of the portal. See `RECORD-W10-WEB2.md`.

pub mod canvas_routes;
pub mod canvas_storage;
pub mod episode_goal_roots;
pub mod json_body;
pub mod learning_workspace_bridge;
pub mod monitor_bridge;
pub mod monitor_lifecycle;
pub mod monitor_read_scope;
pub mod monitor_routes;
pub mod project_history_routes;
pub mod route_segment;
pub mod server_types;
pub mod server_vault_routes;
pub mod task_workspace_bridge;
#[cfg(any(test, feature = "test-hooks"))]
pub mod test_hooks;
pub mod workspace_event_json;
pub mod workspace_routes;
pub mod workspace_runtime_bridge;
