//! The verifier pipeline as the chain runs it.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use sb_contracts::AppError;
use sb_contracts::agents::agent_state::AgentState;
use sb_js::JsString;
use sb_js::json::Value;
use sb_log::{Meta, get_logger};
use sb_verify::agents::autonomy::completion_review::ReviewLogEntry;
use sb_verify::agents::autonomy::constants::is_verification_tool_name;
use sb_verify::agents::autonomy::self_verification::SelfVerification;
use sb_verify::agents::autonomy::strada_conformance::StradaConformanceGuard;
use sb_verify::agents::autonomy::verifier_pipeline::{
    ReviewTask, VerifierPipelineDecision, VerifierPipelineParams, VerifierPipelinePlan,
    VerifierPipelineResult, is_terminal_failure_report, plan_verifier_pipeline,
};
use sb_verify::agents::autonomy::visibility_boundary::{
    InteractionBoundaryDecision, InteractionBoundaryDecisionKind, InteractionBoundaryInput,
    decide_interaction_boundary,
};
use sb_verify::agents::autonomy::visibility_review::{
    VisibilityReviewDecisionKind, build_visibility_review_gate, should_run_visibility_review,
};
use sb_verify::agents::prompt_targets::should_defer_raw_boundary_for_direct_target;

use crate::agents::orchestrator_clarification::can_inspect_locally;
use crate::agents::orchestrator_intervention_pipeline::deps::{
    InterventionDeps, RuntimeArtifactEvaluation, UsageHandler, VisibilityReviewParams,
};
use crate::agents::orchestrator_intervention_pipeline::{
    InterventionError, VerifierIntervention, VerifierInterventionKind,
};
use crate::agents::orchestrator_supervisor_routing::supervisor::types::SupervisorExecutionStrategy;
use crate::re::fixed;
use crate::text::units;

fixed!(GATE_TAG, r"^\[([A-Z0-9 .]+)\]", "");
fixed!(GATE_TAG_PREFIX, r"^\[[A-Z0-9 .]+\]\s*", "u");

thread_local! {
    /// Visibility reviews that returned no usable verdict, process-wide.
    static VISIBILITY_REVIEW_UNAVAILABLE: Cell<u64> = const { Cell::new(0) };
}

/// Start the process-wide count again.
#[cfg(any(test, feature = "test-hooks"))]
pub fn reset_visibility_review_unavailable() {
    VISIBILITY_REVIEW_UNAVAILABLE.set(0);
}

fn count_unavailable() -> f64 {
    VISIBILITY_REVIEW_UNAVAILABLE.set(VISIBILITY_REVIEW_UNAVAILABLE.get() + 1);
    VISIBILITY_REVIEW_UNAVAILABLE.get() as f64
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ExecutionMode {
    Interactive,
    Background,
}

pub struct VerifierInterventionParams {
    pub chat_id: String,
    pub identity_key: String,
    pub execution_mode: ExecutionMode,
    pub prompt: JsString,
    pub state: AgentState,
    pub draft: Option<JsString>,
    pub self_verification: Rc<RefCell<SelfVerification>>,
    pub strada_conformance: Rc<StradaConformanceGuard>,
    pub strategy: SupervisorExecutionStrategy,
    pub task_started_at_ms: f64,
    pub available_tool_names: Option<Vec<String>>,
    pub usage_handler: Option<UsageHandler>,
}

fn log_gate(gate: &str) -> Result<(), InterventionError> {
    let text = units(gate);
    let tag = GATE_TAG
        .clone()
        .try_exec(&text)?
        .and_then(|m| m.group(&text, 1).map(String::from_utf16_lossy))
        .unwrap_or_else(|| "untagged".to_owned());
    let mut re = GATE_TAG_PREFIX.clone();
    let stripped = match re.try_exec(&text)? {
        Some(found) => found
            .get(0)
            .map_or_else(|| text.clone(), |(_, end)| text[end..].to_vec()),
        None => text.clone(),
    };
    let detail = stripped
        .split(|&u| u == u16::from(b'\n'))
        .find(|line| !sb_js::trim_units(line).is_empty())
        .map(|line| Value::String(JsString::from_units(line[..line.len().min(200)].to_vec())));
    let mut meta = Meta::new();
    meta.insert("gate", tag);
    meta.insert("detail", detail.unwrap_or(Value::Undefined));
    get_logger()?.info("Conformance gate raised", Some(meta))?;
    Ok(())
}

/// The boundary decision's `internal_continue` with a gate, past the direct-target exception.
fn kept_internal<'a>(
    boundary: &'a InteractionBoundaryDecision,
    prompt: &JsString,
    plan: &VerifierPipelinePlan,
    has_compilable_changes: bool,
) -> Result<Option<&'a str>, InterventionError> {
    if boundary.kind != InteractionBoundaryDecisionKind::InternalContinue {
        return Ok(None);
    }
    let Some(gate) = boundary.gate.as_deref().filter(|g| !g.is_empty()) else {
        return Ok(None);
    };
    let deferred = should_defer_raw_boundary_for_direct_target(
        prompt,
        plan.evidence.touched_files.len(),
        has_compilable_changes,
    )?;
    Ok((!deferred).then_some(gate))
}

