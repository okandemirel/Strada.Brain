//! `agents/providers/selection/run-evidence.ts`: what a finished run showed, apart from the status
//! it settled with. The type is `sb_contracts`' `RunEvidence`.

use sb_contracts::agents::providers::selection::run_evidence::{RunChanged, RunEvidence};
use sb_js::{JsError, JsString};

use crate::agents::autonomy::constants::{MUTATION_TOOLS, PROGRESS_MUTATION_TOOLS};
use crate::agents::autonomy::failure_settlement::{report_admits_failure, report_leaves_undone};

/// One call of the run's tool trace.
pub struct TraceCall {
    pub tool_name: String,
    pub success: bool,
}

pub fn run_evidence(
    report: &JsString,
    tool_trace: &[TraceCall],
    touched_files: &[JsString],
) -> Result<RunEvidence, JsError> {
    let ran: Vec<&str> = tool_trace
        .iter()
        .filter(|call| call.success)
        .map(|call| call.tool_name.as_str())
        .collect();
    let changed = if !touched_files.is_empty()
        || ran
            .iter()
            .any(|name| PROGRESS_MUTATION_TOOLS.contains(name))
    {
        RunChanged::Yes
    } else if ran
        .iter()
        .any(|name| MUTATION_TOOLS.contains(name) || name.starts_with("unity_"))
    {
        RunChanged::Unknown
    } else {
        RunChanged::No
    };
    let may_have_changed = changed != RunChanged::No;
    let lossy = report.to_string_lossy();
    // The run saying it did a piece of work: "I added…", a report that opens on the verb, or
    // "done". Not any past tense.
    let own_claim = re!(
        r"(?:(?:^|[.!?:\n])[\s>*\-\d.)]*|\b(?:i|we)(?:'ve|\s+have)?\s+(?:\w+ly\s+)?)(?:implemented|created|added|wrote|written|built|fixed|refactored|renamed|updated|migrated|wired|integrated|generated|set\s+up|hooked\s+up|completed)\b|^\W*(?:done|tamamlandı|bitti)\b|(?:yaptım|ekledim|düzelttim|oluşturdum|tamamladım)",
        "iu"
    );
    Ok(RunEvidence {
        admits: report_admits_failure(report, may_have_changed)?,
        undone: report_leaves_undone(report, may_have_changed)?,
        changed,
        claims: own_claim.test(&lossy)? && !lossy.contains("```"),
    })
}
