//! The checks, one function each, and the gate texts.

use std::cell::RefCell;

use sb_js::{JsError, JsString};
use sb_security::security::prompt_injection::sanitize_prompt_injection;

use super::evidence::{
    VerifierCheck, VerifierCheckStatus, VerifierName, VerifierPipelineDecision,
    VerifierPipelineEvidence,
};
use super::run_ledger::{RunMap, count_ask};
use crate::agents::autonomy::completion::evidence::last;
use crate::agents::autonomy::review_text::{join, join_filled, js, trim};
use crate::agents::autonomy::self_verification::{MAX_UNITY_ERROR_ATTEMPTS, VerificationState};

/// The exhausted compile gate asks for an honest report twice; a third completion claim over
/// unverified files is a replan.
const MAX_UNPAID_DEBT_GATES: u32 = 2;
const SAME_ERROR_REPEAT_THRESHOLD: usize = 3;

thread_local! {
    pub(super) static UNPAID_DEBT_GATE_EMISSIONS: RefCell<RunMap<u32>> =
        const { RefCell::new(RunMap::new()) };
}

fn check(
    name: VerifierName,
    status: VerifierCheckStatus,
    summary: impl Into<JsString>,
) -> VerifierCheck {
    VerifierCheck {
        name,
        escalate: None,
        status,
        summary: summary.into(),
        gate: None,
    }
}

fn gating(name: VerifierName, summary: impl Into<JsString>, gate: JsString) -> VerifierCheck {
    VerifierCheck {
        gate: Some(gate),
        ..check(name, VerifierCheckStatus::Issues, summary)
    }
}

fn text(s: String) -> JsString {
    s.as_str().into()
}

/// Build tools are unavailable but the run may still owe a verification pass.
pub(super) fn unavailable_build_tools_check(
    gate: Option<&JsString>,
    evidence: &VerifierPipelineEvidence,
) -> VerifierCheck {
    if gate.is_none() {
        return check(
            VerifierName::Build,
            VerifierCheckStatus::NotApplicable,
            "Build tools unavailable, and no compilable verification debt is outstanding.",
        );
    }
    if evidence.has_terminal_failure_report {
        return check(
            VerifierName::Build,
            VerifierCheckStatus::Issues,
            "Compilable changes are unverified (build tools unavailable); the draft honestly reports the blockage.",
        );
    }
    gating(
        VerifierName::Build,
        "Compilable changes exist but the build/verification tooling is unavailable — completion cannot be verified.",
        [
            "[VERIFICATION TOOLING UNAVAILABLE] You changed compilable code, but the build/verification tools",
            "(Unity bridge, compile/test runners) are not available in this environment.",
            "",
            "You may NOT declare this work complete unverified. Do one of the following:",
            "1. Restore the verification path — reconnect the Unity bridge / bring the compile-status,",
            "   PlayMode-test, or equivalent verification tool back, then run it and report its result.",
            "2. If the tooling genuinely cannot be restored from here, STOP and report the task as blocked:",
            "   state plainly which changes remain unverified and why verification was impossible.",
            "",
            "Do not restate completion without one of these. An unverified draft is not a deliverable.",
        ]
        .join("\n")
        .as_str()
        .into(),
    )
}

pub(super) fn build_verifier_check(
    gate: Option<&JsString>,
    verification_state: &VerificationState,
    evidence: &VerifierPipelineEvidence,
    run_key: &str,
) -> VerifierCheck {
    if let Some(gate) = gate.filter(|g| !g.is_empty()) {
        return gating(
            VerifierName::Build,
            "Compilable changes still require a clean verification pass.",
            gate.clone(),
        );
    }
    if !verification_state.build_gate_exhausted {
        return check(
            VerifierName::Build,
            VerifierCheckStatus::Clean,
            "No outstanding build/typecheck verification debt remains.",
        );
    }
    // The compile gate spent its asks and stopped; the debt did not go anywhere.
    let pending = &verification_state.pending_files;
    let shown: Vec<&str> = pending.iter().take(8).map(String::as_str).collect();
    let more = |from: usize| pending.len().saturating_sub(from);
    let rest = if pending.len() > 8 {
        format!(" and {} more", more(8))
    } else {
        String::new()
    };
    let summary = format!(
        "Compilable changes were never verified: {} file(s) still pending ({}{rest}) after the compile gate's ask budget was spent. The asking stopped; the debt did not.",
        pending.len(),
        shown.join(", ")
    );
    if evidence.has_terminal_failure_report {
        return check(
            VerifierName::Build,
            VerifierCheckStatus::Issues,
            text(summary),
        );
    }
    let asked = count_ask(&UNPAID_DEBT_GATE_EMISSIONS, run_key);
    let mut lines = vec![format!(
        "[VERIFICATION DEBT UNPAID] The compile gate asked its fill and {} file(s) were never verified:",
        pending.len()
    )];
    lines.extend(pending.iter().take(12).map(|f| format!("- {f}")));
    if pending.len() > 12 {
        lines.push(format!("- and {} more", more(12)));
    }
    lines.extend(
        [
            "",
            "You may NOT declare this work complete. Two exits only:",
            "1. Run a verification that passes (compile-status / PlayMode tests / the equivalent) and report its result.",
            "2. STOP and report the task as failed: name these files and say plainly why verification never passed.",
            "",
            "Do not restate completion without one of these.",
        ]
        .map(str::to_owned),
    );
    VerifierCheck {
        escalate: Some(asked > MAX_UNPAID_DEBT_GATES),
        ..gating(VerifierName::Build, text(summary), text(lines.join("\n")))
    }
}