fn result_of(
    plan: &VerifierPipelinePlan,
    decision: VerifierPipelineDecision,
    gate: Option<JsString>,
    summary: String,
) -> VerifierPipelineResult {
    VerifierPipelineResult {
        decision,
        gate,
        summary,
        checks: plan.checks.clone(),
        evidence: plan.evidence.clone(),
        review_decision: None,
        stage_results: None,
    }
}

/// What the visibility review gate reads of the run.
struct VisibilityGate {
    params: Rc<VerifierInterventionParams>,
    deps: Rc<dyn InterventionDeps>,
    plan: Rc<VerifierPipelinePlan>,
    boundary: InteractionBoundaryDecision,
    can_inspect_locally: bool,
}

impl VisibilityGate {
    async fn run(self) -> Result<Option<VerifierIntervention>, InterventionError> {
        let Self {
            params,
            deps,
            plan,
            boundary,
            can_inspect_locally,
        } = self;
        if params.execution_mode != ExecutionMode::Background
            || boundary.kind != InteractionBoundaryDecisionKind::FinalAnswer
        {
            return Ok(None);
        }
        let draft = boundary
            .visible_text
            .clone()
            .or_else(|| params.draft.clone())
            .unwrap_or_default();
        if !should_run_visibility_review(
            &draft,
            &plan.evidence,
            &ReviewTask::from(params.strategy.task),
        ) {
            return Ok(None);
        }

        let outcome: Result<Option<VerifierIntervention>, AppError> = async {
            let review = sb_rt::start(deps.run_visibility_review(VisibilityReviewParams {
                chat_id: params.chat_id.clone(),
                identity_key: params.identity_key.clone(),
                prompt: params.prompt.clone(),
                draft,
                evidence: plan.evidence.clone(),
                task: params.strategy.task,
                strategy: params.strategy.clone(),
                can_inspect_locally,
                usage_handler: params.usage_handler.clone(),
            }))
            .await?;

            let decision = review.decision.as_ref();
            match decision.and_then(|d| d.decision) {
                None => {
                    // The deterministic boundary stands, but not silently.
                    let count = count_unavailable();
                    let mut meta = Meta::new();
                    meta.insert("chatId", params.chat_id.as_str());
                    meta.insert("provider", params.strategy.reviewer.provider_name.as_str());
                    meta.insert("unavailableCount", count);
                    logger()?
                        .warn(
                            "Visibility review gave no usable decision; keeping the deterministic boundary result",
                            Some(meta),
                        )
                        .map_err(|e| AppError::new(e.message.clone()))?;
                    return Ok(None);
                }
                Some(VisibilityReviewDecisionKind::InternalContinue) => {}
                Some(_) => return Ok(None),
            }

            let gate = build_visibility_review_gate(decision, &plan.evidence);
            let reason = decision.and_then(|d| d.reason.clone());
            deps.record_runtime_artifact_evaluation(&RuntimeArtifactEvaluation {
                chat_id: &params.chat_id,
                task_run_id: deps.get_task_run_id(),
                decision: "continue",
                summary: reason
                    .clone()
                    .unwrap_or_else(|| "Visibility review kept the draft internal.".into()),
                failure_reason: params.draft.clone(),
            })?;
            let summary = reason.map_or_else(
                || "Visibility review kept the draft internal.".to_owned(),
                |r| r.to_string_lossy(),
            );
            Ok(Some(VerifierIntervention {
                kind: VerifierInterventionKind::Continue,
                gate: Some(gate.clone()),
                result: result_of(
                    &plan,
                    VerifierPipelineDecision::Continue,
                    Some(gate),
                    summary,
                ),
            }))
        }
        .await;

        match outcome {
            Ok(intervention) => Ok(intervention),
            Err(error) => {
                let count = count_unavailable();
                let mut meta = Meta::new();
                meta.insert("chatId", params.chat_id.as_str());
                meta.insert("provider", params.strategy.reviewer.provider_name.as_str());
                meta.insert("error", error.message.as_str());
                meta.insert("unavailableCount", count);
                get_logger()?.warn("Visibility review provider failed", Some(meta))?;
                Ok(None)
            }
        }
    }
}

fn logger() -> Result<&'static sb_log::Logger, AppError> {
    get_logger().map_err(|e| AppError::new(e.to_string()))
}

