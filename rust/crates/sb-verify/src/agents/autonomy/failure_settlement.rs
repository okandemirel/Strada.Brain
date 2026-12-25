//! `agents/autonomy/failure-settlement.ts`: how an approved failure report settles.

use sb_js::{JsError, JsString};

use super::own_failure_phrases::{
    any_matches, normalize_report, reports_success, states_left_undone, undone_reports,
    without_asides, without_own_failure_phrases,
};
pub use super::verifier_pipeline::is_terminal_failure_report;
use super::verifier_pipeline::{
    VerifierCheckStatus, VerifierName, VerifierPipelineDecision, VerifierPipelineResult,
    WORK_TASK_TYPES, draft_claims_work_done,
};
use super::visibility_boundary::{InteractionBoundaryDecision, InteractionBoundaryDecisionKind};

fn claims(draft: &str) -> Result<bool, JsError> {
    draft_claims_work_done(Some(draft))
}

/// Checks that, still open under a failure report, say the work itself is broken.
fn is_broken_check(name: VerifierName) -> bool {
    matches!(
        name,
        VerifierName::Build | VerifierName::UnityConsole | VerifierName::SameErrorRepeat
    )
}

fn report_settles_failed(result: &VerifierPipelineResult, draft: &str) -> Result<bool, JsError> {
    let evidence = &result.evidence;
    if result.decision != VerifierPipelineDecision::Approve || !evidence.has_terminal_failure_report
    {
        return Ok(false);
    }
    // Something was changed and is still measured broken.
    let broken = !evidence.recent_failures.is_empty()
        || result
            .checks
            .iter()
            .any(|c| c.status == VerifierCheckStatus::Issues && is_broken_check(c.name));
    if evidence.mutation_step_count > 0 && broken {
        return Ok(true);
    }
    // Or a work task whose report claims no work at all.
    if !WORK_TASK_TYPES.contains(&evidence.task.r#type.as_str()) {
        return Ok(false);
    }
    let text = normalize_report(draft);
    if states_left_undone(&text)? {
        return Ok(true);
    }
    let rest = without_own_failure_phrases(&text)?;
    // The run saying, about itself, that it did not do the work.
    let admits = re!(
        r"\b(?:i|we)\s+(?:could\s+not|couldn'?t|can'?t|cannot|was\s+unable|were\s+unable|am\s+unable|are\s+unable|was\s+not\s+able|were\s+not\s+able|failed|did\s+not\s+manage|didn'?t\s+manage)\b|(?:^\W*|[.!?:;]\s+)unable\s+to\b|\b(?:task|run|work)\s+is\s+(?:still\s+)?blocked\b",
        ""
    );
    Ok(
        (rest != text || admits.test(&text)? || any_matches(&undone_reports(), &text)?)
            && !claims(&rest)?,
    )
}

/// Whether a report says its own run did not do the work. A run that changed something and
/// reports other work as done is not read as a failed one.
pub fn report_admits_failure(draft: &JsString, changed: bool) -> Result<bool, JsError> {
    let text = without_asides(&normalize_report(&draft.to_string_lossy()), claims)?;
    // Narrower than the pattern above: it reads any report, not only a work task's.
    let own_work_not_done = re!(
        r"\b(?:i\s+(?:could\s+not|couldn'?t|cannot|can'?t|was\s+unable\s+to|am\s+unable\s+to|was\s+not\s+able\s+to|failed\s+to|did\s+not\s+manage\s+to|didn'?t\s+manage\s+to)|we\s+(?:could\s+not|couldn'?t|were\s+unable\s+to|failed\s+to))\s+(?:\w+ly\s+)?(?:finish|complete|implement|fix|resolve|deliver|create|write|apply|add|build|do\s+(?:it|this|the))\b|\b(?:i\s+am|i'm|(?:task|run|work)\s+is)\s+(?:still\s+)?blocked\b(?!\s+on\s+the\b)|(?:^\W*|[.!?;]\s+|\n\s*)unable\s+to\s+(?:finish|complete|implement|fix|resolve|deliver)\b|(?<!(?:başta|önce)[^.!?\n]*)(?:tamamlayamadım|bitiremedim|(?:bunu|işi|görevi|isteneni|istediğini|hatayı|sorunu)\s+(?:yapamadım|oluşturamadım|çözemedim))",
        "u"
    );
    Ok(own_work_not_done.test(&text)?
        && !(changed && claims(&without_own_failure_phrases(&text)?)?))
}

/// Whether a report says a piece of work stands undone, in any person.
pub fn report_leaves_undone(draft: &JsString, changed: bool) -> Result<bool, JsError> {
    let text = without_asides(&normalize_report(&draft.to_string_lossy()), claims)?;
    let rest = without_own_failure_phrases(&text)?;
    Ok(states_left_undone(&text)?
        || (rest != text && !(changed && (claims(&rest)? || reports_success(&rest)?))))
}

/// The boundary's decision, turned terminal when the report it would surface is a failed run's.
pub fn settle_failure_report(
    result: &VerifierPipelineResult,
    draft: Option<&JsString>,
    decision: InteractionBoundaryDecision,
) -> Result<InteractionBoundaryDecision, JsError> {
    let shown = decision
        .visible_text
        .as_ref()
        .is_some_and(|t| !t.is_empty());
    if decision.kind != InteractionBoundaryDecisionKind::FinalAnswer
        || !shown
        || !report_settles_failed(
            result,
            &draft.map(JsString::to_string_lossy).unwrap_or_default(),
        )?
    {
        return Ok(decision);
    }
    Ok(InteractionBoundaryDecision {
        kind: InteractionBoundaryDecisionKind::TerminalFailure,
        reason: "The run reported that the work did not succeed.".to_owned(),
        ..decision
    })
}
