//! `agents/orchestrator-loop-shared.ts`: the steps the background and interactive loops share.

use crate::agents::orchestrator_intervention_pipeline::deps::UsageHandler;
use std::rc::Rc;

use sb_config::config::config_types::ConsensusMode;
use sb_contracts::agent_core::routing::routing_types::{
    ExecutionPhase, PhaseOutcomeStatus, PhaseOutcomeTelemetry, TaskClassification, TaskCriticality,
    TaskType, VerifierDecision,
};
use sb_contracts::agent_core::routing::routing_types::{OriginalOutput, OriginalToolCall};
use sb_contracts::agents::agent_state::AgentState;
use sb_contracts::agents::providers::provider_core_interface::{
    ProviderCapabilities, TokenUsage, ToolCall, ToolResult, input_fields,
};
use sb_contracts::{AppError, LocalFuture};
use sb_js::JsString;
use sb_js::json::{Object, Value};
use sb_kernel::agent_core::engine::phase_write_access::PhaseCallSplit;
use sb_kernel::agent_core::routing::confidence_estimator::{
    AgentStateRef, ConfidenceEstimator, EstimateContext,
};
use sb_kernel::agent_core::routing::task_classifier::TaskClassifier;
use sb_log::{Meta, get_logger_safe};
use sb_session::agents::memory_refresher::{
    MemoryRefresher, RefreshReason, RefreshResult, ShouldRefreshResult,
};
use sb_session::agents::message::{Message, object};
use sb_session::agents::orchestrator_session_manager::SessionRef;
use sb_session::agents::orchestrator_session_manager_task_turn::push_system_turn;

use crate::text::js;

use super::orchestrator_consensus::{
    ConsensusOutcomeCall, ConsensusTraceCall, ConsensusVerdict, ConsensusVerificationParams,
    Consulting, run_consensus_verification,
};
use super::orchestrator_supervisor_routing::supervisor::types::{
    SupervisorAssignment, SupervisorExecutionStrategy,
};

/// The first sentence of a prompt, the intent acknowledgement's fallback.
pub fn first_clause(prompt: &JsString) -> JsString {
    let trimmed = sb_js::trim_units(prompt.units());
    let cut = trimmed
        .iter()
        .position(|&u| b".!?\n".iter().any(|&c| u == u16::from(c)));
    let clause = sb_js::trim_units(cut.map_or(trimmed, |at| &trimmed[..at]));
    if clause.is_empty() {
        "Working on your request.".into()
    } else {
        JsString::from_units(clause[..clause.len().min(120)].to_vec())
    }
}

/// A call as the session's assistant turn holds it.
pub fn tool_call_value(call: &ToolCall) -> Value {
    let mut out = object([
        ("id", call.id.clone()),
        ("name", call.name.value()),
        ("input", call.input.clone()),
    ]);
    if let Some(metadata) = &call.provider_metadata {
        out.insert("providerMetadata", Value::Object(metadata.clone()));
    }
    Value::Object(out)
}

fn tool_result_block(id: &Value, content: JsString, is_error: Option<bool>) -> Value {
    Value::Object(object([
        ("type", "tool_result".into()),
        ("tool_use_id", id.clone()),
        ("content", Value::String(content)),
        ("is_error", is_error.map_or(Value::Undefined, Value::Bool)),
    ]))
}

/// One `tool_result` block per call: its real result when there is one, else the failure.
fn tool_results_or_failure(
    tool_calls: &[ToolCall],
    tool_results: &[ToolResult],
    reason: &str,
) -> Vec<Value> {
    tool_calls
        .iter()
        .map(
            |call| match tool_results.iter().find(|r| r.tool_call_id == call.id) {
                Some(result) => {
                    tool_result_block(&call.id, result.content.clone(), result.is_error)
                }
                None => {
                    tool_result_block(&call.id, js!("Tool execution failed: ", reason), Some(true))
                }
            },
        )
        .collect()
}

/// `trackAndRecordToolResults` with the caller's tracking parameters: the chat, the calls that
/// ran and their results, which error recovery may rewrite.
pub type TrackToolResults =
    Box<dyn FnOnce(&str, &[ToolCall], &mut [ToolResult]) -> Result<(), AppError>>;

