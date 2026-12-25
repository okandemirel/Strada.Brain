//! The result declarations of `core/auto-updater.ts`.

#[derive(Clone, Debug, PartialEq)]
pub struct UpdateCheckResult {
    pub available: bool,
    pub current_version: String,
    pub latest_version: Option<String>,
    /// Absent and `null` differ in the source.
    pub latest_revision: Option<Option<String>>,
    pub held_back: Option<String>,
    pub error: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct RuntimeProcessInfo {
    pub pid: f64,
    pub cwd: Option<String>,
    pub command: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct LocalRuntimeInspection {
    pub install_root: String,
    pub runtimes: Vec<RuntimeProcessInfo>,
    pub matching_runtime: Option<RuntimeProcessInfo>,
}
