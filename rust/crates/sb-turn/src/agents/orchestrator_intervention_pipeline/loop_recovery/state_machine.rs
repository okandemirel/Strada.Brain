//! When a loop gate repeats: nothing, another try, a replan, a delegate or a block.

use std::cell::RefCell;
use std::rc::Rc;

use sb_contracts::AppError;
use sb_contracts::agents::agent_state::{AgentState, StepResult};
use sb_contracts::agents::multi::workspace_lease_manager::WorkspaceLease;
use sb_contracts::agents::providers::provider_core_interface::TokenUsage;
use sb_contracts::tasks::types::TaskProgressUpdate;
use sb_contracts::traits::ParentRun;
use sb_goals::tasks::progress_signals::ProgressLanguage;
use sb_js::json::Value;
use sb_js::{JsString, jsre};
use sb_log::{Meta, get_logger, get_logger_safe};
use sb_session::agents::orchestrator_session_manager::SessionRef;
use sb_verify::agents::autonomy::constants::PROGRESS_MUTATION_TOOLS;
use sb_verify::agents::autonomy::control_loop_tracker::{
    AdaptiveCapContext, ControlLoopTracker, compute_adaptive_hard_cap,
};
use sb_verify::agents::autonomy::control_loop_tracker::{
    ControlLoopGateEvent, ControlLoopGateKind,
};
use sb_verify::agents::autonomy::execution_journal::{ExecutionJournal, RecoveryBriefParams};
use sb_verify::agents::autonomy::loop_recovery_review::{
    LoopRecoveryBrief, LoopRecoveryDecisionKind, LoopRecoveryReviewDecision,
    LoopRecoveryReviewOptions,
};
use sb_verify::agents::autonomy::progress_assessment::{
    AssessmentReviewer, BuildBehavioralSnapshotParams, Confidence, RecordAuxiliaryUsage, Verdict,
    build_behavioral_snapshot, build_directive_gate, build_stuck_checkpoint_message,
    run_progress_assessment, stuck_verdict_contradicted_by,
};
use sb_verify::agents::autonomy::self_verification::SelfVerification;

use crate::agents::loop_recovery_delegation::{
    delegation_candidates_in, select_loop_recovery_delegation_tool,
};
use crate::agents::orchestrator_intervention_pipeline::deps::{InterventionDeps, UsageHandler};
use crate::agents::orchestrator_intervention_pipeline::review::clarification::{
    LoopRecoveryReviewParams, resolve_loop_recovery_review,
};
use crate::agents::orchestrator_intervention_pipeline::{
    InterventionError, LoopRecoveryAction, LoopRecoveryIntervention, WorkerRunCollector,
};
use crate::agents::orchestrator_supervisor_routing::supervisor::types::SupervisorExecutionStrategy;
use crate::re::fixed;
use crate::text::{join, js, trim};

use super::delegation::{
    Delegation, DelegationKind, build_immediate_delegation_decision,
    build_progress_assessment_delegation_decision, decision_text, execute_loop_recovery_delegation,
    is_novel_loop_recovery_action, selected_delegation,
};
use super::messages::{build_loop_recovery_checkpoint_message, reason_line};

fixed!(
    ENVIRONMENTAL,
    r"license|activation|credential|unauthori[sz]ed|quota|all providers|not installed|no unity editor",
    "i"
);
fixed!(SUGGESTED_ACTION, r"Suggested action:\s*(.+?)(?:\n|$)", "");
fixed!(REASON_LINE, r"Reason:\s*(.+?)(?:\n|$)", "");

