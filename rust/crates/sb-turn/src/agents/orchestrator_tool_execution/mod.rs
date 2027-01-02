//! `orchestrator-tool-execution.ts`: what every batch of tool results goes through, in the
//! background loop and the agent loop.

mod failure_text;
mod worker_result;

pub use failure_text::{failure_target, first_meaningful_line};
pub use worker_result::worker_result_from_value;

pub use crate::agents::tool_args_record::summarize_tool_args;

use sb_contracts::AppError;
use sb_contracts::agents::agent_state::AgentPhase;
use sb_contracts::agents::providers::provider_core_interface::{
    ToolCall, ToolResult, input_fields, spread_input,
};
use sb_contracts::agents::supervisor::supervisor_types::{WorkerRunResult, WorkerToolTrace};
use sb_contracts::agents::tools::tool_interface::no_input_error;
use sb_contracts::learning::error_signature::ErrorSignature;
use sb_js::json::{Object, Value};
use sb_js::{JsError, JsString};
use sb_log::{Meta, get_logger_safe};
use sb_verify::agents::autonomy::constants::tracking_field_of_null;
use sb_verify::agents::autonomy::error_recovery::{ErrorAnalysis, ErrorRecoveryEngine};
use sb_verify::agents::autonomy::execution_journal::{ExecutionJournal, ToolBatch};
use sb_verify::agents::autonomy::self_verification::SelfVerification;
use sb_verify::agents::autonomy::strada_conformance::StradaConformanceGuard;
use sb_verify::agents::autonomy::task_planner::TaskPlanner;

use crate::agents::orchestrator_runtime_utils::tools::result_sanitizer::append_to_sanitized_tool_result;

fn range_error(error: JsError) -> AppError {
    let mut out = AppError::new(error.message);
    out.name = "RangeError".to_owned();
    out
}

/// The `TaskPlanner` methods the tracking calls.
pub trait PlanTracking {
    fn track_tool_call(
        &mut self,
        name: &str,
        is_error: bool,
        input: &Object,
        output: &JsString,
        metadata: Option<&Object>,
    );
    fn record_error(&mut self, summary: JsString);
}

/// The `SelfVerification` methods the tracking calls.
pub trait Verifying {
    fn track(&mut self, name: &str, input: &Object, result: &ToolResult) -> Result<(), AppError>;
    fn ingest_worker_result(&mut self, result: &WorkerRunResult);
}

/// The `StradaConformanceGuard` method the tracking calls.
pub trait Conforming {
    fn track_tool_call(
        &mut self,
        name: &str,
        input: &Object,
        is_error: bool,
        content: &JsString,
        metadata: Option<&Object>,
    ) -> Result<(), AppError>;
}

/// The `ErrorRecoveryEngine` method the tracking calls.
pub trait Recovering {
    fn analyze(
        &mut self,
        name: &str,
        result: &ToolResult,
    ) -> Result<Option<ErrorAnalysis>, AppError>;
}

/// `ExecutionJournal.recordToolBatch`.
pub trait BatchJournal {
    fn record_tool_batch(&mut self, batch: &ToolBatch<'_>);
}

impl PlanTracking for TaskPlanner {
    fn track_tool_call(
        &mut self,
        name: &str,
        is_error: bool,
        input: &Object,
        output: &JsString,
        metadata: Option<&Object>,
    ) {
        TaskPlanner::track_tool_call(self, name, is_error, Some(input), Some(output), metadata);
    }

    fn record_error(&mut self, summary: JsString) {
        TaskPlanner::record_error(self, summary);
    }
}

impl Verifying for SelfVerification {
    fn track(&mut self, name: &str, input: &Object, result: &ToolResult) -> Result<(), AppError> {
        SelfVerification::track(self, name, input, result).map_err(range_error)
    }

    fn ingest_worker_result(&mut self, result: &WorkerRunResult) {
        SelfVerification::ingest_worker_result(self, result);
    }
}

impl Conforming for StradaConformanceGuard {
    fn track_tool_call(
        &mut self,
        name: &str,
        input: &Object,
        is_error: bool,
        content: &JsString,
        metadata: Option<&Object>,
    ) -> Result<(), AppError> {
        StradaConformanceGuard::track_tool_call(self, name, input, is_error, content, metadata)
            .map_err(|e| AppError::new(e.to_string()))
    }
}

impl Recovering for ErrorRecoveryEngine {
    fn analyze(
        &mut self,
        name: &str,
        result: &ToolResult,
    ) -> Result<Option<ErrorAnalysis>, AppError> {
        ErrorRecoveryEngine::analyze(self, name, result)
    }
}

impl BatchJournal for ExecutionJournal {
    fn record_tool_batch(&mut self, batch: &ToolBatch<'_>) {
        ExecutionJournal::record_tool_batch(self, batch);
    }
}

/// Worker instrumentation of the background path.
#[derive(Debug, Default)]
pub struct WorkerCollector {
    pub child_worker_results: Vec<WorkerRunResult>,
    pub tool_trace: Vec<WorkerToolTrace>,
}

/// `emitToolResult`.
pub type EmitToolResult =
    dyn Fn(&str, &ToolCall, &ToolResult, Option<&ErrorSignature>) -> Result<(), AppError>;

pub struct ToolTrackingParams<'a> {
    pub chat_id: &'a str,
    pub tool_calls: &'a [ToolCall],
    /// Entries are replaced where error recovery appends its injection.
    pub tool_results: &'a mut [ToolResult],
    pub task_planner: &'a mut dyn PlanTracking,
    pub self_verification: &'a mut dyn Verifying,
    pub strada_conformance: &'a mut dyn Conforming,
    pub error_recovery: &'a mut dyn Recovering,
    pub execution_journal: &'a mut dyn BatchJournal,
    pub agent_phase: AgentPhase,
    pub provider_name: &'a str,
    pub model_id: Option<&'a str>,
    /// The signature is the error-recovery classification of the result, the only thing
    /// error-pattern learning may be fed.
    pub emit_tool_result: &'a EmitToolResult,
    pub worker_collector: Option<&'a mut WorkerCollector>,
    /// Workspace lease id for the tool trace.
    pub workspace_id: Option<&'a str>,
}