/// Plans the checks, reads the interaction boundary, and answers approve, continue or replan.
pub async fn resolve_verifier_intervention(
    params: VerifierInterventionParams,
    deps: Rc<dyn InterventionDeps>,
) -> Result<VerifierIntervention, InterventionError> {
    #[cfg(any(test, feature = "test-hooks"))]
    if let Some(out) = crate::agents::test_hooks::hooks()
        .verifier
        .and_then(|hook| hook(&params))
    {
        return out;
    }
    let params = Rc::new(params);
    let verification_state = params.self_verification.borrow().get_state();
    let log_entries: Vec<ReviewLogEntry> = deps
        .get_log_ring_buffer()
        .iter()
        .map(ReviewLogEntry::from)
        .collect();
    let needs_verification = params.self_verification.borrow().needs_verification();
    let build_verification_gate = if needs_verification {
        Some(params.self_verification.borrow_mut().get_prompt()?)
    } else {
        None
    };
    // The conformance rules sweep the tree; read it first. On failure `get_prompt` measures
    // for itself.
    let preparing = Rc::clone(&params.strada_conformance).prepare();
    let prepared = sb_rt::start(async move { preparing.await.map_err(|_| ()) });
    sb_rt::start(async move {
        let _ = prepared.await;
    })
    .await;
    let conformance_gate = params.strada_conformance.get_prompt()?;
    if let Some(gate) = &conformance_gate {
        // The gate's text goes to the model and nowhere else: log which rule fired, and on what.
        log_gate(gate)?;
    }
    let tools = params.available_tool_names.as_deref();
    let has_explicit_verify_tools =
        tools.is_some_and(|names| names.iter().any(|t| is_verification_tool_name(t)));
    let build_tools_available = if verification_state.has_compilable_changes {
        has_explicit_verify_tools
    } else {
        tools.is_none_or(|names| {
            has_explicit_verify_tools || names.iter().any(|t| t == "shell_exec")
        })
    };
    let draft = params.draft.clone().unwrap_or_default();
    let task = ReviewTask::from(params.strategy.task);
    let conformance_gate = conformance_gate.map(|g| JsString::from(g.as_str()));
    let project_path = deps.project_path();
    let tools_root = deps.tools_root();
    let plan = Rc::new(plan_verifier_pipeline(&VerifierPipelineParams {
        prompt: &params.prompt,
        draft: &draft,
        state: &params.state,
        task: &task,
        verification_state: &verification_state,
        build_verification_gate: build_verification_gate.as_ref(),
        conformance_gate: conformance_gate.as_ref(),
        log_entries: &log_entries,
        chat_id: &params.chat_id,
        task_started_at_ms: params.task_started_at_ms,
        build_tools_available: Some(build_tools_available),
        available_tool_names: tools,
        project_path: project_path.as_deref(),
        tools_root: tools_root.as_ref(),
    })?);
    let empty = JsString::default();
    let inspect = |deps: &Rc<dyn InterventionDeps>| {
        can_inspect_locally(
            &deps.clarification_context(),
            &params.prompt,
            params.strategy.task,
            params.available_tool_names.as_deref().unwrap_or_default(),
        )
    };
    let boundary = decide_interaction_boundary(&InteractionBoundaryInput {
        prompt: &params.prompt,
        worker_draft: &draft,
        visible_draft: &empty,
        task: &task,
        evidence: &plan.evidence,
        can_inspect_locally: inspect(&deps)?,
        terminal_failure_reported: is_terminal_failure_report(Some(&draft), false)?,
        available_tool_names: tools,
    })?;
    if let Some(gate) = kept_internal(
        &boundary,
        &params.prompt,
        &plan,
        verification_state.has_compilable_changes,
    )? {
        let summary = "The current draft still deflects execution back to the user.";
        deps.record_runtime_artifact_evaluation(&RuntimeArtifactEvaluation {
            chat_id: &params.chat_id,
            task_run_id: deps.get_task_run_id(),
            decision: "continue",
            summary: summary.into(),
            failure_reason: params.draft.clone(),
        })?;
        let gate = Some(JsString::from(gate));
        return Ok(VerifierIntervention {
            kind: VerifierInterventionKind::Continue,
            gate: gate.clone(),
            result: result_of(
                &plan,
                VerifierPipelineDecision::Continue,
                gate,
                summary.to_owned(),
            ),
        });
    }

    let can_inspect = inspect(&deps)?;

    if plan.initial_decision == VerifierPipelineDecision::Approve {
        let visibility = VisibilityGate {
            params: Rc::clone(&params),
            deps: Rc::clone(&deps),
            plan: Rc::clone(&plan),
            boundary,
            can_inspect_locally: can_inspect,
        };
        if let Some(intervention) = sb_rt::start(visibility.run()).await? {
            return Ok(intervention);
        }
    }
    deps.record_runtime_artifact_evaluation(&RuntimeArtifactEvaluation {
        chat_id: &params.chat_id,
        task_run_id: deps.get_task_run_id(),
        decision: plan.initial_decision.as_str(),
        summary: plan.summary.as_str().into(),
        failure_reason: params.draft.clone(),
    })?;
    Ok(VerifierIntervention {
        kind: match plan.initial_decision {
            VerifierPipelineDecision::Replan => VerifierInterventionKind::Replan,
            VerifierPipelineDecision::Continue => VerifierInterventionKind::Continue,
            VerifierPipelineDecision::Approve => VerifierInterventionKind::Approve,
        },
        gate: plan.gate.clone(),
        result: result_of(
            &plan,
            plan.initial_decision,
            plan.gate.clone(),
            plan.summary.clone(),
        ),
    })
}
