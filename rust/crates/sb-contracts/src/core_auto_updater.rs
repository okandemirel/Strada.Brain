//! Generated from the TypeScript declarations: a probe of the type closure for `cargo check`.
//! The W1 port of this crate replaces it.

#[derive(Clone)]
pub struct UpdateCheckResult {
    pub available: bool,
    pub current_version: String,
    pub latest_version: Option<String>,
    pub latest_revision: Option<String>,
    pub held_back: Option<String>,
    pub error: Option<String>,
}

#[derive(Clone)]
pub struct LocalRuntimeInspection {
    pub install_root: String,
    pub runtimes: Vec<crate::core_auto_updater::RuntimeProcessInfo>,
    pub matching_runtime: Option<crate::core_auto_updater::RuntimeProcessInfo>,
}

#[derive(Clone)]
pub struct RuntimeProcessInfo {
    pub pid: f64,
    pub cwd: Option<String>,
    pub command: String,
}
