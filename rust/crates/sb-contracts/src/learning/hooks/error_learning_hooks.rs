//! The context declarations of `learning/hooks/error-learning-hooks.ts`.

use sb_js::JsString;
use sb_js::json::Object;

use crate::str_union::str_union;

str_union!(ResolutionDerivation {
    Reported = "reported",
    ObservedSuccess = "observed-success",
});

#[derive(Clone, Debug, PartialEq)]
pub struct ErrorAnalysis {
    pub has_errors: bool,
    pub error_count: f64,
    pub summary: JsString,
    pub recovery_injection: JsString,
    pub learned_solutions: Option<JsString>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ErrorContext {
    pub tool_name: String,
    pub error_output: JsString,
    pub analysis: ErrorAnalysis,
    pub session_id: String,
    pub task_run_id: Option<String>,
    pub user_id: Option<String>,
    /// Epoch milliseconds of the `Date`.
    pub timestamp: f64,
    pub file_path: Option<String>,
    pub metadata: Option<Object>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ResolutionContext {
    pub error_context: ErrorContext,
    pub action: JsString,
    pub success: bool,
    pub resolution_tool: Option<String>,
    pub resolution_time_ms: Option<f64>,
    pub attempts: Option<f64>,
    pub applied_instinct_ids: Option<Vec<String>>,
    pub task_run_id: Option<String>,
    pub correlation_id: Option<String>,
    pub derivation: Option<ResolutionDerivation>,
}