/// `executeToolCalls`, bound to the caller's options.
pub type RunToolCalls = Box<
    dyn FnOnce(String, Vec<ToolCall>) -> LocalFuture<'static, Result<Vec<ToolResult>, AppError>>,
>;

pub struct ExecuteAndTrackToolsParams {
    pub chat_id: String,
    pub response_text: JsString,
    /// The calls that run. Only these are executed and tracked.
    pub tool_calls: Vec<ToolCall>,
    /// The model turn's calls as the spine split them by phase, when it did: the assistant turn
    /// carries every call the model made, and a refused one is answered by its refusal.
    pub split: Option<PhaseCallSplit>,
    pub session: SessionRef,
    pub execute_tool_calls: RunToolCalls,
    pub track: TrackToolResults,
}

/// Pushes the assistant turn, runs the calls and tracks them.
pub async fn execute_and_track_tools(
    params: ExecuteAndTrackToolsParams,
) -> Result<Vec<ToolResult>, AppError> {
    let ExecuteAndTrackToolsParams {
        chat_id,
        response_text,
        tool_calls,
        split,
        session,
        execute_tool_calls,
        track,
    } = params;
    let as_made = split
        .as_ref()
        .map_or_else(|| tool_calls.clone(), |s| s.as_made.clone());

    // Every call the model made.
    session.borrow_mut().messages.push(Rc::new(object([
        ("role", "assistant".into()),
        ("content", Value::String(response_text)),
        (
            "tool_calls",
            Value::Array(as_made.iter().map(tool_call_value).collect()),
        ),
    ])));

    let mut tool_results = None;
    // A turn whose every call was refused runs and tracks nothing.
    let outcome = async {
        let results: &mut Vec<ToolResult> = tool_results.insert(if tool_calls.is_empty() {
            Vec::new()
        } else {
            sb_rt::start(execute_tool_calls(chat_id.clone(), tool_calls.clone())).await?
        });
        if !tool_calls.is_empty() {
            track(&chat_id, &tool_calls, results)?;
        }
        Ok::<(), AppError>(())
    }
    .await;

    if let Err(error) = outcome {
        // The tool_use turn is already in a session that persists: answer every call id, then
        // let the caller see the failure.
        let mut answered = tool_results.unwrap_or_default();
        answered.extend(split.into_iter().flat_map(|s| s.refusals));
        let content = tool_results_or_failure(&as_made, &answered, &error.message);
        session.borrow_mut().messages.push(Rc::new(object([
            ("role", "user".into()),
            ("content", Value::Array(content)),
        ])));
        return Err(error);
    }

    Ok(tool_results.unwrap_or_default())
}

/// What a refresh asks of the memory refresher.
pub trait Refreshing {
    fn should_refresh(
        &self,
        iteration: f64,
        recent_context: JsString,
        chat_id: String,
    ) -> LocalFuture<'static, Result<ShouldRefreshResult, AppError>>;

    fn refresh(
        &self,
        query: JsString,
        chat_id: String,
        reason: RefreshReason,
        iteration: f64,
        cosine_distance: Option<f64>,
    ) -> LocalFuture<'static, Result<RefreshResult, AppError>>;
}

impl Refreshing for Rc<MemoryRefresher> {
    fn should_refresh(
        &self,
        iteration: f64,
        recent_context: JsString,
        chat_id: String,
    ) -> LocalFuture<'static, Result<ShouldRefreshResult, AppError>> {
        let this = Rc::clone(self);
        Box::pin(async move {
            MemoryRefresher::should_refresh(&this, iteration, &recent_context, &chat_id)
                .await
                .map_err(|e| AppError::new(e.to_string()))
        })
    }

    fn refresh(
        &self,
        query: JsString,
        chat_id: String,
        reason: RefreshReason,
        iteration: f64,
        cosine_distance: Option<f64>,
    ) -> LocalFuture<'static, Result<RefreshResult, AppError>> {
        let this = Rc::clone(self);
        Box::pin(async move {
            MemoryRefresher::refresh(
                &this,
                query,
                chat_id,
                Some(reason),
                Some(iteration),
                cosine_distance,
                None,
            )
            .await
            .map_err(|e| AppError::new(e.to_string()))
        })
    }
}

