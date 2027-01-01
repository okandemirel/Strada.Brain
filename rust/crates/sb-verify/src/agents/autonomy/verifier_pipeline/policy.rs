//! The verdict: the checks in order, then what the run does next.

use std::cell::RefCell;

use sb_js::{JsError, JsString};

use super::checks;
use super::draft_language::{WORK_TASK_TYPES, draft_claims_work_done};
use super::evidence::{
    VerifierCheck, VerifierName, VerifierPipelineDecision, VerifierPipelineEvidence,
    VerifierPipelineParams, VerifierPipelinePlan, collect_verifier_pipeline_evidence,
};
use super::run_ledger::{RunMap, count_ask, run_key};
use crate::agents::autonomy::completion_review::{
    completion_omits_named_deliverables, draft_leaves_open_investigations,
    should_run_completion_review,
};
use crate::agents::autonomy::verifier_pipeline_unverifiable::{
    UnverifiableExitParams, decide_unverifiable_exit, measure_verification_tooling,
    record_unverified_notice, unverifiable_failure_check,
};

/// How many times the no-work gate asks before the run is failed as "reported, not done".
const MAX_NO_WORK_EVIDENCE_GATES: u32 = 2;
/// A failure report with no attempt behind it is asked to try once; then it stands.
const MAX_ZERO_ATTEMPT_FAILURE_GATES: u32 = 1;

thread_local! {
    static ZERO_ATTEMPT_FAILURE_GATES: RefCell<RunMap<u32>> = const { RefCell::new(RunMap::new()) };
    static NO_WORK_GATE_EMISSIONS: RefCell<RunMap<u32>> = const { RefCell::new(RunMap::new()) };
}

/// Forget every run's gate counts.
#[cfg(any(test, feature = "test-hooks"))]
pub fn reset_no_work_evidence_gates() {
    crate::agents::autonomy::verifier_pipeline_unverifiable::reset_unverifiable_state();
    ZERO_ATTEMPT_FAILURE_GATES.with_borrow_mut(RunMap::clear);
    checks::UNPAID_DEBT_GATE_EMISSIONS.with_borrow_mut(RunMap::clear);
    NO_WORK_GATE_EMISSIONS.with_borrow_mut(RunMap::clear);
}

/// The plan, and the notice the run's final answer carries: set only by a verdict that lets the
/// run end with the unverifiable-failure exit open, cleared by every other verdict.
pub fn plan_verifier_pipeline(
    params: &VerifierPipelineParams<'_>,
) -> Result<VerifierPipelinePlan, JsError> {
    let plan = plan_checks(params)?;
    record_unverified_notice(
        &run_key(params.chat_id, params.task_started_at_ms),
        plan.evidence
            .unverifiable_decision
            .as_ref()
            .filter(|_| plan.initial_decision == VerifierPipelineDecision::Approve)
            .and_then(|d| d.notice.as_ref()),
    );
    #[cfg(any(test, feature = "test-hooks"))]
    observed::push(&plan);
    Ok(plan)
}

/// Every plan made, for a test that reads the decision tables (`vi.mock(..., { spy: true })` in
/// the original's tests). Never in a product build.
#[cfg(any(test, feature = "test-hooks"))]
pub mod observed {
    use std::cell::RefCell;

    use super::VerifierPipelinePlan;

    thread_local! {
        static PLANS: RefCell<Option<Vec<VerifierPipelinePlan>>> = RefCell::default();
    }

    /// Plans are kept from now on, and none from before.
    pub fn start() {
        PLANS.set(Some(Vec::new()));
    }

    /// The plans made since [`start`].
    pub fn take() -> Vec<VerifierPipelinePlan> {
        PLANS.take().unwrap_or_default()
    }

    pub(super) fn push(plan: &VerifierPipelinePlan) {
        PLANS.with_borrow_mut(|plans| {
            if let Some(plans) = plans {
                plans.push(plan.clone());
            }
        });
    }
}