/// What `handleBackgroundLoopRecovery` is handed.
#[derive(Clone)]
pub struct LoopRecoveryParams {
    pub chat_id: String,
    pub identity_key: String,
    pub prompt: JsString,
    pub title: JsString,
    pub language: Option<ProgressLanguage>,
    pub state: AgentState,
    pub strategy: SupervisorExecutionStrategy,
    pub tracker: Rc<RefCell<ControlLoopTracker>>,
    pub execution_journal: Rc<RefCell<ExecutionJournal>>,
    pub kind: ControlLoopGateKind,
    pub reason: Option<JsString>,
    pub gate: Option<JsString>,
    pub iteration: f64,
    pub available_tool_names: Option<Vec<String>>,
    pub self_verification: Rc<RefCell<SelfVerification>>,
    pub usage_handler: Option<UsageHandler>,
    pub on_progress: Rc<dyn Fn(TaskProgressUpdate) -> Result<(), AppError>>,
    pub session: SessionRef,
    pub worker_collector: Option<Rc<RefCell<WorkerRunCollector>>>,
    pub workspace_lease: Option<Rc<dyn WorkspaceLease>>,
    /// The calling run's scope: the delegate is cancelled with it, carved from its budget,
    /// bounded by its clock and recorded as its subtask.
    pub parent_run: Option<Rc<dyn ParentRun>>,
    pub daemon_mode: bool,
    pub max_recovery_episodes: Option<f64>,
    pub progress_assessment_enabled: Option<bool>,
    pub task_started_at_ms: Option<f64>,
}

impl LoopRecoveryParams {
    fn review_options(&self) -> LoopRecoveryReviewOptions {
        LoopRecoveryReviewOptions {
            daemon_mode: self.daemon_mode,
            max_recovery_episodes: self.max_recovery_episodes,
        }
    }

    fn touched_files(&self) -> Vec<String> {
        self.self_verification.borrow().get_state().touched_files
    }

    fn delegation_tool(&self, touched_files: &[String]) -> Option<DelegationKind> {
        select_loop_recovery_delegation_tool(self.available_tool_names.as_deref(), touched_files)
            .and_then(DelegationKind::from_tool_name)
    }

    fn brief(
        &self,
        fingerprint: &str,
        latest_reason: Option<&JsString>,
        touched_files: &[String],
        recovery_episode: u32,
        delegation: Option<DelegationKind>,
    ) -> LoopRecoveryBrief {
        let touched: Vec<JsString> = touched_files.iter().map(|f| f.as_str().into()).collect();
        let available: Vec<JsString> = delegation
            .into_iter()
            .map(|d| d.tool_name().into())
            .collect();
        self.execution_journal
            .borrow()
            .build_recovery_brief(&RecoveryBriefParams {
                fingerprint: &fingerprint.into(),
                latest_reason,
                touched_files: Some(&touched),
                recovery_episode: f64::from(recovery_episode),
                available_delegations: &available,
            })
    }

    fn record_episode(
        &self,
        fingerprint: &str,
        decision: LoopRecoveryDecisionKind,
        summary: &JsString,
    ) {
        self.execution_journal
            .borrow_mut()
            .record_loop_recovery_episode(&fingerprint.into(), decision, summary);
    }

    fn mark_recovery_attempt(&self, fingerprint: &str) -> u32 {
        self.tracker.borrow_mut().mark_recovery_attempt(fingerprint)
    }

    fn record_gate(
        &self,
    ) -> Result<
        Option<sb_verify::agents::autonomy::control_loop_tracker::ControlLoopTrigger>,
        InterventionError,
    > {
        Ok(self
            .tracker
            .borrow_mut()
            .record_gate(ControlLoopGateEvent {
                kind: self.kind,
                reason: self.reason.clone(),
                gate: self.gate.clone(),
                iteration: self.iteration,
            })?)
    }
}

pub fn build_loop_recovery_gate(
    brief: &LoopRecoveryBrief,
    decision: &LoopRecoveryReviewDecision,
    delegated_summary: Option<&JsString>,
) -> JsString {
    let mut lines: Vec<JsString> = vec![
        "[LOOP RECOVERY REQUIRED]".into(),
        JsString::default(),
        js!("Loop fingerprint: ", brief.fingerprint),
        js!("Reason: ", reason_line(brief, decision)),
    ];
    if let Some(summary) = delegated_summary.filter(|s| !s.is_empty()) {
        lines.push(js!("Delegated diagnosis: ", summary));
    }
    if !brief.required_actions.is_empty() {
        lines.push("Required verifier actions:".into());
        for action in brief.required_actions.iter().take(4) {
            lines.push(js!("- ", action));
        }
    }
    if let Some(next) = decision
        .recommended_next_action
        .as_ref()
        .filter(|a| !a.is_empty())
    {
        lines.push(js!("Next action: ", next));
    }
    lines.push("Do not repeat the same fingerprint without materially new evidence.".into());
    join(&lines, "\n")
}