/// What the caller does with newly injected instinct ids.
pub type NewInstinctIds = Box<dyn FnOnce(&[String]) -> Result<(), AppError>>;

pub struct RefreshMemoryParams {
    pub memory_refresher: Option<Rc<dyn Refreshing>>,
    pub iteration: f64,
    /// Interactive: read from the session. Background: the task prompt.
    pub query_context: JsString,
    pub chat_id: String,
    pub agent_state: AgentState,
    /// Interactive only: told the instinct ids a re-retrieval brought.
    pub on_new_instinct_ids: Option<NewInstinctIds>,
}

#[derive(Clone)]
pub struct RefreshMemoryResult {
    pub agent_state: AgentState,
    /// What the refresh recalled that the run was never shown.
    pub recalled: Option<JsString>,
}

/// Bound for what one refresh adds to the history.
const RECALLED_MAX_CHARS: usize = 12_000;
/// Bound for the insights a run carries after repeated refreshes.
const MAX_LEARNED_INSIGHTS: usize = 20;
const RECALL_TRUNCATION_MARKER: &str = "\n[… recalled context truncated …]\n";

/// The recalled memory and code context as one block, its head and tail kept over the bound.
fn recalled_block(memory: Option<&JsString>, rag: Option<&JsString>) -> Option<JsString> {
    let memory = memory
        .filter(|m| !m.is_empty())
        .map(|m| js!("## Relevant Memory\n", m.clone()))
        .unwrap_or_default();
    let parts: Vec<JsString> = [memory, rag.cloned().unwrap_or_default()]
        .into_iter()
        .filter(|part| !sb_js::trim_units(part.units()).is_empty())
        .collect();
    if parts.is_empty() {
        return None;
    }
    let mut block: Vec<u16> = "## Recalled during this task\n\n".encode_utf16().collect();
    for (i, part) in parts.iter().enumerate() {
        if i > 0 {
            block.extend([u16::from(b'\n'); 2]);
        }
        block.extend_from_slice(part.units());
    }
    if block.len() <= RECALLED_MAX_CHARS {
        return Some(JsString::from_units(block));
    }
    let marker: Vec<u16> = RECALL_TRUNCATION_MARKER.encode_utf16().collect();
    let budget = RECALLED_MAX_CHARS - marker.len();
    let head = budget / 2;
    let mut out = block[..head].to_vec();
    out.extend(marker);
    out.extend_from_slice(&block[block.len() - (budget - head)..]);
    Some(JsString::from_units(out))
}

/// Runs the refresher when it triggers. A failure is logged and swallowed.
pub async fn refresh_memory_if_needed(params: RefreshMemoryParams) -> RefreshMemoryResult {
    let RefreshMemoryParams {
        memory_refresher,
        iteration,
        query_context,
        chat_id,
        mut agent_state,
        on_new_instinct_ids,
    } = params;
    let mut recalled = None;

    let Some(refresher) = memory_refresher else {
        return RefreshMemoryResult {
            agent_state,
            recalled,
        };
    };

    let outcome = async {
        let check = sb_rt::start(refresher.should_refresh(
            iteration,
            query_context.clone(),
            chat_id.clone(),
        ))
        .await?;
        if !check.should {
            return Ok(());
        }
        let refreshed = sb_rt::start(refresher.refresh(
            query_context,
            chat_id,
            check.reason,
            iteration,
            check.cosine_distance,
        ))
        .await?;
        if !refreshed.triggered {
            return Ok(());
        }
        recalled = recalled_block(
            refreshed.new_memory_context.as_ref(),
            refreshed.new_rag_context.as_ref(),
        );
        if let Some(insights) = refreshed.new_insights.filter(|i| !i.is_empty()) {
            let mut merged: Vec<JsString> = Vec::new();
            for insight in agent_state.learned_insights.iter().chain(&insights) {
                if !merged.contains(insight) {
                    merged.push(insight.clone());
                }
            }
            merged.drain(..merged.len().saturating_sub(MAX_LEARNED_INSIGHTS));
            agent_state.learned_insights = merged;
        }
        if let (Some(ids), Some(on_new)) = (
            refreshed.new_instinct_ids.filter(|i| !i.is_empty()),
            on_new_instinct_ids,
        ) {
            on_new(&ids)?;
        }
        Ok::<(), AppError>(())
    }
    .await;

    if let Err(error) = outcome {
        let mut meta = Meta::new();
        meta.insert("error", error.message.as_str());
        let _ = get_logger_safe().warn("Memory re-retrieval failed", Some(meta));
    }

    RefreshMemoryResult {
        agent_state,
        recalled,
    }
}

