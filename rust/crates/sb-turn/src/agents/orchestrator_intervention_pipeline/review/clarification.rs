//! The reviewer's calls: on a repeated loop, and on a draft that asks the person something.

use std::rc::Rc;

use sb_contracts::AppError;
use sb_contracts::agent_core::routing::routing_types::PhaseOutcomeStatus;
use sb_contracts::agents::agent_state::AgentState;
use sb_contracts::agents::providers::provider_core_interface::{
    ConversationMessage, ProviderResponse, UserContent, UserMessage,
};
use sb_js::json::Value;
use sb_js::{JsError, JsString};
use sb_log::{Meta, get_logger};
use sb_providers::agents::orchestrator_phase_telemetry::resolve_served_identity;
use sb_verify::agents::autonomy::clarification_review::{
    CLARIFICATION_REVIEW_SYSTEM_PROMPT, ClarificationEvidenceParams, ClarificationReviewDecision,
    build_clarification_review_request, collect_clarification_review_evidence,
    parse_clarification_review_decision, sanitize_clarification_review_decision,
};
use sb_verify::agents::autonomy::loop_recovery_review::{
    LOOP_RECOVERY_REVIEW_SYSTEM_PROMPT, LoopRecoveryBrief, LoopRecoveryReviewDecision,
    LoopRecoveryReviewOptions, build_loop_recovery_review_request,
    parse_loop_recovery_review_decision, sanitize_loop_recovery_review_decision,
};

use crate::agents::orchestrator_clarification::ClarificationReviewResult;
use crate::agents::orchestrator_intervention_pipeline::InterventionError;
use crate::agents::orchestrator_intervention_pipeline::deps::{
    ExecutionTraceRecord, InterventionDeps, PhaseOutcomeCallParams, PhaseTelemetryRequest,
    UsageHandler,
};
use crate::agents::orchestrator_supervisor_routing::supervisor::types::{
    SupervisorAssignment, SupervisorExecutionStrategy,
};
use crate::text::js;

fn ask(
    reviewer: &SupervisorAssignment,
    system: JsString,
    request: JsString,
) -> sb_rt::Task<Result<ProviderResponse, AppError>> {
    let provider = Rc::clone(&reviewer.provider);
    let messages = vec![ConversationMessage::User(UserMessage {
        content: UserContent::Text(request),
    })];
    sb_rt::start(async move { provider.chat(&system, messages, Vec::new(), None).await })
}

fn record_usage(
    deps: &Rc<dyn InterventionDeps>,
    reviewer: &SupervisorAssignment,
    response: &ProviderResponse,
    handler: Option<&UsageHandler>,
) -> Result<(), AppError> {
    let (provider, model) = resolve_served_identity(
        &reviewer.provider_name,
        reviewer.model_id.as_deref(),
        response.served_by.as_ref(),
    );
    deps.record_auxiliary_usage(
        &provider,
        response.usage.as_ref(),
        handler,
        model.as_deref(),
    )
}

fn warn_failed(
    message: &str,
    chat_id: &str,
    provider: &str,
    error: &AppError,
) -> Result<(), InterventionError> {
    let mut meta = Meta::new();
    meta.insert("chatId", chat_id);
    meta.insert("provider", provider);
    meta.insert("error", error.message.as_str());
    get_logger()?.warn(message, Some(meta))?;
    Ok(())
}

pub struct LoopRecoveryReviewParams {
    pub chat_id: String,
    pub identity_key: String,
    pub brief: LoopRecoveryBrief,
    pub strategy: SupervisorExecutionStrategy,
    pub usage_handler: Option<UsageHandler>,
    pub daemon_mode: bool,
    pub max_recovery_episodes: Option<f64>,
}

fn replan_local(reason: &str) -> LoopRecoveryReviewDecision {
    LoopRecoveryReviewDecision {
        decision: Some(Value::from("replan_local")),
        reason: Some(reason.into()),
        ..LoopRecoveryReviewDecision::default()
    }
}

/// Sends the loop-recovery brief to the reviewer and returns its structured decision.
pub async fn resolve_loop_recovery_review(
    params: LoopRecoveryReviewParams,
    deps: Rc<dyn InterventionDeps>,
) -> Result<LoopRecoveryReviewDecision, InterventionError> {
    let reviewer = params.strategy.reviewer.clone();
    let outcome: Result<_, AppError> = async {
        let request = build_loop_recovery_review_request(
            &params.brief,
            Some(&LoopRecoveryReviewOptions {
                daemon_mode: params.daemon_mode,
                max_recovery_episodes: params.max_recovery_episodes,
            }),
        );
        let response = ask(
            &reviewer,
            LOOP_RECOVERY_REVIEW_SYSTEM_PROMPT.into(),
            request,
        )
        .await?;
        record_usage(&deps, &reviewer, &response, params.usage_handler.as_ref())?;
        Ok(sanitize_loop_recovery_review_decision(
            parse_loop_recovery_review_decision(&response.text).as_ref(),
        )
        .unwrap_or_else(|| replan_local("Loop recovery review returned no usable decision.")))
    }
    .await;

    match outcome {
        Ok(decision) => Ok(decision),
        Err(error) => {
            warn_failed(
                "Loop recovery review provider failed",
                &params.chat_id,
                &reviewer.provider_name,
                &error,
            )?;
            Ok(LoopRecoveryReviewDecision {
                review_unavailable: Some(true),
                ..replan_local("Loop recovery review failed; falling back to local replanning.")
            })
        }
    }
}

