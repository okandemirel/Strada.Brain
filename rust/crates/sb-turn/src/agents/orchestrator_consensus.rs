//! `orchestrator-consensus.ts`: the second opinion shared by the loop paths.

use crate::agents::orchestrator_intervention_pipeline::deps::UsageHandler;
use std::rc::Rc;

use sb_contracts::agent_core::routing::routing_types::{
    ConsensusResult, ConsensusStrategy, ExecutionPhase, ExecutionTraceSource, OriginalOutput,
    PhaseOutcomeStatus, TaskClassification,
};
use sb_contracts::tasks::types::TaskUsageEvent;
use sb_contracts::{AppError, LocalFuture};
use sb_js::{JsError, JsString, trim_units};
use sb_kernel::agent_core::routing::consensus_manager::{ConsensusManager, VerifyParams};
use sb_log::{Meta, get_logger_safe, redact_sensitive_text};
use sb_rt::start;

use super::orchestrator_supervisor_routing::supervisor::types::SupervisorAssignment;

fn range_error(error: JsError) -> AppError {
    let mut out = AppError::new(error.message);
    out.name = "RangeError".to_owned();
    out
}

/// The two methods of `ConsensusManager` this flow calls.
pub trait Consulting {
    fn should_consult(
        &self,
        confidence: f64,
        task: TaskClassification,
        available_provider_count: f64,
    ) -> ConsensusStrategy;
    fn verify(self: Rc<Self>, params: VerifyParams) -> LocalFuture<'static, ConsensusResult>;
}

impl Consulting for ConsensusManager {
    fn should_consult(
        &self,
        confidence: f64,
        task: TaskClassification,
        available_provider_count: f64,
    ) -> ConsensusStrategy {
        ConsensusManager::should_consult(self, confidence, task, available_provider_count)
    }

    fn verify(self: Rc<Self>, params: VerifyParams) -> LocalFuture<'static, ConsensusResult> {
        Box::pin(ConsensusManager::verify(self, params))
    }
}

/// What `recordExecutionTrace` is handed.
pub struct ConsensusTraceCall<'a> {
    pub chat_id: Option<&'a str>,
    pub identity_key: &'a str,
    pub assignment: &'a SupervisorAssignment,
    pub phase: ExecutionPhase,
    pub source: ExecutionTraceSource,
    pub task: TaskClassification,
    pub reason: &'a str,
}

/// What `recordPhaseOutcome` is handed.
pub struct ConsensusOutcomeCall<'a> {
    pub chat_id: Option<&'a str>,
    pub identity_key: &'a str,
    pub assignment: &'a SupervisorAssignment,
    pub phase: ExecutionPhase,
    pub source: ExecutionTraceSource,
    pub status: PhaseOutcomeStatus,
    pub task: TaskClassification,
    pub reason: JsString,
}

