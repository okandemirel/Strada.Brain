//! Usage, traces and provider health.

use sb_contracts::AppError;
use sb_contracts::agent_core::routing::routing_types::TaskClassification;
use sb_contracts::agents::providers::provider_core_interface::{ProviderServedBy, TokenUsage};
use sb_rt::CancelReason;
use sb_turn::agents::orchestrator_supervisor_routing::supervisor::types::SupervisorAssignment;

#[derive(Clone)]
pub struct RecordExecutionTraceParams {
    pub chat_id: Option<String>,
    pub identity_key: String,
    pub assignment: SupervisorAssignment,
    /// "planning", "executing", "reflecting" or "replanning".
    pub phase: &'static str,
    pub task: TaskClassification,
    pub task_run_id: Option<String>,
}

/// The health half of the verdict input after a provider failure.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct FailureVerdictContribution {
    /// The task token's reason if it aborted because of this failure.
    pub task_cancel_reason: Option<CancelReason>,
}

pub trait AccountingPort {
    fn record_execution_trace(&self, params: RecordExecutionTraceParams) -> Result<(), AppError>;

    /// Records a served call, which debits it from the run's Budget. `model_id` is the model
    /// that served it.
    fn record_provider_usage(
        &self,
        provider_name: &str,
        usage: Option<&TokenUsage>,
        model_id: Option<&str>,
    ) -> Result<(), AppError>;

    /// Which chain member served the turn.
    fn note_served_by(&self, _served_by: Option<&ProviderServedBy>) -> Result<(), AppError> {
        Ok(())
    }

    /// Records a thrown or empty reply in the health tracker and answers what it means for the
    /// verdict.
    fn classify_failure_for_verdict(
        &self,
        provider: &str,
    ) -> Result<FailureVerdictContribution, AppError>;

    /// A real success clears the failure run.
    fn record_health_success(&self, provider: &str) -> Result<(), AppError>;
}
