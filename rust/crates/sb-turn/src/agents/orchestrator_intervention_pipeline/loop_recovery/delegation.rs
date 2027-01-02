//! The delegate loop recovery runs: its brief, its call and its account.

use sb_contracts::agents::providers::provider_core_interface::ToolCall;
use sb_contracts::agents::supervisor::supervisor_types::{WorkerRunResult, WorkerToolTrace};
use sb_contracts::tasks::types::{TaskProgressKind, TaskProgressSignal, TaskProgressUpdate};
use sb_js::json::{Object, Value};
use sb_js::{DepthGuard, JsString, template_string};
use sb_verify::agents::autonomy::loop_recovery_review::{
    LoopRecoveryBrief, LoopRecoveryReviewDecision, LoopRecoveryReviewOptions,
    build_loop_recovery_review_request,
};
use sb_verify::agents::autonomy::progress_assessment::ProgressAssessment;

use crate::agents::orchestrator_intervention_pipeline::deps::{
    InterventionDeps, ToolExecutionMode, ToolExecutionOptions,
};
use crate::agents::orchestrator_intervention_pipeline::{
    InterventionError, LoopRecoveryAction, LoopRecoveryIntervention,
};
use crate::agents::orchestrator_tool_execution::worker_result_from_value;
use crate::text::{join_filled, js, lower, trim};

use super::state_machine::{LoopRecoveryParams, build_loop_recovery_gate};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DelegationKind {
    Analysis,
    CodeReview,
}

impl DelegationKind {
    pub fn tool_name(self) -> &'static str {
        match self {
            Self::Analysis => "delegate_analysis",
            Self::CodeReview => "delegate_code_review",
        }
    }

    pub fn from_tool_name(name: &str) -> Option<Self> {
        match name {
            "delegate_analysis" => Some(Self::Analysis),
            "delegate_code_review" => Some(Self::CodeReview),
            _ => None,
        }
    }
}

/// The delegate a reviewer's decision names, when it names one.
pub fn selected_delegation(decision: &LoopRecoveryReviewDecision) -> Option<DelegationKind> {
    match &decision.decision {
        Some(Value::String(s)) => DelegationKind::from_tool_name(&s.to_string_lossy()),
        _ => None,
    }
}

pub fn is_novel_loop_recovery_action(
    decision: &LoopRecoveryReviewDecision,
    brief: &LoopRecoveryBrief,
) -> bool {
    let action = decision
        .recommended_next_action
        .as_ref()
        .map(|a| lower(&trim(a)))
        .unwrap_or_default();
    if action.is_empty() {
        return false;
    }
    if brief
        .required_actions
        .iter()
        .any(|item| lower(item) == action)
    {
        return false;
    }
    !brief.recent_tool_summaries.iter().any(|item| {
        let item = lower(item);
        item.units()
            .windows(action.len())
            .any(|window| window == action.units())
    })
}

/// A decision that hands the loop to a delegate.
pub(crate) struct Delegation {
    pub kind: DelegationKind,
    pub decision: LoopRecoveryReviewDecision,
}

impl Delegation {
    fn new(
        kind: DelegationKind,
        reason: JsString,
        recommended_next_action: Option<JsString>,
        delegation_task: JsString,
        summary: JsString,
    ) -> Self {
        Self {
            kind,
            decision: LoopRecoveryReviewDecision {
                decision: Some(Value::from(kind.tool_name())),
                reason: Some(reason),
                recommended_next_action,
                delegation_task: Some(delegation_task),
                summary: Some(summary),
                review_unavailable: None,
            },
        }
    }
}

fn touched_block(touched_files: &[String]) -> JsString {
    let joined = touched_files.join("\n");
    js!(
        "Touched files:\n",
        if joined.is_empty() {
            "(none)"
        } else {
            joined.as_str()
        }
    )
}

/// `label: value`, or nothing when the value is absent or empty.
fn labelled(label: &str, value: Option<&JsString>) -> JsString {
    value
        .filter(|v| !v.is_empty())
        .map(|v| js!(label, v))
        .unwrap_or_default()
}