pub struct ConsensusVerificationParams {
    pub consensus_manager: Rc<dyn Consulting>,
    pub available_provider_count: f64,
    pub task_class: TaskClassification,
    pub confidence: f64,
    pub original_output: OriginalOutput,
    pub original_provider_name: String,
    pub prompt: JsString,
    pub review_assignment: Option<SupervisorAssignment>,
    pub chat_id: Option<String>,
    pub identity_key: String,
    /// Label for the warn log on disagreement (e.g. "background").
    pub log_label: Option<String>,
    /// Where the reviewer's spend is booked.
    pub on_usage: Option<UsageHandler>,
    pub record_execution_trace: Rc<dyn Fn(ConsensusTraceCall<'_>)>,
    pub record_phase_outcome: Rc<dyn Fn(ConsensusOutcomeCall<'_>)>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ConsensusVerdict {
    pub agreed: bool,
    pub reasoning: Option<JsString>,
}

/// Runs the consensus verification flow. `None` when no review took place: skipped, no reviewer,
/// or a reviewer that never answered.
///
/// # Errors
///
/// The `RangeError` of the redaction, or the usage sink's error; the caller swallows both.
pub async fn run_consensus_verification(
    params: ConsensusVerificationParams,
) -> Result<Option<ConsensusVerdict>, AppError> {
    let task = params.task_class;
    let count = params.available_provider_count;
    let strategy = params
        .consensus_manager
        .should_consult(params.confidence, task, count);

    if strategy == ConsensusStrategy::Skip || count < 2.0 {
        return Ok(None);
    }
    let Some(assignment) = params.review_assignment else {
        return Ok(None);
    };

    let result = start(params.consensus_manager.verify(VerifyParams {
        original_output: params.original_output,
        original_provider: params.original_provider_name,
        task,
        confidence: params.confidence,
        review_provider: assignment.provider.clone(),
        prompt: params.prompt,
    }))
    .await;

    // Each reviewer call, billed to who SERVED it; an unstamped call is booked to the seat the
    // assignment names.
    for entry in result.usages.iter().flatten() {
        let Some(on_usage) = &params.on_usage else {
            break;
        };
        let model = entry.model.clone().or_else(|| assignment.model_id.clone());
        let served_by = match &entry.provider {
            Some(provider) if *provider != assignment.provider.name() => provider.clone(),
            _ => assignment.provider_name.clone(),
        };
        on_usage(TaskUsageEvent {
            provider: served_by,
            model,
            input_tokens: entry.input_tokens,
            output_tokens: entry.output_tokens,
            cache_creation_input_tokens: entry.cache_creation_input_tokens,
            cache_read_input_tokens: entry.cache_read_input_tokens,
        })?;
    }

    let chat_id = params.chat_id.as_deref();
    let identity_key = params.identity_key.as_str();
    (params.record_execution_trace)(ConsensusTraceCall {
        chat_id,
        identity_key,
        assignment: &assignment,
        phase: ExecutionPhase::ConsensusReview,
        source: ExecutionTraceSource::ConsensusReview,
        task,
        reason: &assignment.reason,
    });

    let outcome = |status, reason| ConsensusOutcomeCall {
        chat_id,
        identity_key,
        assignment: &assignment,
        phase: ExecutionPhase::ConsensusReview,
        source: ExecutionTraceSource::ConsensusReview,
        status,
        task,
        reason,
    };

    // The reviewer never answered: its phase failed, and there is no verdict to act on.
    if let Some(unanswered) = &result.unanswered {
        let error = redact_sensitive_text(&unanswered.error).map_err(range_error)?;
        let reason = JsString::from(format!("Consensus reviewer did not answer: {error}").as_str());
        (params.record_phase_outcome)(outcome(
            PhaseOutcomeStatus::Failed,
            reason.slice(0, Some(500)),
        ));
        return Ok(None);
    }

    let trimmed = result
        .reasoning
        .as_ref()
        .map(|r| JsString::from_units(trim_units(r.units()).to_vec()))
        .filter(|r| !r.is_empty());
    let (status, fallback) = if result.agreed {
        (
            PhaseOutcomeStatus::Approved,
            "Consensus review agreed with the current path.",
        )
    } else {
        (
            PhaseOutcomeStatus::Continued,
            "Consensus review found a disagreement and kept execution open.",
        )
    };
    (params.record_phase_outcome)(outcome(
        status,
        trimmed.unwrap_or_else(|| JsString::from(fallback)),
    ));

    if !result.agreed {
        let logger = get_logger_safe();
        let label = match params.log_label.as_deref() {
            Some(label) if !label.is_empty() => format!("Consensus disagreement ({label})"),
            _ => "Consensus disagreement".to_owned(),
        };
        let mut meta = Meta::new();
        if let Some(chat_id) = chat_id {
            meta.insert("chatId", chat_id);
        }
        meta.insert("strategy", result.strategy.as_str());
        if let Some(reasoning) = &result.reasoning {
            meta.insert("reasoning", reasoning.slice(0, Some(200)));
        }
        logger
            .warn(label.as_str(), Some(meta))
            .map_err(range_error)?;
    }
    Ok(Some(ConsensusVerdict {
        agreed: result.agreed,
        reasoning: result.reasoning,
    }))
}
