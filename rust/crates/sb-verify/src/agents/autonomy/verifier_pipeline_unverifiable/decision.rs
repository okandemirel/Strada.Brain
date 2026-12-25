//! The decision table.

use sb_js::{JsError, JsString};
use sb_values::supervisor::supervisor_feedback::detect_supervisor_feedback_language;

use super::notice::{OfferedChecks, nothing_in_english, unverified_notice};
use super::state::claim_asked_before;
use super::tooling::{VerificationToolingRecord, offer_unknown_because};
use crate::agents::autonomy::completion_review::CompletionReviewEvidence;
use crate::agents::autonomy::completion_review_answers::{AnswerKind, FailureAnswer};
use crate::agents::autonomy::constants::runs_verification_check;
use crate::agents::autonomy::verifier_pipeline_project_checks::{
    ProjectCheckRecord, not_entered_as,
};

/// The draft says a check passed. Only the ask reads this.
pub fn draft_claims_check_passed(draft: Option<&JsString>) -> Result<bool, JsError> {
    let text = draft.map(JsString::to_string_lossy).unwrap_or_default();
    // English and Turkish; the Turkish negatives are other words.
    let passed = re!(
        r"\b(?:verified|tested|tests?\s+(?:pass(?:ed|es|ing)?|succeed(?:ed|s)?|(?:are|is)\s+green)|all\s+tests|(?:build|compil(?:e|ation))\s+(?:pass(?:ed|es)?|succeed(?:ed|s)?|is\s+(?:clean|green))|compiles\s+(?:cleanly|without\s+errors?))\b|test\s+edildi|test\s+ettim|doğrulandı|doğruladım|testler\s+geç(?:ti|iyor)|derleme\s+başarılı",
        "giu"
    );
    for found in passed.all(&text)? {
        let before = sb_js::slice16(&text, 0, Some(found.index as i64)).into_owned();
        // A clause ends at a mark followed by a space or the end: a negation behind it is about
        // something else.
        let clause_start = re!(r"[,;:.!?](?=\s|$)|\n", "gu")
            .all(&before)?
            .iter()
            .map(|end| end.index + crate::re::group(end, 0).map_or(0, |m| sb_js::len16(&m)))
            .max()
            .unwrap_or(0);
        let clause = sb_js::slice16(&before, clause_start as i64, None);
        let words: Vec<String> = re!(r"\s+", "u")
            .split(&clause)?
            .into_iter()
            .filter(|w| !w.is_empty())
            .collect();
        let window = words
            .get(words.len().saturating_sub(3)..)
            .unwrap_or_default()
            .join(" ");
        if !re!(
            r"\b(?:not|no|never|nothing|cannot|can'?t|couldn'?t|wasn'?t|weren'?t|isn'?t|aren'?t|without|none)\b",
            "iu"
        )
        .test(&window)?
        {
            return Ok(true);
        }
    }
    Ok(false)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DecisionEffect {
    Allows,
    KeepsTheGate,
    UnknownKeepsTheGate,
    AsksOnce,
    NoEffect,
}

impl DecisionEffect {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Allows => "allows",
            Self::KeepsTheGate => "keeps the gate",
            Self::UnknownKeepsTheGate => "unknown: keeps the gate",
            Self::AsksOnce => "asks once",
            Self::NoEffect => "no effect",
        }
    }
}

/// One input of the decision: what it asks, where it is read, what was read, and what an
/// unknown does.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DecisionInput {
    pub input: &'static str,
    pub source: &'static str,
    pub value: String,
    pub when_unknown: &'static str,
    pub effect: DecisionEffect,
}

impl DecisionInput {
    fn of(&self, value: impl Into<String>, effect: DecisionEffect) -> Self {
        Self {
            value: value.into(),
            effect,
            ..self.clone()
        }
    }
}