pub struct ClarificationReviewParams {
    pub chat_id: String,
    pub identity_key: String,
    pub prompt: JsString,
    pub draft: JsString,
    pub state: AgentState,
    pub touched_files: Option<Vec<String>>,
    pub strategy: Option<SupervisorExecutionStrategy>,
    pub usage_handler: Option<UsageHandler>,
}

fn review_status(decision: Option<&ClarificationReviewDecision>) -> PhaseOutcomeStatus {
    match decision.and_then(|d| d.decision.as_ref()) {
        Some(Value::String(s)) if *s == *"ask_user" || *s == *"blocked" => {
            PhaseOutcomeStatus::Blocked
        }
        Some(Value::String(s)) if *s == *"internal_continue" => PhaseOutcomeStatus::Continued,
        _ => PhaseOutcomeStatus::Approved,
    }
}

/// Asks the reviewer whether a draft's question reaches the person or stays inside.
pub async fn review_clarification(
    params: ClarificationReviewParams,
    deps: Rc<dyn InterventionDeps>,
) -> Result<ClarificationReviewResult, InterventionError> {
    let project_path = deps.project_path().unwrap_or_default();
    let evidence = collect_clarification_review_evidence(&ClarificationEvidenceParams {
        prompt: &params.prompt,
        draft: &params.draft,
        state: &params.state,
        project_path: &project_path,
        touched_files: params.touched_files.as_deref(),
    });
    let reviewer = deps.get_reviewer_assignment(&params.identity_key, params.strategy.as_ref())?;
    let review_task = match &params.strategy {
        Some(strategy) => strategy.task,
        None => deps.classify_task(&params.prompt)?,
    };
    let review_strategy = params
        .strategy
        .clone()
        .unwrap_or_else(|| SupervisorExecutionStrategy {
            task: review_task,
            planner: reviewer.clone(),
            executor: reviewer.clone(),
            reviewer: reviewer.clone(),
            synthesizer: reviewer.clone(),
            uses_multiple_providers: false,
            provider_pinned: false,
        });

    let record = |status: PhaseOutcomeStatus,
                  reason: JsString,
                  telemetry: &PhaseTelemetryRequest<'_>|
     -> Result<(), AppError> {
        let telemetry = deps.build_phase_outcome_telemetry(telemetry)?;
        deps.record_phase_outcome(&PhaseOutcomeCallParams {
            chat_id: &params.chat_id,
            identity_key: &params.identity_key,
            assignment: &reviewer,
            phase: "clarification-review",
            source: "clarification-review",
            status,
            task: review_task,
            reason,
            telemetry,
        })
    };

    let outcome: Result<Result<Option<ClarificationReviewDecision>, JsError>, AppError> = async {
        let system = js!(
            deps.system_prompt(),
            "\n\n",
            CLARIFICATION_REVIEW_SYSTEM_PROMPT,
            deps.build_supervisor_role_prompt(&review_strategy, &reviewer)?
        );
        let request = build_clarification_review_request(&evidence);
        let response = ask(&reviewer, system, request).await?;
        deps.record_execution_trace(&ExecutionTraceRecord {
            chat_id: &params.chat_id,
            identity_key: &params.identity_key,
            assignment: &reviewer,
            phase: "clarification-review",
            source: "clarification-review",
            task: review_task,
        })?;
        record_usage(&deps, &reviewer, &response, params.usage_handler.as_ref())?;
        let decision = match sanitize_clarification_review_decision(
            parse_clarification_review_decision(&response.text).as_ref(),
        ) {
            Ok(decision) => decision,
            Err(error) => return Err(AppError::new(error.message.clone())),
        };
        record(
            review_status(decision.as_ref()),
            decision
                .as_ref()
                .and_then(|d| d.reason.clone())
                .unwrap_or_else(|| "Clarification review completed.".into()),
            &PhaseTelemetryRequest {
                usage: response.usage.as_ref(),
                ..PhaseTelemetryRequest::default()
            },
        )?;
        Ok(Ok(decision))
    }
    .await;

    match outcome {
        Ok(decision) => {
            return Ok(ClarificationReviewResult {
                decision: decision?,
                evidence,
            });
        }
        Err(error) => {
            warn_failed(
                "Clarification review provider failed",
                &params.chat_id,
                &reviewer.provider_name,
                &error,
            )?;
            record(
                PhaseOutcomeStatus::Failed,
                "Clarification review provider failed; falling back to Strada-side decision."
                    .into(),
                &PhaseTelemetryRequest {
                    failure_reason: Some(&params.draft),
                    ..PhaseTelemetryRequest::default()
                },
            )?;
        }
    }

    let decision = if evidence.can_inspect_locally {
        ClarificationReviewDecision {
            decision: Some(Value::from("internal_continue")),
            reason: Some(
                "Strada still has a local inspection path and should continue internally.".into(),
            ),
            recommended_next_action: Some(
                "Inspect local files, logs, tests, or runtime state before asking the user anything else."
                    .into(),
            ),
            ..ClarificationReviewDecision::default()
        }
    } else {
        ClarificationReviewDecision {
            decision: Some(Value::from("blocked")),
            reason: Some(
                "External clarification is still required because no local inspection path remains."
                    .into(),
            ),
            blocking_type: Some(Value::from("missing_external_info")),
            question: Some("Please share the missing external detail needed to continue.".into()),
            ..ClarificationReviewDecision::default()
        }
    };
    Ok(ClarificationReviewResult {
        decision: Some(decision),
        evidence,
    })
}