pub(crate) fn build_progress_assessment_delegation_decision(
    kind: DelegationKind,
    assessment: &ProgressAssessment,
    touched_files: &[String],
) -> Delegation {
    let stuck_reason = js!(
        "Progress assessment marked the worker as stuck (",
        assessment.confidence.as_str(),
        " confidence)."
    );
    let directive = assessment.directive.as_ref().map(trim);
    let present = directive.as_ref().filter(|d| !d.is_empty());
    let reason = match present {
        Some(directive) => js!(stuck_reason, " ", directive).slice(0, Some(220)),
        None => stuck_reason,
    };
    let directive_line = labelled("Progress assessment directive: ", present);
    let (task, summary, none) = if kind == DelegationKind::CodeReview {
        (
            vec![
                JsString::from(
                    "Review the touched files and identify the concrete change needed to break the current analysis loop.",
                ),
                directive_line,
                touched_block(touched_files),
            ],
            "Delegated code review after stuck assessment",
            "Delegated code review after stuck assessment.",
        )
    } else {
        (
            vec![
                JsString::from(
                    "Analyze why the primary worker is repeating analysis/clarification instead of executing tools.",
                ),
                directive_line,
                "Return the next concrete tool-driven action that should happen now.".into(),
            ],
            "Delegated loop analysis after stuck assessment",
            "Delegated loop analysis after stuck assessment.",
        )
    };
    let summary = match present {
        Some(directive) => js!(summary, ": ", directive),
        None => none.into(),
    };
    Delegation::new(kind, reason, directive, join_filled(&task, "\n\n"), summary)
}

pub(crate) fn build_immediate_delegation_decision(
    kind: DelegationKind,
    reason: JsString,
    summary: &str,
    recommended_next_action: &str,
    touched_files: &[String],
) -> Delegation {
    let next = JsString::from(recommended_next_action);
    let suggested = labelled("Suggested next action: ", Some(&next));
    let task = if kind == DelegationKind::CodeReview {
        vec![
            JsString::from(
                "Review the touched files and identify the exact code-level change needed to break the current control loop.",
            ),
            suggested,
            touched_block(touched_files),
        ]
    } else {
        vec![
            JsString::from(
                "Analyze why the current worker is still stuck in a text-only loop and return the exact next tool-backed move.",
            ),
            suggested,
        ]
    };
    Delegation::new(
        kind,
        reason,
        Some(next),
        join_filled(&task, "\n\n"),
        summary.into(),
    )
}