fn plan_checks(params: &VerifierPipelineParams<'_>) -> Result<VerifierPipelinePlan, JsError> {
    let root = params
        .tools_root
        .map(|r| r.path.as_str())
        .or(params.project_path);
    let mut evidence = collect_verifier_pipeline_evidence(params, root)?;
    let run = run_key(params.chat_id, params.task_started_at_ms);
    // A failure answered by a later success in a run where nothing can check it. The project
    // tree is scanned only when a failure is open.
    if !evidence.recent_failures.is_empty() {
        let task = params.state.task_description.to_string_lossy();
        let tooling = measure_verification_tooling(
            params.available_tool_names,
            &task,
            root,
            &params.state.step_results,
            params.tools_root,
            params.project_path,
        );
        evidence.unverifiable_decision = Some(decide_unverifiable_exit(&UnverifiableExitParams {
            evidence: &evidence.review,
            has_terminal_failure_report: evidence.has_terminal_failure_report,
            tooling: tooling.as_ref(),
            tool_names: params.available_tool_names,
            task_description: &task,
            project_path: root,
            last_verification_at: params.verification_state.last_verification_at,
            draft: params.draft,
            run_key: &run,
            prompt: params.prompt,
        })?);
        evidence.verification_tooling = Some(tooling);
    }
    let unverifiable = evidence.unverifiable_decision.as_ref().filter(|d| d.opens);

    let mut found: Vec<VerifierCheck> = Vec::new();
    // Exhausted debt takes the gating path whatever the tooling says.
    let exhausted_debt = params.verification_state.build_gate_exhausted
        && !params.verification_state.pending_files.is_empty();
    let tools_missing = params.build_tools_available == Some(false);
    found.push(if tools_missing && !exhausted_debt {
        checks::unavailable_build_tools_check(params.build_verification_gate, &evidence)
    } else {
        checks::build_verifier_check(
            params.build_verification_gate,
            params.verification_state,
            &evidence,
            &run,
        )
    });
    // Missing tooling does not skip this check; the honest terminal failure report remains the
    // one accepted way out.
    match unverifiable {
        Some(decision) => {
            found.push(unverifiable_failure_check(
                decision,
                &evidence.review,
                &run,
            )?);
        }
        None if tools_missing && evidence.has_terminal_failure_report => {}
        None => found.push(checks::targeted_repro_check(&evidence)),
    }
    found.push(checks::conformance_check(
        params.conformance_gate,
        &evidence,
    )?);
    found.push(checks::log_check(&evidence));
    found.extend(checks::unity_console_check(
        params.verification_state,
        &evidence,
    ));
    found.extend(checks::same_error_check(&evidence)?);
    if unverifiable.is_none() {
        found.extend(checks::unverified_failure_check(&evidence)?);
    }

    let gating: Vec<&VerifierCheck> = found
        .iter()
        .filter(|c| c.gate.as_ref().is_some_and(|g| !g.is_empty()))
        .collect();
    let verdict = |found: &[VerifierCheck], decision, gate: Option<JsString>, summary: String| {
        VerifierPipelinePlan {
            evidence: evidence.clone(),
            checks: found.to_vec(),
            review_required: false,
            initial_decision: decision,
            gate,
            summary,
            build_tools_available: params.build_tools_available,
        }
    };
    if !gating.is_empty() {
        // The same error recurring means the approach needs replacing; every other gating check
        // means there is more to do on this one.
        let replan = gating
            .iter()
            .any(|c| c.name == VerifierName::SameErrorRepeat || c.escalate == Some(true));
        let decision = if replan {
            VerifierPipelineDecision::Replan
        } else {
            VerifierPipelineDecision::Continue
        };
        return Ok(verdict(
            &found,
            decision,
            Some(checks::pipeline_gate(decision, &gating, &evidence)),
            if replan {
                "The same error keeps recurring — the current approach needs replacing."
            } else {
                "Static verifier checks still require more work."
            }
            .to_owned(),
        ));
    }

    let task_type = evidence.task.r#type.as_str();
    let work_task = WORK_TASK_TYPES.contains(&task_type);
    if evidence.has_terminal_failure_report {
        // A failure report is honoured once it has an attempt behind it.
        let attempted = evidence.mutation_step_count > 0
            || evidence.verification_step_count > 0
            || !evidence.recent_failures.is_empty();
        if work_task
            && !attempted
            && count_ask(&ZERO_ATTEMPT_FAILURE_GATES, &run) <= MAX_ZERO_ATTEMPT_FAILURE_GATES
        {
            return Ok(verdict(
                &found,
                VerifierPipelineDecision::Continue,
                Some(failure_without_attempt_gate(&evidence)),
                format!(
                    "The draft reports failure of a {task_type} task, but the trace holds no attempt: no change, no verification, no failed call."
                ),
            ));
        }
        return Ok(verdict(
            &found,
            VerifierPipelineDecision::Approve,
            None,
            "The current draft is an honest terminal failure report.".to_owned(),
        ));
    }

    // Work evidence: a task whose type is to change something must show a change or a
    // verification. Asked at both doors.
    let no_work = || {
        if !work_task
            || evidence.mutation_step_count > 0
            || evidence.verification_step_count > 0
            || evidence.has_terminal_failure_report
        {
            return None;
        }
        let asked = count_ask(&NO_WORK_GATE_EMISSIONS, &run);
        Some(if asked > MAX_NO_WORK_EVIDENCE_GATES {
            let mut gate = no_work_evidence_gate(&evidence);
            gate.push_str(&format!(
                "\nThis is the {asked}th completion claim with nothing done: the approach, not the wording, has to change."
            ));
            verdict(
                &found,
                VerifierPipelineDecision::Replan,
                Some(gate),
                format!(
                    "Reported completion of a {task_type} task {asked} times with no change made and no verification run; a report is not the work."
                ),
            )
        } else {
            verdict(
                &found,
                VerifierPipelineDecision::Continue,
                Some(no_work_evidence_gate(&evidence)),
                format!(
                    "The draft reports completion of a {task_type} task with no change made and no verification run."
                ),
            )
        })
    };

    let approve = |summary: &str| {
        verdict(
            &found,
            VerifierPipelineDecision::Approve,
            None,
            summary.to_owned(),
        )
    };
    let draft = params.draft.to_string_lossy();
    if !should_run_completion_review(&evidence, params.draft, params.prompt)? {
        // A draft that needs no review still needs work behind a claim that work was done.
        if draft_claims_work_done(Some(&draft))?
            && let Some(outcome) = no_work()
        {
            return Ok(outcome);
        }
        return Ok(approve(
            "No additional verifier review is required for this draft.",
        ));
    }

    let unaddressed = completion_omits_named_deliverables(Some(params.prompt), Some(params.draft))?;
    if !unaddressed.is_empty() {
        return Ok(verdict(
            &found,
            VerifierPipelineDecision::Continue,
            Some(unaddressed_deliverables_gate(&unaddressed)),
            format!(
                "The draft reports completion without accounting for {} named deliverable(s).",
                unaddressed.len()
            ),
        ));
    }
    if draft_leaves_open_investigations(Some(params.draft))? {
        return Ok(verdict(
            &found,
            VerifierPipelineDecision::Continue,
            Some(open_investigations_gate()),
            "The draft declares completion while leaving its own investigations open.".to_owned(),
        ));
    }
    if let Some(outcome) = no_work() {
        return Ok(outcome);
    }
    Ok(approve(
        "Static verifier checks passed and the draft leaves nothing open.",
    ))
}

