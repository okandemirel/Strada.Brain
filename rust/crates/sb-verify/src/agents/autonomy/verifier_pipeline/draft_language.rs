//! What a draft says about the run: that work was done, or that it failed.

use sb_js::{JsError, JsString};
use sb_values::agents::autonomy::terminal_outcome::{is_failed_terminal_key, system_stamps_in};

use crate::agents::autonomy::own_failure_phrases::{
    any_matches, left_undone, normalize_report, undone_reports, without_asides,
    without_own_failure_phrases,
};

/// Task types whose completion means something changed or something was run, never only read.
pub const WORK_TASK_TYPES: &[&str] = &[
    "implementation",
    "code-generation",
    "refactoring",
    "debugging",
    "destructive-operation",
];

/// Does this draft claim that work was done, as opposed to answering a question?
pub fn draft_claims_work_done(draft: Option<&str>) -> Result<bool, JsError> {
    let lowered = sb_js::to_lower_case(draft.unwrap_or(""));
    let text = sb_js::trim(&lowered);
    if text.is_empty() {
        return Ok(false);
    }
    // A past-tense answer about the project is not a claim of work.
    if re!(
        r"^\b(?:it|they|that|this|the\s+\w+)\b[^.]{0,80}\bwas\b",
        "u"
    )
    .test(text)?
    {
        return Ok(false);
    }
    // Bare completion tokens count.
    if re!(
        r"^(?:done|tamam(?:landı)?|bitti|ok|finished|complete)\b[.!\s]*$",
        "u"
    )
    .test(text)?
    {
        return Ok(true);
    }
    if re!(
        r"\b(?:works|working|is\s+(?:in\s+place|live|ready|done)|now\s+works)\b",
        "u"
    )
    .test(text)?
    {
        return Ok(true);
    }
    re!(
        r"\b(?:implemented|created|added|wrote|written|built|fixed|repaired|refactored|renamed|removed|deleted|replaced|updated|migrated|wired|integrated|installed|generated|set\s+up|hooked\s+up|shipped|delivered|completed|yaptım|ekledim|düzelttim|oluşturdum|tamamladım)\b",
        "u"
    )
    .test(text)
}

/// Is this the run reporting its own failure? `system_stamps` also reads the system's own
/// terminal notices.
pub fn is_terminal_failure_report(
    text: Option<&JsString>,
    system_stamps: bool,
) -> Result<bool, JsError> {
    let Some(text) = text.filter(|t| !t.is_empty()) else {
        return Ok(false);
    };
    if system_stamps
        && system_stamps_in(Some(text))
            .iter()
            .any(|key| is_failed_terminal_key(Some(key.as_str())))
    {
        return Ok(true);
    }
    let claims = |draft: &str| draft_claims_work_done(Some(draft));
    let normalized = without_asides(&normalize_report(&text.to_string_lossy()), claims)?;
    // Only phrases that describe the run's own outcome.
    let failure_patterns = [
        re!(r"\bfailed\b", ""),
        re!(r"\btimed out\b", ""),
        re!(r"\btimeout\b", ""),
        re!(r"\bmanual\b", ""),
        re!(r"\bintervention\b", ""),
        re!(r"\bunable\b", ""),
        re!(r"\bnot able to\b", ""),
        re!(r"\bcannot\b", ""),
        re!(r"\bcan'?t\b", ""),
        re!(r"\bcould not\b", ""),
        re!(r"\bcouldn'?t\b", ""),
        re!(r"\bblocked\b", ""),
        re!(r"\bcorrupted\b", ""),
    ];
    // "done" is deliberately absent: an honest blocker may end with it.
    let success_patterns = [
        re!(r"\bfixed\b", ""),
        re!(r"\bresolved\b", ""),
        re!(r"\bsuccessful\b", ""),
        re!(r"\bsucceeded\b", ""),
        re!(r"\bcompleted\b", ""),
        re!(r"\bcomplete\b", ""),
        re!(r"\bimplemented\b", ""),
        re!(r"\bdelivered\b", ""),
        re!(r"\bshipped\b", ""),
        re!(r"\bverified clean\b", ""),
        re!(r"\ball set\b", ""),
    ];
    let continuation_patterns = [
        re!(r"^\s*\*{0,2}\s*continue\b", ""),
        re!(r"\blet me\b", ""),
        re!(r"\bi(?:'ll| will)\b", ""),
        re!(r"\banaly[sz]e\b", ""),
        re!(r"\binvestigat(?:e|ing)\b", ""),
        re!(r"\btry again\b", ""),
        re!(r"\breplan\b", ""),
    ];
    let undone = undone_reports();
    let mentions_failure =
        any_matches(&failure_patterns, &normalized)? || any_matches(&undone, &normalized)?;
    let rest = without_own_failure_phrases(&normalized)?;
    let claims_success = any_matches(&success_patterns, &rest)?;
    let keeps_working = any_matches(&continuation_patterns, &rest)?;
    if !mentions_failure || claims_success || keeps_working {
        return Ok(false);
    }
    // A failure word alone does not make a report about the run.
    let run_failure_patterns = [
        re!(
            r"\b(?:i|we)\s+(?:could\s+not|couldn'?t|can'?t|cannot|was\s+unable|were\s+unable|am\s+unable|are\s+unable|was\s+not\s+able|were\s+not\s+able|failed|did\s+not\s+manage|didn'?t\s+manage)\b",
            ""
        ),
        re!(
            r"\bbut\s+(?:could\s+not|couldn'?t|can'?t|cannot|was\s+unable|failed\s+to)\b",
            ""
        ),
        re!(r"\b(?:is|am|are|was|were|remains?|still)\s+blocked\b", ""),
        re!(r"\bblocked\s+(?:by|on|until)\b", ""),
        re!(r"\btimed\s+out\b", ""),
        re!(r"\bmanual\s+intervention\b", ""),
        re!(
            r"\bunable\s+to\s+(?:complete|finish|fix|build|compile|verify|run|proceed|continue|deliver)\b",
            ""
        ),
        left_undone(),
    ];
    Ok(any_matches(&run_failure_patterns, &normalized)?
        || any_matches(&undone, &normalized)?
        || !claims(&rest)?)
}