fn should_preserve_blocked_decision_in_daemon_mode(kind: ControlLoopGateKind) -> bool {
    matches!(
        kind,
        ControlLoopGateKind::ClarificationInternalContinue
            | ControlLoopGateKind::VisibilityInternalContinue
            | ControlLoopGateKind::VerifierContinue
    )
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MeasuredProgress {
    pub mutations: usize,
    pub tools: Vec<String>,
}

/// Successful mutations recorded after `since_ms`, by tool name.
pub fn measured_progress_since(step_results: &[StepResult], since_ms: f64) -> MeasuredProgress {
    // `>=`: an edit in the same millisecond as the intervention is after it in the step log.
    let mut tools: Vec<String> = Vec::new();
    let mut mutations = 0;
    for step in step_results {
        if step.success
            && step.timestamp >= since_ms
            && PROGRESS_MUTATION_TOOLS.contains(&step.tool_name.as_str())
        {
            mutations += 1;
            if !tools.contains(&step.tool_name) {
                tools.push(step.tool_name.clone());
            }
        }
    }
    MeasuredProgress { mutations, tools }
}

fn first_group(re: &jsre::RegExp, text: &JsString) -> Result<Option<JsString>, InterventionError> {
    let units = text.units();
    Ok(re.clone().try_exec(units)?.and_then(|m| {
        m.group(units, 1)
            .map(|g| trim(&JsString::from_units(g.to_vec())))
    }))
}

/// The arbiter over every layer that can block: a successful mutation since the previous
/// intervention is progress, and progress is not blocked. The block becomes a replan carrying
/// the same directive.
pub async fn handle_background_loop_recovery(
    mut params: LoopRecoveryParams,
    deps: Rc<dyn InterventionDeps>,
) -> Result<LoopRecoveryIntervention, InterventionError> {
    #[cfg(any(test, feature = "test-hooks"))]
    if let Some(out) = crate::agents::test_hooks::hooks()
        .loop_recovery
        .and_then(|hook| hook(&params))
    {
        return out;
    }
    // It delegates now, with `params.state`: only to a tool the gate runs in that phase.
    params.available_tool_names = delegation_candidates_in(
        params.available_tool_names.as_deref(),
        params.state.phase,
        &|tool, phase| deps.phase_refuses(tool, phase),
    );
    let decision = sb_rt::start(decide_background_loop_recovery(
        params.clone(),
        Rc::clone(&deps),
    ))
    .await?;
    if decision.action == LoopRecoveryAction::None {
        return Ok(decision);
    }
    let since = params.tracker.borrow().last_intervention_at();
    let progress = measured_progress_since(&params.state.step_results, since);
    params.tracker.borrow_mut().note_intervention(None);
    // A block about the world is not a loop verdict, and progress does not argue with it.
    let empty = JsString::default();
    let blocked_message = if decision.action == LoopRecoveryAction::Blocked {
        decision.message.as_ref().unwrap_or(&empty)
    } else {
        &empty
    };
    let environmental = ENVIRONMENTAL.clone().try_test(blocked_message.units())?;
    if decision.action == LoopRecoveryAction::Blocked && progress.mutations > 0 && !environmental {
        let mut meta = Meta::new();
        meta.insert("chatId", params.chat_id.as_str());
        meta.insert("mutations", progress.mutations as f64);
        meta.insert(
            "tools",
            Value::Array(progress.tools.iter().map(|t| t.as_str().into()).collect()),
        );
        get_logger_safe().warn(
            "Block downgraded to replan — measured progress since the last intervention",
            Some(meta),
        )?;
        let message = decision.message.as_ref().unwrap_or(&empty);
        let directive = match first_group(&SUGGESTED_ACTION, message)? {
            Some(directive) => Some(directive),
            None => first_group(&REASON_LINE, message)?,
        };
        let mut gate = js!(
            "[MEASURED PROGRESS] ",
            progress.mutations.to_string(),
            " successful edit(s) since the last intervention (",
            progress.tools.join(", "),
            ") — ",
            "this is not a loop, so the block is withdrawn. Keep going from that work; do not re-analyze it."
        );
        if let Some(directive) = directive.filter(|d| !d.is_empty()) {
            gate = js!(gate, "\n\nRequired next action: ", directive);
        }
        return Ok(LoopRecoveryIntervention {
            gate: Some(gate),
            ..LoopRecoveryIntervention::of(LoopRecoveryAction::Replan)
        });
    }
    Ok(decision)
}

fn blocked(message: JsString) -> LoopRecoveryIntervention {
    LoopRecoveryIntervention {
        message: Some(message),
        ..LoopRecoveryIntervention::of(LoopRecoveryAction::Blocked)
    }
}

fn replan(lines: &[&str]) -> LoopRecoveryIntervention {
    LoopRecoveryIntervention {
        gate: Some(lines.join("\n\n").as_str().into()),
        ..LoopRecoveryIntervention::of(LoopRecoveryAction::Replan)
    }
}

/// The delegated diagnosis of a cap or a stale loop, when the run may still ask for one.
#[allow(clippy::too_many_arguments)]
async fn immediate_delegation(
    params: &LoopRecoveryParams,
    deps: &Rc<dyn InterventionDeps>,
    fingerprint: &str,
    kind: DelegationKind,
    reason: &JsString,
    touched_files: &[String],
    attempt: u32,
    summary: &str,
    next_action: &str,
) -> Result<Option<LoopRecoveryIntervention>, InterventionError> {
    let brief = params.brief(
        fingerprint,
        Some(reason),
        touched_files,
        attempt,
        Some(kind),
    );
    let delegation = build_immediate_delegation_decision(
        kind,
        reason.clone(),
        summary,
        next_action,
        touched_files,
    );
    sb_rt::start(execute_loop_recovery_delegation(
        params.clone(),
        Rc::clone(deps),
        brief,
        touched_files.to_vec(),
        delegation,
        Some(params.review_options()),
    ))
    .await
}

async fn decide_background_loop_recovery(
    params: LoopRecoveryParams,
    deps: Rc<dyn InterventionDeps>,
) -> Result<LoopRecoveryIntervention, InterventionError> {
    // `recordGate` increments the counter, so the count after it is the current one and one.
    let gate_count = params.tracker.borrow().get_consecutive_text_only_gates() + 1;

    let (base_replan, base_block) = {
        let tracker = params.tracker.borrow();
        (tracker.hard_cap_replan(), tracker.hard_cap_block())
    };
    let cap = compute_adaptive_hard_cap(
        base_replan,
        base_block,
        &AdaptiveCapContext {
            phase: params.state.phase.as_str(),
            total_step_count: params.state.step_results.len() as f64,
            has_active_plan: params.state.plan.is_some(),
            failed_approach_count: params.state.failed_approaches.len() as f64,
            reflection_override_count: Some(params.state.reflection_override_count),
        },
    );
    let count = f64::from(gate_count);
    let kind = params.kind.as_str();

    // The two hard caps: the same hand-over, their own fingerprints, texts and endings.
    let at_block = count >= cap.block;
    if at_block || count >= cap.replan {
        let fingerprint = if at_block {
            format!("hard_cap_block:{kind}")
        } else {
            format!("hard_cap_replan:{kind}")
        };
        let touched_files = params.touched_files();
        let tool = params.delegation_tool(&touched_files);
        let attempt = params.mark_recovery_attempt(&fingerprint);
        let (summary, delegated_summary, next_action) = if at_block {
            (
                JsString::from(
                    format!(
                        "Hard cap reached: {gate_count} consecutive text-only gates without any tool execution."
                    )
                    .as_str(),
                ),
                "Hard-cap loop recovery delegated for immediate diagnosis.",
                "Identify the exact tool-backed move required to break the text-only loop now.",
            )
        } else {
            (
                JsString::from(
                    format!("Hard cap replan: {gate_count} consecutive text-only gates.").as_str(),
                ),
                "Hard-cap replan delegated for immediate diagnosis.",
                "Identify the next concrete tool call or code change required to make progress.",
            )
        };
        if let Some(tool) = tool
            && attempt < 2
            && let Some(delegated) = immediate_delegation(
                &params,
                &deps,
                &fingerprint,
                tool,
                &summary,
                &touched_files,
                attempt,
                delegated_summary,
                next_action,
            )
            .await?
        {
            return Ok(delegated);
        }
        if at_block {
            params.record_episode(&fingerprint, LoopRecoveryDecisionKind::Blocked, &summary);
            return Ok(blocked(
                format!(
                    "Blocked checkpoint: The agent has produced {gate_count} consecutive text-only responses without executing any tools. No implementation work has started despite clear required changes. Stopped to avoid wasting further iterations."
                )
                .as_str()
                .into(),
            ));
        }
        params.record_episode(
            &fingerprint,
            if attempt >= 2 {
                LoopRecoveryDecisionKind::Blocked
            } else {
                LoopRecoveryDecisionKind::ReplanLocal
            },
            &summary,
        );
        if attempt >= 2 {
            return Ok(blocked(
                format!(
                    "Blocked checkpoint: After {gate_count} consecutive text-only responses and multiple replan attempts, the agent has not been able to start tool execution. Stopped to prevent infinite loop."
                )
                .as_str()
                .into(),
            ));
        }
        let first = format!(
            "[HARD CAP] You have produced {gate_count} consecutive text-only responses without using any tools."
        );
        return Ok(replan(&[
            &first,
            "STOP analyzing and START implementing immediately. Use your available tools to make concrete progress.",
            "Your next response MUST contain tool calls. Do not generate another text-only response.",
        ]));
    }

    // Free first analysis: record the gate and return.
    if gate_count <= 1 {
        params.record_gate()?;
        return Ok(LoopRecoveryIntervention::of(LoopRecoveryAction::None));
    }

    if params.progress_assessment_enabled != Some(false) {
        // Non-fatal: a failed assessment falls through to the safety net.
        if let Ok(Some(intervention)) = assess_progress(&params, &deps, gate_count).await {
            return Ok(intervention);
        }
    }

    safety_net(params, deps).await
}

/// The assessor's arm: `None` falls through to the safety net.
async fn assess_progress(
    params: &LoopRecoveryParams,
    deps: &Rc<dyn InterventionDeps>,
    gate_count: u32,
) -> Result<Option<LoopRecoveryIntervention>, InterventionError> {
    let touched_for_snapshot = params.touched_files();
    let empty = JsString::default();
    let excerpt = params
        .gate
        .as_ref()
        .or(params.reason.as_ref())
        .unwrap_or(&empty)
        .slice(0, Some(200));
    let snapshot = build_behavioral_snapshot(&BuildBehavioralSnapshotParams {
        prompt: &params.prompt,
        state: &params.state,
        touched_file_count: touched_for_snapshot.len() as f64,
        consecutive_text_only_gates: f64::from(gate_count),
        task_started_at_ms: params.task_started_at_ms.unwrap_or_else(sb_rt::date_now),
        draft_excerpt: &excerpt,
    })?;
    let steps: Vec<(&str, bool)> = params
        .state
        .step_results
        .iter()
        .map(|s| (s.tool_name.as_str(), s.success))
        .collect();
    let contradiction = || {
        stuck_verdict_contradicted_by(
            snapshot.time_since_last_mutation_ms,
            snapshot.mutation_step_count,
            &steps,
        )
    };
    // Measure before asking: a step log that proves progress leaves nothing to ask.
    let already_progressing = contradiction().filter(|e| !e.is_empty());
    if let Some(evidence) = &already_progressing {
        let mut meta = Meta::new();
        meta.insert("chatId", params.chat_id.as_str());
        meta.insert("evidence", evidence.as_str());
        get_logger()?.debug(
            "Progress assessment skipped — the step log shows progress",
            Some(meta),
        )?;
    }
    let assessment = if already_progressing.is_some() {
        None
    } else {
        let reviewer = AssessmentReviewer {
            provider: Rc::clone(&params.strategy.reviewer.provider),
            provider_name: params.strategy.reviewer.provider_name.clone(),
            model_id: params.strategy.reviewer.model_id.clone(),
        };
        let recorder = Rc::clone(deps);
        let handler = params.usage_handler.clone();
        let record: RecordAuxiliaryUsage = Box::new(
            move |provider: &str, usage: Option<&TokenUsage>, model: Option<&str>| {
                recorder.record_auxiliary_usage(provider, usage, handler.as_ref(), model)
            },
        );
        let snapshot = snapshot.clone();
        sb_rt::start(async move { run_progress_assessment(&snapshot, &reviewer, &record).await })
            .await
    };

    let Some(assessment) = assessment else {
        return Ok(None);
    };
    if assessment.verdict == Verdict::Progressing {
        // Record the gate: when the safety net fires, the assessment is not trusted.
        let trigger = params.record_gate()?;
        if let Some(trigger) = trigger.filter(|t| t.reason == "stale_analysis_loop") {
            let touched_files = params.touched_files();
            let tool = params.delegation_tool(&touched_files);
            let stale = params.mark_recovery_attempt(&trigger.fingerprint);
            let count = trigger.same_fingerprint_count;
            let summary = JsString::from(
                format!(
                    "Stale analysis override: progress assessment said \"progressing\" but {count} consecutive text-only gates detected."
                )
                .as_str(),
            );
            if let Some(tool) = tool
                && stale < 2
                && let Some(delegated) = immediate_delegation(
                    params,
                    deps,
                    &trigger.fingerprint,
                    tool,
                    &summary,
                    &touched_files,
                    stale,
                    "Stale-analysis override delegated for immediate diagnosis.",
                    "Identify the exact missing tool execution path and break the loop now.",
                )
                .await?
            {
                return Ok(Some(delegated));
            }
            params.record_episode(
                &trigger.fingerprint,
                if stale >= 2 {
                    LoopRecoveryDecisionKind::Blocked
                } else {
                    LoopRecoveryDecisionKind::ReplanLocal
                },
                &summary,
            );
            if stale >= 2 {
                return Ok(Some(blocked(
                    format!(
                        "Blocked checkpoint: Despite claiming progress, the agent has produced {count} consecutive text-only responses without any tool execution. Stopped to prevent infinite loop."
                    )
                    .as_str()
                    .into(),
                )));
            }
            return Ok(Some(replan(&[
                "[STALE ANALYSIS OVERRIDE] Progress assessment said 'progressing' but you have NOT used any tools.",
                "STOP analyzing and START implementing. Use your available tools to make concrete progress.",
                "Your next response MUST contain tool calls.",
            ])));
        }
        // Inspection-only loop: many reads, no writes.
        if snapshot.inspection_step_count >= 8 && snapshot.mutation_step_count == 0 {
            let first = format!(
                "[INSPECTION-ONLY LOOP OVERRIDE] You have executed {} inspection tools (file_read, grep_search) but ZERO mutation tools (file_write, file_edit, bash).",
                snapshot.inspection_step_count
            );
            return Ok(Some(replan(&[
                &first,
                "You are stuck in a read-only analysis loop. STOP reading more files.",
                "Your next response MUST contain a mutation tool call: file_write, file_edit, or bash.",
                "If you have enough context to act, ACT NOW. If you truly cannot proceed, use ask_user.",
            ])));
        }
        return Ok(Some(LoopRecoveryIntervention::of(LoopRecoveryAction::None)));
    }
    if assessment.confidence == Confidence::Low {
        return Ok(None);
    }
    // The step log outranks the verdict.
    if let Some(contradiction) = contradiction().filter(|c| !c.is_empty()) {
        let mut meta = Meta::new();
        meta.insert("chatId", params.chat_id.as_str());
        meta.insert("confidence", assessment.confidence.as_str());
        meta.insert("contradiction", contradiction.as_str());
        get_logger()?.info(
            "Progress assessment 'stuck' vetoed by the step log",
            Some(meta),
        )?;
        return Ok(None);
    }
    // Stuck: act without recording the gate.
    let fingerprint = format!("progress_assessment_stuck:{}", params.kind.as_str());
    let touched_files = params.touched_files();
    let tool = params.delegation_tool(&touched_files);
    let attempt = params.mark_recovery_attempt(&fingerprint);
    let most = params.max_recovery_episodes.unwrap_or(5.0);
    let hard_block = if most.is_nan() { most } else { most.max(2.0) };
    let directive = assessment.directive.clone().unwrap_or_default();
    let summary = trim(&js!(
        "Progress assessment: ",
        assessment.verdict.as_str(),
        " (",
        assessment.confidence.as_str(),
        "). ",
        directive
    ));
    if f64::from(attempt) >= hard_block {
        params.record_episode(&fingerprint, LoopRecoveryDecisionKind::Blocked, &summary);
        let touched: Vec<JsString> = touched_files.iter().map(|f| f.as_str().into()).collect();
        return Ok(Some(blocked(build_stuck_checkpoint_message(
            &params.prompt,
            &assessment,
            &touched,
        )?)));
    }
    if let Some(tool) = tool {
        let brief = params.brief(
            &fingerprint,
            Some(&summary),
            &touched_files,
            attempt,
            Some(tool),
        );
        let delegation: Delegation =
            build_progress_assessment_delegation_decision(tool, &assessment, &touched_files);
        let delegated = sb_rt::start(execute_loop_recovery_delegation(
            params.clone(),
            Rc::clone(deps),
            brief,
            touched_files.clone(),
            delegation,
            None,
        ))
        .await?;
        if delegated.is_some() {
            return Ok(delegated);
        }
    }
    params.record_episode(
        &fingerprint,
        LoopRecoveryDecisionKind::ReplanLocal,
        &summary,
    );
    Ok(Some(LoopRecoveryIntervention {
        gate: Some(build_directive_gate(&assessment)),
        ..LoopRecoveryIntervention::of(LoopRecoveryAction::Replan)
    }))
}

/// The tracker's own thresholds, then the reviewer's judgement.
async fn safety_net(
    params: LoopRecoveryParams,
    deps: Rc<dyn InterventionDeps>,
) -> Result<LoopRecoveryIntervention, InterventionError> {
    let touched_files = params.touched_files();
    let tool = params.delegation_tool(&touched_files);
    let Some(trigger) = params.record_gate()? else {
        return Ok(LoopRecoveryIntervention::of(LoopRecoveryAction::None));
    };

    if trigger.reason == "stale_analysis_loop" {
        let stale = params.mark_recovery_attempt(&trigger.fingerprint);
        let message = JsString::from(
            format!(
                "Blocked checkpoint: The agent has been generating analysis/clarification text without executing any tools for {} consecutive turns. No implementation work has started despite clear required changes.",
                trigger.same_fingerprint_count
            )
            .as_str(),
        );
        if let Some(tool) = tool
            && stale < 2
            && let Some(delegated) = immediate_delegation(
                &params,
                &deps,
                &trigger.fingerprint,
                tool,
                &message,
                &touched_files,
                stale,
                "Stale-analysis recovery delegated for immediate diagnosis.",
                "Identify the missing tool execution path and break the text-only loop now.",
            )
            .await?
        {
            return Ok(delegated);
        }
        params.record_episode(
            &trigger.fingerprint,
            if stale >= 2 {
                LoopRecoveryDecisionKind::Blocked
            } else {
                LoopRecoveryDecisionKind::ReplanLocal
            },
            &message,
        );
        if stale >= 2 {
            let brief = params.brief(
                &trigger.fingerprint,
                trigger.latest_reason.as_ref(),
                &touched_files,
                stale,
                None,
            );
            let decision = LoopRecoveryReviewDecision {
                decision: Some(Value::from("blocked")),
                reason: Some(message),
                ..LoopRecoveryReviewDecision::default()
            };
            return Ok(blocked(build_loop_recovery_checkpoint_message(
                &params.prompt,
                &brief,
                &decision,
                &touched_files,
            )?));
        }
        return Ok(replan(&[
            "[STALE ANALYSIS DETECTED] You have been generating text-only analysis without using any tools.",
            "STOP analyzing and START implementing. Use your available tools (file_read, file_write, shell, etc.) to make concrete progress.",
            "Do not generate another analysis response. Execute tool calls in your next response.",
        ]));
    }

    let brief = params.brief(
        &trigger.fingerprint,
        trigger.latest_reason.as_ref(),
        &touched_files,
        trigger.recovery_episode + 1,
        tool,
    );
    let review = sb_rt::start(resolve_loop_recovery_review(
        LoopRecoveryReviewParams {
            chat_id: params.chat_id.clone(),
            identity_key: params.identity_key.clone(),
            brief: brief.clone(),
            strategy: params.strategy.clone(),
            usage_handler: params.usage_handler.clone(),
            daemon_mode: params.daemon_mode,
            max_recovery_episodes: params.max_recovery_episodes,
        },
        Rc::clone(&deps),
    ))
    .await?;
    let attempt = params.mark_recovery_attempt(&trigger.fingerprint);

    let kind_value = |kind: LoopRecoveryDecisionKind| Some(Value::from(kind.as_str()));
    let is = |d: &LoopRecoveryReviewDecision, kind: LoopRecoveryDecisionKind| matches!(&d.decision, Some(Value::String(s)) if *s == *kind.as_str());
    let mut decision = review.clone();
    if attempt >= 2 {
        decision = LoopRecoveryReviewDecision {
            decision: kind_value(LoopRecoveryDecisionKind::Blocked),
            reason: review.reason.clone().or_else(|| {
                Some("Repeated control-loop recovery attempts did not produce a clean path.".into())
            }),
            summary: review.summary.clone(),
            ..LoopRecoveryReviewDecision::default()
        };
    } else if let Some(tool) = tool.filter(|_| attempt >= 1) {
        decision.decision = Some(Value::from(tool.tool_name()));
    } else if is(&review, LoopRecoveryDecisionKind::ContinueLocal)
        && !is_novel_loop_recovery_action(&review, &brief)
    {
        decision.decision = kind_value(LoopRecoveryDecisionKind::ReplanLocal);
        decision.reason = review.reason.clone().or_else(|| {
            Some(
                "Suggested next action was not materially different from the repeated loop.".into(),
            )
        });
    }

    if let Some(delegate) = selected_delegation(&decision) {
        let delegated = sb_rt::start(execute_loop_recovery_delegation(
            params.clone(),
            Rc::clone(&deps),
            brief.clone(),
            touched_files.clone(),
            Delegation {
                kind: delegate,
                decision: decision.clone(),
            },
            Some(params.review_options()),
        ))
        .await?;
        if let Some(delegated) = delegated {
            return Ok(delegated);
        }
        decision.decision = kind_value(LoopRecoveryDecisionKind::ReplanLocal);
        decision.reason = decision.reason.or_else(|| {
            Some(
                "Delegation was requested but not available; falling back to local replanning."
                    .into(),
            )
        });
    }

    let recorded = match decision.decision.as_ref() {
        None | Some(Value::Null | Value::Undefined) => "replan_local".into(),
        Some(value) => decision_text(value)?,
    };
    let summary = decision
        .reason
        .clone()
        .unwrap_or_else(|| "Loop recovery requested a different path.".into());
    params
        .execution_journal
        .borrow_mut()
        .record_loop_recovery_episode_as(&brief.fingerprint, &recorded, &summary);

    // Daemon mode turns "blocked" into a replan until the episodes are spent.
    if is(&decision, LoopRecoveryDecisionKind::Blocked)
        && params.daemon_mode
        && brief.recovery_episode < params.max_recovery_episodes.unwrap_or(5.0)
        && !should_preserve_blocked_decision_in_daemon_mode(params.kind)
    {
        let reason = decision.reason.clone().unwrap_or_else(|| "blocked".into());
        decision.decision = kind_value(LoopRecoveryDecisionKind::ReplanLocal);
        decision.reason = Some(js!(reason, " [daemon override: converting to replan]"));
    }

    if is(&decision, LoopRecoveryDecisionKind::Blocked) {
        return Ok(blocked(build_loop_recovery_checkpoint_message(
            &params.prompt,
            &brief,
            &decision,
            &touched_files,
        )?));
    }
    let gate = build_loop_recovery_gate(&brief, &decision, None);
    if is(&decision, LoopRecoveryDecisionKind::ContinueLocal) {
        return Ok(LoopRecoveryIntervention {
            gate: Some(gate),
            ..LoopRecoveryIntervention::of(LoopRecoveryAction::Continue)
        });
    }
    Ok(LoopRecoveryIntervention {
        gate: Some(gate),
        review_unavailable: decision.review_unavailable,
        ..LoopRecoveryIntervention::of(LoopRecoveryAction::Replan)
    })
}
