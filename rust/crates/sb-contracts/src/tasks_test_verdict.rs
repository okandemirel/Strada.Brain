//! Generated from the TypeScript declarations: a probe of the type closure for `cargo check`.
//! The W1 port of this crate replaces it.

#[derive(Clone)]
pub struct TaskTestVerdict {
    pub tests_green: Option<bool>,
    pub detail: String,
    pub unfiltered: Option<bool>,
    pub failed_tests: Option<Vec<String>>,
    pub failed_tests_omitted: Option<f64>,
    pub asset_sourcing_blind: Option<String>,
    pub run_integrity: Option<crate::tasks_test_verdict::TaskRunIntegrity>,
}

#[derive(Clone)]
pub enum TaskRunIntegritySource {
    Spine,
    LegacyStamp,
}

#[derive(Clone)]
pub struct TaskRunIntegrity {
    pub infrastructure_errors: Option<f64>,
    pub terminal_keys: Vec<crate::agents_autonomy_terminal_key::TerminalKey>,
    pub worst: crate::agents_autonomy_terminal_key::TerminalKey,
    pub source: crate::tasks_test_verdict::TaskRunIntegritySource,
    pub worker_models: Vec<String>,
    pub nodes: Option<f64>,
    pub unverified_nodes: Option<f64>,
}