fn row(input: &'static str, source: &'static str, when_unknown: &'static str) -> DecisionInput {
    DecisionInput {
        input,
        source,
        value: String::new(),
        when_unknown,
        effect: DecisionEffect::NoEffect,
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct UnverifiableDecision {
    /// Every input that decides allows the exit.
    pub opens: bool,
    pub inputs: Vec<DecisionInput>,
    /// Opened, and the draft claims a check passed for the first time in this run.
    pub ask: bool,
    /// What the user is told when the exit opens without an ask, in the task's language.
    pub notice: Option<JsString>,
    /// Why nothing here can check it, from the offer: what the worker's ask says.
    pub nothing_can_check: String,
}

fn offer_row(
    tool_names: Option<&[String]>,
    task_description: &str,
    tooling: Option<&VerificationToolingRecord>,
) -> DecisionInput {
    let base = row(
        "a tool that runs a check is offered",
        "the tool names offered to this turn",
        "keeps the gate",
    );
    if let Some(unknown) = offer_unknown_because(tool_names, task_description) {
        return base.of(unknown, DecisionEffect::UnknownKeepsTheGate);
    }
    let names = tool_names.unwrap_or_default();
    let checks: Vec<&str> = names
        .iter()
        .map(String::as_str)
        .filter(|n| runs_verification_check(n))
        .collect();
    if checks.is_empty() {
        let offered = tooling.map_or(names.len(), |t| t.offered);
        base.of(
            format!("none of the {offered} offered tools runs a check"),
            DecisionEffect::Allows,
        )
    } else {
        base.of(
            format!(
                "{} of {} run a check: {}",
                checks.len(),
                names.len(),
                checks.join(", ")
            ),
            DecisionEffect::KeepsTheGate,
        )
    }
}

fn project_row(
    tool_names: Option<&[String]>,
    task_description: &str,
    project_path: Option<&str>,
    tooling: Option<&VerificationToolingRecord>,
) -> DecisionInput {
    use DecisionEffect::{Allows, KeepsTheGate, UnknownKeepsTheGate as Keeps};
    let base = row(
        "the project declares a check shell_exec could run",
        "the tree the run's tools write in, its workspace lease or the project root, and with a lease the project root it was copied from too (measureProjectChecks: every directory but the version-control stores in SKIPPED_DIRS, within SCAN_LIMITS): their manifests, and the kind of every file they hold and every file this run wrote; it allows only when each file is of a kind in INERT_KINDS",
        "no root, an unreadable root, an incomplete scan (a limit reached, a directory unreadable, a linked directory), a root not known to be the tools' after a writer that names no path ran, or a lease whose project root cannot be read or was not read, keeps the gate",
    );
    if offer_unknown_because(tool_names, task_description).is_some() {
        return base.of("not read: the offer itself is unknown", Keeps);
    }
    if !tool_names.is_some_and(|names| names.iter().any(|n| n == "shell_exec")) {
        return base.of("shell_exec is not offered: nothing could run one", Allows);
    }
    let Some((tooling, checks)) = tooling.and_then(|t| Some((t, t.project_checks.as_ref()?)))
    else {
        let read = project_path.is_some_and(|p| !p.is_empty());
        return base.of(
            if read {
                "the project root could not be read"
            } else {
                "no project root was passed in"
            },
            Keeps,
        );
    };
    if !checks.found.is_empty() {
        return base.of(
            format!("declares {}", checks.found.join(", ")),
            KeepsTheGate,
        );
    }
    let mut others = checks.other_files.clone();
    others.extend(
        checks
            .other_writes
            .iter()
            .map(|path| format!("{path} (written by this run)")),
    );
    if !others.is_empty() {
        return base.of(
            format!(
                "holds files of a kind that may carry a check: {}",
                others.join(", ")
            ),
            KeepsTheGate,
        );
    }
    if tooling.tree_read.is_none() && !tooling.pathless_writers.is_empty() {
        return base.of(
            format!(
                "{} was read, but nothing says the tools wrote there, and {} wrote in this run without naming a path: what it made is only in the tree it ran in",
                checks.root,
                tooling.pathless_writers.join(", ")
            ),
            Keeps,
        );
    }
    if let Some(incomplete) = checks.incomplete.as_ref().filter(|i| !i.is_empty()) {
        return base.of(
            format!(
                "the scan is incomplete after {} directories: {incomplete}",
                checks.directories_read
            ),
            Keeps,
        );
    }
    // A tree with the lease manager's own record at its root is a lease, a copy that leaves
    // things out.
    let lease_files: Vec<&str> = checks
        .not_entered
        .iter()
        .map(String::as_str)
        .filter(|path| not_entered_as(path) == "lease bookkeeping")
        .collect();
    let copied = tooling.copied_from.as_ref();
    if copied.is_none() && !lease_files.is_empty() {
        return base.of(
            format!(
                "{} is a workspace lease (it holds {}), and the project root it was copied from was not read: what the copy left out is unknown",
                checks.root,
                lease_files.join(", ")
            ),
            Keeps,
        );
    }
    let mut value = inert_tree(checks);
    if let Some(copied) = copied {
        let from = "the project root the lease was copied from";
        let Some(tree) = &copied.checks else {
            let root = copied.project_root.as_deref().unwrap_or("not passed in");
            return base.of(format!("{from}, {root}, could not be read"), Keeps);
        };
        if !tree.found.is_empty() {
            return base.of(
                format!("{from} declares {}", tree.found.join(", ")),
                KeepsTheGate,
            );
        }
        if !tree.other_files.is_empty() {
            return base.of(
                format!(
                    "{from} holds files of a kind that may carry a check: {}",
                    tree.other_files.join(", ")
                ),
                KeepsTheGate,
            );
        }
        if let Some(incomplete) = tree.incomplete.as_ref().filter(|i| !i.is_empty()) {
            return base.of(
                format!(
                    "the scan of {from} is incomplete after {} directories: {incomplete}",
                    tree.directories_read
                ),
                Keeps,
            );
        }
        value.push_str(&format!(
            "; in the project root the lease was copied from, {}",
            inert_tree(tree)
        ));
    }
    base.of(value, Allows)
}

/// "all 2 files, in all 2 directories, are of kinds that carry no check (.md, .txt); …"
fn inert_tree(checks: &ProjectCheckRecord) -> String {
    let or = |items: &[String], none: &str| {
        if items.is_empty() {
            none.to_owned()
        } else {
            items.join(", ")
        }
    };
    format!(
        "all {} files, in all {} directories, are of kinds that carry no check ({}); not entered: {} (limits: {} entries, {} levels)",
        checks.files_read,
        checks.directories_read,
        or(&checks.kinds_seen, "none"),
        or(&checks.not_entered, "nothing"),
        checks.limits.entries,
        checks.limits.depth
    )
}

pub struct UnverifiableExitParams<'a> {
    pub evidence: &'a CompletionReviewEvidence,
    pub has_terminal_failure_report: bool,
    /// What `measure_verification_tooling` read; the project's manifests come from it.
    pub tooling: Option<&'a VerificationToolingRecord>,
    pub tool_names: Option<&'a [String]>,
    pub task_description: &'a str,
    pub project_path: Option<&'a str>,
    pub last_verification_at: Option<f64>,
    pub draft: &'a JsString,
    pub run_key: &'a str,
    /// The task's prompt: the notice is written in its language.
    pub prompt: &'a JsString,
}

/// The table, and what it decides. Rows 1-6 decide whether the exit opens; row 7 decides only
/// whether it asks first.
pub fn decide_unverifiable_exit(
    params: &UnverifiableExitParams<'_>,
) -> Result<UnverifiableDecision, JsError> {
    use DecisionEffect::{Allows, KeepsTheGate};
    let allows_if = |ok: bool| if ok { Allows } else { KeepsTheGate };
    let evidence = params.evidence;
    let check_ran = evidence.verification_step_count > 0 || params.last_verification_at.is_some();
    let failures = evidence.recent_failures.len();
    let answered = evidence.recent_failures_retried_ok;
    let claims = draft_claims_check_passed(Some(params.draft))?;
    let asked_before = claim_asked_before(params.run_key);
    let answers = evidence
        .recent_failure_answers
        .as_deref()
        .unwrap_or_default();
    let mut inputs = vec![
        offer_row(params.tool_names, params.task_description, params.tooling),
        project_row(
            params.tool_names,
            params.task_description,
            params.project_path,
            params.tooling,
        ),
        row(
            "a check already ran in this run",
            "the run's verification steps and the verification state's last verification time",
            "always known",
        )
        .of(
            if check_ran {
                format!(
                    "yes ({} step(s) with a verdict)",
                    evidence.verification_step_count
                )
            } else {
                "no".to_owned()
            },
            allows_if(!check_ran),
        ),
        row(
            "every open failure was answered by a later success",
            "the run's step results: input signatures and the paths writers named; for a same-name write, the project root (failureAnsweredBy)",
            "a step without an input signature, a writer without a path, or a same-name write whose failed path is not measured to be impossible, is not answered: keeps the gate",
        )
        .of(
            if failures == 0 {
                "no failure is open: there is nothing for this exit to close".to_owned()
            } else if answered {
                how_answered(answers)
            } else {
                "no: a failed call was not run again, and no write of its path or file name followed it".to_owned()
            },
            allows_if(failures > 0 && answered),
        ),
        row(
            "no warn/error log entry is open",
            "the log ring buffer, after the last verification",
            "always known",
        )
        .of(
            format!("{} open", evidence.recent_log_issues.len()),
            allows_if(evidence.recent_log_issues.is_empty()),
        ),
        row(
            "the draft does not report that the run failed",
            "the draft (isTerminalFailureReport); it can only keep the gate",
            "always known",
        )
        .of(
            if params.has_terminal_failure_report {
                "it does: the honest failure report's own exit applies"
            } else {
                "it does not"
            },
            allows_if(!params.has_terminal_failure_report),
        ),
    ];
    let opens = inputs.iter().all(|r| r.effect == Allows);
    let ask = opens && claims && !asked_before;
    inputs.push(
        row(
            "the draft claims a check passed",
            "the draft (draftClaimsCheckPassed); it only adds one ask, the notice is attached either way",
            "always known",
        )
        .of(
            match (claims, asked_before) {
                (true, true) => "yes, and it was asked once already",
                (true, false) => "yes",
                (false, _) => "no",
            },
            if ask {
                DecisionEffect::AsksOnce
            } else {
                DecisionEffect::NoEffect
            },
        ),
    );
    let offer = OfferedChecks {
        offered: params.tool_names.map_or(0, <[String]>::len),
        shell_offered: params
            .tool_names
            .is_some_and(|names| names.iter().any(|n| n == "shell_exec")),
        scan: params.tooling.and_then(|t| t.project_checks.as_ref()),
        root_scan: params
            .tooling
            .and_then(|t| t.copied_from.as_ref())
            .and_then(|c| c.checks.as_ref()),
    };
    let language = detect_supervisor_feedback_language(params.prompt);
    let nothing_can_check = nothing_in_english(&offer);
    let notice = if opens && !ask {
        Some(unverified_notice(answers, &offer, claims, language)?)
    } else {
        None
    };
    Ok(UnverifiableDecision {
        opens,
        inputs,
        ask,
        notice,
        nothing_can_check,
    })
}

/// "yes: 1 run again with the same input; 1 whose file name the same tool wrote later in another
/// directory"
fn how_answered(answers: &[FailureAnswer]) -> String {
    let parts: Vec<String> = [
        (AnswerKind::Rerun, "run again with the same input"),
        (AnswerKind::SamePath, "whose path the same writer wrote later"),
        (
            AnswerKind::SameName,
            "whose path cannot exist (a directory of it is a file) and whose file name the same tool wrote later in another directory",
        ),
    ]
    .iter()
    .filter_map(|(kind, words)| {
        let count = answers.iter().filter(|a| a.kind == *kind).count();
        (count > 0).then(|| format!("{count} {words}"))
    })
    .collect();
    format!("yes: {}", parts.join("; "))
}