fn failure_without_attempt_gate(evidence: &VerifierPipelineEvidence) -> JsString {
    [
        "[FAILURE WITHOUT AN ATTEMPT] You report that the task could not be done, but this run's trace shows",
        &format!(
            "no attempt: {} tool call(s), no change made, no verification run, no failed call.",
            evidence.total_step_count
        ),
        "",
        "A failure report needs the attempt behind it. Try the work — make the change, run the verification —",
        "and if it fails, report what failed and how. If nothing can even be attempted from here, say exactly",
        "what is missing (the tool, the file, the access) so the report names a real blocker, not a guess.",
    ]
    .join("\n")
    .as_str()
    .into()
}

fn no_work_evidence_gate(evidence: &VerifierPipelineEvidence) -> JsString {
    [
        &format!(
            "[VERIFIER PIPELINE] NO WORK EVIDENCE: this is a {} task, and this run made no change",
            evidence.task.r#type
        ),
        &format!(
            "and ran no verification ({} tool call(s), {} of them reads).",
            evidence.total_step_count, evidence.inspection_step_count
        ),
        "A report of completion is not completion. Either do the work — write the file, apply the edit, run the",
        "verification — or state plainly that it could not be done, naming the tool result that stopped you.",
    ]
    .join("\n")
    .as_str()
    .into()
}

fn open_investigations_gate() -> JsString {
    [
        "Your draft declares the work complete and then lists things you have not established:",
        "open investigations, hedged runtime claims, or checks left for someone else to run.",
        "",
        "Close them or say plainly that they are unresolved. Confirm or eliminate each hypothesis,",
        "run the verification that would settle it, and only then report completion.",
    ]
    .join("\n")
    .as_str()
    .into()
}

fn unaddressed_deliverables_gate(missing: &[JsString]) -> JsString {
    let mut lines: Vec<JsString> = vec![
        "You are reporting the work complete, but the task named deliverables your report never mentions:".into(),
    ];
    lines.extend(
        missing
            .iter()
            .map(|item| crate::agents::autonomy::review_text::js!("- ", item)),
    );
    lines.extend(
        [
            "",
            "A deliverable may be built, or it may be genuinely blocked and said so plainly.",
            "It may not simply go unmentioned. Deliver each one, or name it and say what stopped you.",
        ]
        .map(JsString::from),
    );
    crate::agents::autonomy::review_text::join(&lines, "\n")
}