/// The classifier's two questions.
pub trait Classifying {
    fn classify(&self, prompt: &JsString) -> TaskClassification;
    fn classify_tool_call(&self, name: &str, input: &Object) -> TaskClassification;
}

impl Classifying for TaskClassifier {
    fn classify(&self, prompt: &JsString) -> TaskClassification {
        TaskClassifier::classify(self, &prompt.to_string_lossy())
    }

    fn classify_tool_call(&self, name: &str, _input: &Object) -> TaskClassification {
        TaskClassifier::classify_tool_call(self, name)
    }
}

pub trait Estimating {
    fn estimate(&self, context: &EstimateContext<'_>) -> f64;
}

impl Estimating for ConfidenceEstimator {
    fn estimate(&self, context: &EstimateContext<'_>) -> f64 {
        ConfidenceEstimator::estimate(self, context)
    }
}

pub type ResolveConsensusReviewAssignment = Box<
    dyn Fn(
        &SupervisorAssignment,
        &SupervisorAssignment,
        &str,
    ) -> Result<Option<SupervisorAssignment>, AppError>,
>;

/// The inputs of consensus verification, from the loop's context.
pub struct ConsensusContext {
    pub consensus_manager: Option<Rc<dyn Consulting>>,
    /// `consensusManager.mode`.
    pub consensus_mode: ConsensusMode,
    pub confidence_estimator: Option<Rc<dyn Estimating>>,
    /// `providerManager.listAvailable().length`.
    pub available_provider_count: Box<dyn Fn() -> Result<f64, AppError>>,
    pub task_classifier: Rc<dyn Classifying>,
    pub prompt: JsString,
    pub response_text: JsString,
    pub tool_calls: Vec<ToolCall>,
    pub current_assignment: SupervisorAssignment,
    pub current_provider_capabilities: Option<ProviderCapabilities>,
    pub agent_state: AgentState,
    pub execution_strategy: SupervisorExecutionStrategy,
    pub identity_key: String,
    pub chat_id: String,
    pub log_label: Option<String>,
    /// Where the reviewer's spend is booked.
    pub on_usage: Option<UsageHandler>,
    pub resolve_consensus_review_assignment: ResolveConsensusReviewAssignment,
    pub record_execution_trace: Rc<dyn Fn(ConsensusTraceCall<'_>)>,
    pub record_phase_outcome: Rc<dyn Fn(ConsensusOutcomeCall<'_>)>,
}

/// What a tool turn is reviewed as: the first call that ran which the classifier rates
/// critical. Only under a mode the owner turned on by name.
fn critical_tool_turn_class(ctx: &ConsensusContext) -> Option<TaskClassification> {
    if !matches!(
        ctx.consensus_mode,
        ConsensusMode::Always | ConsensusMode::CriticalOnly
    ) {
        return None;
    }
    ctx.tool_calls.iter().find_map(|call| {
        let class = ctx
            .task_classifier
            .classify_tool_call(&call.name, &input_fields(&call.input));
        (class.criticality == TaskCriticality::Critical
            || class.r#type == TaskType::DestructiveOperation)
            .then_some(class)
    })
}

/// Classifies the step, estimates confidence and runs consensus verification. A failure is
/// logged and swallowed.
pub async fn run_consensus_if_available(ctx: ConsensusContext) -> Option<ConsensusVerdict> {
    let manager = ctx.consensus_manager.clone()?;
    let estimator = ctx.confidence_estimator.clone()?;

    let outcome: Result<Option<ConsensusVerdict>, AppError> = async {
        let task_class = if ctx.tool_calls.is_empty() {
            Some(ctx.task_classifier.classify(&ctx.prompt))
        } else {
            critical_tool_turn_class(&ctx)
        };
        let Some(task_class) = task_class else {
            return Ok(None);
        };
        let confidence = estimator.estimate(&EstimateContext {
            task: task_class,
            provider_name: &ctx.current_assignment.provider_name,
            provider_capabilities: ctx.current_provider_capabilities.as_ref(),
            agent_state: AgentStateRef {
                consecutive_errors: ctx.agent_state.consecutive_errors,
                step_results: &ctx.agent_state.step_results,
            },
            response_length: ctx.response_text.len() as f64,
        });
        let available_provider_count = (ctx.available_provider_count)()?;
        let review_assignment = (ctx.resolve_consensus_review_assignment)(
            &ctx.execution_strategy.reviewer,
            &ctx.current_assignment,
            &ctx.identity_key,
        )?;
        sb_rt::start(run_consensus_verification(ConsensusVerificationParams {
            consensus_manager: manager,
            available_provider_count,
            task_class,
            confidence,
            original_output: OriginalOutput {
                text: Some(ctx.response_text.clone()),
                tool_calls: Some(
                    ctx.tool_calls
                        .iter()
                        .map(|call| OriginalToolCall {
                            name: call.name.as_str().into(),
                            input: call.input.clone(),
                        })
                        .collect(),
                ),
            },
            original_provider_name: ctx.current_assignment.provider_name.clone(),
            prompt: ctx.prompt.clone(),
            review_assignment,
            chat_id: Some(ctx.chat_id.clone()),
            identity_key: ctx.identity_key.clone(),
            log_label: ctx.log_label.clone(),
            on_usage: ctx.on_usage.clone(),
            record_execution_trace: Rc::clone(&ctx.record_execution_trace),
            record_phase_outcome: Rc::clone(&ctx.record_phase_outcome),
        }))
        .await
    }
    .await;

    outcome.unwrap_or_else(|error| {
        let mut meta = Meta::new();
        meta.insert("error", error.message.as_str());
        let _ = get_logger_safe().warn("Consensus verification failed", Some(meta));
        None
    })
}

/// What the handlers report of a phase.
#[derive(Clone)]
pub struct RecordPhaseOutcomeParams {
    pub chat_id: String,
    pub identity_key: String,
    pub assignment: SupervisorAssignment,
    pub phase: ExecutionPhase,
    pub status: PhaseOutcomeStatus,
    pub task: TaskClassification,
    pub reason: Option<JsString>,
    pub telemetry: Option<PhaseOutcomeTelemetry>,
    /// The run stopped to wait for the owner.
    pub awaits_owner: Option<bool>,
}

/// A boundary that stops for the owner: a plan to approve, a question, a blocker.
pub fn waits_on_owner(kind: &str) -> bool {
    matches!(kind, "plan_review" | "blocked" | "ask_user")
}

#[derive(Clone, Copy, Default)]
pub struct BuildPhaseOutcomeTelemetryParams<'a> {
    pub state: Option<&'a AgentState>,
    pub usage: Option<&'a TokenUsage>,
    pub verifier_decision: Option<VerifierDecision>,
    pub failure_reason: Option<&'a JsString>,
}

/// The gate injected when a provider stops at `max_tokens` and the loop goes on.
pub const MAX_TOKENS_CONTINUATION_GATE: &str = "Your previous response was cut off due to output length limits. Continue exactly where you left off.";

/// Appends the assistant's response, if any, and a continuation gate as a system turn.
pub fn push_continuation_messages(
    response_text: Option<&JsString>,
    messages: &mut Vec<Message>,
    gate: &JsString,
) {
    if let Some(text) = response_text.filter(|t| !t.is_empty()) {
        messages.push(Rc::new(object([
            ("role", "assistant".into()),
            ("content", Value::String(text.clone())),
        ])));
    }
    push_system_turn(messages, Value::String(gate.clone()));
}
