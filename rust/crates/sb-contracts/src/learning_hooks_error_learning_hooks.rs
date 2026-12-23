//! Generated from the TypeScript declarations: a probe of the type closure for `cargo check`.
//! The W1 port of this crate replaces it.

#[derive(Clone)]
pub struct ErrorContext {
    pub tool_name: String,
    pub error_output: String,
    pub analysis: crate::learning_hooks_error_learning_hooks::ErrorAnalysis,
    pub session_id: String,
    pub task_run_id: Option<String>,
    pub user_id: Option<String>,
    pub timestamp: f64,
    pub file_path: Option<String>,
    pub metadata: Option<sb_js::json::Object>,
}

#[derive(Clone)]
pub enum ResolutionContextDerivation {
    Reported,
    ObservedSuccess,
}

#[derive(Clone)]
pub struct ResolutionContext {
    pub error_context: crate::learning_hooks_error_learning_hooks::ErrorContext,
    pub action: String,
    pub success: bool,
    pub resolution_tool: Option<String>,
    pub resolution_time_ms: Option<f64>,
    pub attempts: Option<f64>,
    pub applied_instinct_ids: Option<Vec<String>>,
    pub task_run_id: Option<String>,
    pub correlation_id: Option<String>,
    pub derivation: Option<crate::learning_hooks_error_learning_hooks::ResolutionContextDerivation>,
}

#[derive(Clone)]
pub struct ErrorAnalysis {
    pub has_errors: bool,
    pub error_count: f64,
    pub summary: String,
    pub recovery_injection: String,
    pub learned_solutions: Option<String>,
}