/// Runs the delegate and accounts for it. `None` when the run may not call it.
pub(crate) async fn execute_loop_recovery_delegation(
    params: LoopRecoveryParams,
    deps: std::rc::Rc<dyn InterventionDeps>,
    brief: LoopRecoveryBrief,
    touched_files: Vec<String>,
    delegation: Delegation,
    review_options: Option<LoopRecoveryReviewOptions>,
) -> Result<Option<LoopRecoveryIntervention>, InterventionError> {
    let Delegation { kind, decision } = delegation;
    let tool_name = kind.tool_name();
    if !params
        .available_tool_names
        .as_ref()
        .is_some_and(|names| names.iter().any(|n| n == tool_name))
    {
        return Ok(None);
    }
    let delegation_type = tool_name.trim_start_matches("delegate_");

    let signal = deps.build_structured_progress_signal(
        &params.prompt,
        &params.title,
        TaskProgressSignal {
            kind: TaskProgressKind::Delegation,
            message: js!("Loop recovery delegation: ", tool_name),
            user_summary: None,
            reason: None,
            files: Some(touched_files.clone()),
            tool_names: None,
            delegation_type: Some(delegation_type.to_owned()),
        },
        params.language,
    )?;
    (params.on_progress)(TaskProgressUpdate::Signal(signal))?;

    let delegated_task = decision.delegation_task.clone().unwrap_or_else(|| {
        if kind == DelegationKind::CodeReview {
            js!(
                "Review the touched files and identify why the current verification loop is not closing cleanly.\n",
                touched_block(&touched_files)
            )
        } else {
            js!(
                "Analyze the repeated control loop and identify the missing evidence or verification path.\nFingerprint: ",
                brief.fingerprint,
                "\nVerifier memory: ",
                brief
                    .verifier_summary
                    .clone()
                    .unwrap_or_else(|| "(none)".into())
            )
        }
    });
    let mut input = Object::new();
    input.insert("task", Value::String(delegated_task));
    input.insert(
        "context",
        Value::String(build_loop_recovery_review_request(
            &brief,
            review_options.as_ref(),
        )),
    );
    input.insert("mode", "sync");
    let tool_call = ToolCall {
        id: format!("loop-recovery-{}", deps.random_uuid()).into(),
        name: tool_name.to_owned().into(),
        input: input.into(),
        provider_metadata: None,
    };
    let options = ToolExecutionOptions {
        mode: Some(ToolExecutionMode::Background),
        task_prompt: Some(params.prompt.clone()),
        session_messages: Some(std::rc::Rc::clone(&params.session)),
        on_usage: params.usage_handler.clone(),
        identity_key: Some(params.identity_key.clone()),
        strategy: Some(params.strategy.clone()),
        agent_state: Some(params.state.clone()),
        touched_files: Some(touched_files.clone()),
        workspace_lease: params.workspace_lease.clone(),
        signal: params.parent_run.as_ref().map(|p| p.signal()),
        parent_run: params.parent_run.clone(),
        ..ToolExecutionOptions::default()
    };
    let mut tool_results = sb_rt::start(deps.execute_tool_calls(
        params.chat_id.clone(),
        vec![tool_call.clone()],
        options,
    ))
    .await?;
    let tool_result = if tool_results.is_empty() {
        None
    } else {
        Some(tool_results.swap_remove(0))
    };
    let delegated_worker: Option<WorkerRunResult> = tool_result
        .as_ref()
        .and_then(|r| r.metadata.as_ref())
        .and_then(|m| m.get("workerResult"))
        .and_then(worker_result_from_value);

    if let Some(result) = &tool_result
        && let Some(collector) = &params.worker_collector
    {
        collector.borrow_mut().tool_trace.push(WorkerToolTrace {
            tool_name: tool_call.name.to_string(),
            tool_call_id: None,
            success: !result.is_error.unwrap_or(false),
            summary: result.content.slice(0, Some(200)),
            timestamp: sb_rt::date_now(),
            workspace_id: params.workspace_lease.as_ref().map(|l| l.id()),
            args: None,
        });
    }
    if let Some(worker) = &delegated_worker {
        params
            .self_verification
            .borrow_mut()
            .ingest_worker_result(worker);
        if let Some(collector) = &params.worker_collector {
            collector
                .borrow_mut()
                .child_worker_results
                .push(worker.clone());
        }
    }
    let content = tool_result.as_ref().map(|r| r.content.clone());
    let final_summary = delegated_worker.as_ref().map(|w| w.final_summary.clone());
    let diagnosis = content
        .clone()
        .or_else(|| final_summary.clone())
        .unwrap_or_default();
    {
        let mut journal = params.execution_journal.borrow_mut();
        journal.record_delegated_diagnosis(delegation_type, &diagnosis);
        journal.record_loop_recovery_episode_as(
            &brief.fingerprint,
            &JsString::from(tool_name),
            &decision
                .reason
                .clone()
                .unwrap_or_else(|| "Delegated diagnosis requested.".into()),
        );
    }
    let summary = final_summary.or(content).or(decision.summary.clone());
    Ok(Some(LoopRecoveryIntervention {
        gate: Some(build_loop_recovery_gate(
            &brief,
            &decision,
            summary.as_ref(),
        )),
        summary,
        ..LoopRecoveryIntervention::of(LoopRecoveryAction::Replan)
    }))
}

/// A reply's `decision` as a template literal writes it.
pub(crate) fn decision_text(decision: &Value) -> Result<JsString, InterventionError> {
    Ok(match decision {
        Value::String(s) => s.clone(),
        other => template_string(other, &mut DepthGuard::new(5_000))?.into(),
    })
}
