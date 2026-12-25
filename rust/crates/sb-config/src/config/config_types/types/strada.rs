//! The Strada packages and the Unity bridge.

#[derive(Clone, Debug, Default, PartialEq)]
pub struct FrameworkSyncConfig {
    pub boot_sync: Option<bool>,
    pub watch_enabled: Option<bool>,
    pub watch_debounce_ms: Option<f64>,
    pub git_fallback_enabled: Option<bool>,
    pub git_cache_dir: Option<String>,
    pub git_cache_max_age_ms: Option<f64>,
    pub max_drift_score: Option<f64>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct StradaDependencyConfig {
    pub core_repo_url: String,
    pub modules_repo_url: String,
    pub mcp_repo_url: String,
    pub mcp_path: Option<String>,
    /// `STRADA_MCP_ALLOW_PROJECT_LOCAL`: load a copy that lives inside the Unity project.
    pub mcp_allow_project_local: Option<bool>,
    /// `STRADA_CORE_PATH`: an upstream checkout, read before the sibling one.
    pub core_path: Option<String>,
    pub modules_path: Option<String>,
    pub unity_bridge_port: f64,
    pub unity_bridge_auto_connect: bool,
    pub unity_bridge_timeout: f64,
    pub unity_editor_path: Option<String>,
    pub script_execute_enabled: bool,
    pub reflection_invoke_enabled: bool,
    /// No environment variable sets it; `loadConfig` leaves it unset.
    pub framework_sync: Option<FrameworkSyncConfig>,
}