fn log_line(entry: &crate::agents::autonomy::completion_review::ReviewLogEntry) -> JsString {
    js!("- [", entry.level, "] ", entry.message)
}

pub(super) fn targeted_repro_check(evidence: &VerifierPipelineEvidence) -> VerifierCheck {
    let failures = last(&evidence.recent_failures, 3);
    let logs = last(&evidence.recent_log_issues, 3);
    let open_failure = !failures.is_empty() && !evidence.has_terminal_failure_report;
    // The log issues are those after the last verdict, so none has been verified since.
    if !open_failure && logs.is_empty() {
        return check(
            VerifierName::TargetedRepro,
            VerifierCheckStatus::Clean,
            "No unresolved failing path still needs targeted repro or verification.",
        );
    }
    let mut issues: Vec<JsString> = failures.iter().map(|line| js!("- ", line)).collect();
    issues.extend(logs.iter().map(log_line));
    let listed = if issues.is_empty() {
        JsString::new()
    } else {
        js!("Unverified failure signals:\n", join(&issues, "\n"))
    };
    gating(
        VerifierName::TargetedRepro,
        "A failing path or runtime signal still needs targeted reproduction/verification.",
        join_filled(
            &[
                "[TARGETED VERIFICATION REQUIRED] A failing path is still open.".into(),
                listed,
                js!("Task type: ", evidence.task.r#type),
                "Reproduce or re-run the exact failing path, inspect the concrete asset/log/error evidence, apply the fix, and rerun the relevant verification before declaring completion.".into(),
            ],
            "\n\n",
        ),
    )
}

pub(super) fn conformance_check(
    gate: Option<&JsString>,
    evidence: &VerifierPipelineEvidence,
) -> Result<VerifierCheck, JsError> {
    if let Some(gate) = gate.filter(|g| !g.is_empty()) {
        // The gate opens with its own tag; report that rather than a guess.
        let tag = re!(r"^\[([A-Z0-9 .]+)\]", "").group(&gate.to_string_lossy())?;
        let summary = match tag {
            Some(tag) => format!("Strada conformance gate open: {tag}."),
            None => "Strada framework conformance is not yet satisfied.".to_owned(),
        };
        return Ok(gating(
            VerifierName::Conformance,
            text(summary),
            gate.clone(),
        ));
    }
    let touched = !evidence.touched_files.is_empty();
    Ok(check(
        VerifierName::Conformance,
        if touched {
            VerifierCheckStatus::Clean
        } else {
            VerifierCheckStatus::NotApplicable
        },
        if touched {
            "No outstanding framework conformance issue remains."
        } else {
            "No framework-touching code required conformance verification."
        },
    ))
}

pub(super) fn log_check(evidence: &VerifierPipelineEvidence) -> VerifierCheck {
    if evidence.recent_log_issues.is_empty() {
        return check(
            VerifierName::Logs,
            VerifierCheckStatus::Clean,
            "No unresolved warn/error log entries remain after the latest clean verification window.",
        );
    }
    check(
        VerifierName::Logs,
        VerifierCheckStatus::Issues,
        "Recent warn/error log entries still exist and must be explained, fixed, or honestly surfaced.",
    )
}

pub(super) fn pipeline_gate(
    decision: VerifierPipelineDecision,
    checks: &[&VerifierCheck],
    evidence: &VerifierPipelineEvidence,
) -> JsString {
    let lines: Vec<JsString> = checks
        .iter()
        .map(|c| js!("- ", c.name.as_str(), ": ", c.summary))
        .collect();
    let actions: Vec<JsString> = checks
        .iter()
        .filter_map(|c| c.gate.as_ref().map(trim))
        .filter(|g| !g.is_empty())
        .collect();
    let logs: Vec<JsString> = last(&evidence.recent_log_issues, 5)
        .iter()
        .map(log_line)
        .collect();
    let replan = decision == VerifierPipelineDecision::Replan;
    let header = if replan {
        "[VERIFIER PIPELINE: REPLAN REQUIRED] Internal verification shows the current approach should be replanned."
    } else {
        "[VERIFIER PIPELINE] Internal verification is not clean yet."
    };
    let tail = if replan {
        "Preserve the useful evidence, discard the failing approach, create a new plan, and continue only after the new path has a clean verifier result."
    } else if checks
        .iter()
        .all(|c| c.name == VerifierName::UnverifiableFailure)
    {
        "Nothing can be verified here: rewrite the report without claiming a check, and finish."
    } else {
        "Continue internally. Resolve the failing verifier checks, rerun the relevant verification, and only then declare the task complete."
    };
    let section = |title: &str, items: &[JsString], separator: &str| {
        if items.is_empty() {
            JsString::new()
        } else {
            js!(title, join(items, separator))
        }
    };
    join_filled(
        &[
            header.into(),
            section("Failed verifier checks:\n", &lines, "\n"),
            section("Required verifier actions:\n", &actions, "\n\n"),
            section("Recent log issues:\n", &logs, "\n"),
            tail.into(),
        ],
        "\n\n",
    )
}

pub(super) fn unity_console_check(
    verification_state: &VerificationState,
    evidence: &VerifierPipelineEvidence,
) -> Option<VerifierCheck> {
    let errors = &verification_state.unity_console_errors;
    let attempts = verification_state.unity_error_resolution_attempts;
    if errors.is_empty() {
        return None;
    }
    // The same cap SelfVerification applies, and the honest exit the sibling checks allow.
    if attempts >= MAX_UNITY_ERROR_ATTEMPTS || evidence.has_terminal_failure_report {
        return Some(check(
            VerifierName::UnityConsole,
            VerifierCheckStatus::Issues,
            text(format!(
                "{} Unity console error(s) remain after {attempts} attempt(s); no longer gating.",
                errors.len()
            )),
        ));
    }
    let listed: Vec<JsString> = errors.iter().take(5).map(|e| js!("  ✗ ", e)).collect();
    let more = if errors.len() > 5 {
        text(format!("  ... and {} more", errors.len() - 5))
    } else {
        JsString::new()
    };
    Some(gating(
        VerifierName::UnityConsole,
        text(format!(
            "{} Unity console error(s) remain after {attempts} attempt(s).",
            errors.len()
        )),
        join_filled(
            &[
                text(format!("[UNITY CONSOLE ERROR LOOP - Attempt {attempts}]")),
                text(format!("Unity console still reports {} error(s):", errors.len())),
                join(&listed, "\n"),
                more,
                JsString::new(),
                "You MUST fix these errors before completion. Analyze each error, apply fixes, and run unity_verify_change again.".into(),
                "Do NOT declare DONE or skip this — the task is incomplete until Unity console is clean.".into(),
            ],
            "\n",
        ),
    ))
}

/// A completion claimed on top of failures nobody re-checked.
pub(super) fn unverified_failure_check(
    evidence: &VerifierPipelineEvidence,
) -> Result<Option<VerifierCheck>, JsError> {
    if evidence.recent_failures.is_empty()
        || evidence.verification_step_count > 0
        || evidence.mutation_step_count == 0
        || evidence.has_terminal_failure_report
    {
        return Ok(None);
    }
    let mut lines: Vec<JsString> = vec![
        "[UNVERIFIED FAILURE] Steps in this run failed and no verification has run since.".into(),
        JsString::new(),
        "Recent failures:".into(),
    ];
    for failure in last(&evidence.recent_failures, 3) {
        lines.push(js!("- ", sanitize_prompt_injection(failure.clone())?));
    }
    lines.extend(
        [
            "",
            "Run the verification that would settle whether they are fixed — a build, the",
            "relevant test, the console — and report what it returned. Do not declare the",
            "work complete on the strength of having changed something.",
        ]
        .map(JsString::from),
    );
    Ok(Some(gating(
        VerifierName::UnverifiedFailure,
        "Steps failed and nothing was verified afterwards.",
        join(&lines, "\n"),
    )))
}

pub(super) fn same_error_check(
    evidence: &VerifierPipelineEvidence,
) -> Result<Option<VerifierCheck>, JsError> {
    let times = evidence.consecutive_same_errors;
    if times < SAME_ERROR_REPEAT_THRESHOLD {
        return Ok(None);
    }
    // "Try a different approach" is no answer to a run reporting that it cannot finish.
    if evidence.has_terminal_failure_report {
        return Ok(Some(check(
            VerifierName::SameErrorRepeat,
            VerifierCheckStatus::Issues,
            text(format!(
                "Same error repeated {times} times; the draft reports the failure."
            )),
        )));
    }
    let pattern = match &evidence.repeated_error_signature {
        Some(signature) if !signature.is_empty() => js!(
            "Error pattern: ",
            sanitize_prompt_injection(signature.clone())?
        ),
        _ => JsString::new(),
    };
    Ok(Some(gating(
        VerifierName::SameErrorRepeat,
        text(format!(
            "Same error repeated {times} times — current approach is not working."
        )),
        join_filled(
            &[
                text(format!(
                    "[REPEATED ERROR DETECTED] The same error has occurred {times} consecutive times."
                )),
                pattern,
                JsString::new(),
                "Your current approach is NOT working. You MUST try a fundamentally different strategy:".into(),
                "1. Re-read the relevant source files to check your assumptions".into(),
                "2. Consider a completely different implementation approach".into(),
                "3. If the same fix keeps failing, the root cause is different from what you think".into(),
                "4. Do NOT retry the same fix again — it will fail for the same reason".into(),
            ],
            "\n",
        ),
    )))
}