fn log_call(chat_id: &str, call: &ToolCall, result: &ToolResult) -> Result<(), AppError> {
    let logger = get_logger_safe();
    let failed = result.is_error == Some(true);
    let target = failure_target(&input_fields(&call.input));
    let base = || {
        let mut meta = Meta::new();
        meta.insert("tool", call.name.value());
        meta.insert("chatId", chat_id);
        if let Some(target) = &target {
            meta.insert("target", target.clone());
        }
        meta
    };

    // Every call, one line.
    let mut meta = base();
    meta.insert("ok", !failed);
    meta.insert("bytes", result.content.len() as f64);
    logger.info("Tool call", Some(meta)).map_err(range_error)?;

    if failed {
        // The file the orchestrator archived from the untruncated result answers "why".
        let mut meta = base();
        meta.insert(
            "detail",
            first_meaningful_line(&result.content).map_err(range_error)?,
        );
        if let Some(archived) = result
            .metadata
            .as_ref()
            .and_then(|m| m.get("archivedFailure"))
            .and_then(Value::as_str)
        {
            meta.insert("archived", archived.clone());
        }
        logger
            .info("Tool failed", Some(meta))
            .map_err(range_error)?;
    }
    Ok(())
}

/// Tracks each result across the autonomy engines, applies error recovery, emits it, and records
/// the batch in the execution journal. A call without its result is not looked at.
///
/// # Errors
///
/// What a collaborator threw; the calls after it are not looked at.
pub fn track_and_record_tool_results(params: ToolTrackingParams<'_>) -> Result<(), AppError> {
    let ToolTrackingParams {
        chat_id,
        tool_calls,
        tool_results,
        task_planner,
        self_verification,
        strada_conformance,
        error_recovery,
        execution_journal,
        agent_phase,
        provider_name,
        model_id,
        emit_tool_result,
        mut worker_collector,
        workspace_id,
    } = params;

    for (i, call) in tool_calls.iter().enumerate() {
        let Some(result) = tool_results.get(i) else {
            // `toolResults[i]!` is undefined and reading its `metadata` throws.
            let mut error =
                AppError::new("Cannot read properties of undefined (reading 'metadata')");
            error.name = "TypeError".to_owned();
            return Err(error);
        };
        let failed = result.is_error == Some(true);
        let delegated = result
            .metadata
            .as_ref()
            .and_then(|m| m.get("workerResult"))
            .and_then(worker_result_from_value);

        log_call(chat_id, call, result)?;

        // Input and output let the planner expand a batch into the writes it made. The step it
        // keeps has the input's entries, a list's and a text's too.
        task_planner.track_tool_call(
            &call.name,
            failed,
            &spread_input(&call.input),
            &result.content,
            result.metadata.as_ref(),
        );
        // The trackers take an object here; no input throws where they read their first field.
        if let Some(field) = tracking_field_of_null(&call.name)
            && let Some(error) = no_input_error(&call.input, field)
        {
            return Err(error);
        }
        self_verification.track(&call.name, &input_fields(&call.input), result)?;
        if let Some(delegated) = delegated {
            self_verification.ingest_worker_result(&delegated);
            if let Some(collector) = worker_collector.as_deref_mut() {
                collector.child_worker_results.push(delegated);
            }
        }
        // The metadata names what a generator wrote, which its input does not.
        strada_conformance.track_tool_call(
            &call.name,
            &input_fields(&call.input),
            failed,
            &result.content,
            result.metadata.as_ref(),
        )?;

        if let Some(collector) = worker_collector.as_deref_mut() {
            collector.tool_trace.push(WorkerToolTrace {
                tool_name: call.name.to_string(),
                tool_call_id: None,
                success: !failed,
                summary: result.content.slice(0, Some(200)),
                timestamp: sb_rt::date_now(),
                workspace_id: workspace_id.map(str::to_owned),
                args: summarize_tool_args(Some(&call.input))
                    .map(|args| JsString::from(args.as_str())),
            });
        }

        let analysis = error_recovery.analyze(&call.name, result)?;
        if let Some(analysis) = &analysis {
            task_planner.record_error(analysis.summary.clone());
            let content = append_to_sanitized_tool_result(
                &result.content,
                &analysis.recovery_injection,
                None,
            )
            .map_err(range_error)?;
            tool_results[i].content = content;
        }

        emit_tool_result(
            chat_id,
            call,
            &tool_results[i],
            analysis.as_ref().and_then(|a| a.signature.as_ref()),
        )?;
    }

    execution_journal.record_tool_batch(&ToolBatch {
        phase: agent_phase,
        tool_calls,
        tool_results,
        provider_name: Some(provider_name),
        model_id,
    });
    Ok(())
}
