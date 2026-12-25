//! `campaign/scope-settle.ts`: what the settle path does with a scope verdict.
//!
//! The judge says whether a milestone is green and, when it is not, why. This module turns that
//! into the one thing the campaign does next, and into the words the worker reads:
//!
//! - red: bounced; the first bounce is free, later ones are charged, and a milestone whose
//!   bounces ran out is parked
//! - check-fault: the system's own check is repaired by its writer, never charged; a fault that
//!   survives the repair parks
//! - unmeasurable: an outage takes the outage path; a row the writer could not observe gets one
//!   uncharged round that names what to expose; any other machine reason gets one uncharged
//!   resubmit, then the milestone parks
//!
//! Pure: no file, clock, process or randomness.

use std::collections::{HashMap, HashSet};

use sb_contracts::tasks::test_verdict::{TaskRunIntegrity, TaskTestVerdict};
use sb_js::{JsString, cmp16};
use sb_values::agents::autonomy::terminal_key::{
    OUTAGE_TERMINALS, RED_TERMINALS, RunIntegrity, RunIntegritySource, TerminalKey, worst_terminal,
};

use super::acceptance_prompt::ACCEPTANCE_DISPUTE_PREFIX;
use super::playmode_run::PlaymodeRunEvidence;
use super::scope_types::{
    ACCEPTANCE_DIR, AcceptanceWriteFaultCause, GreenReason, GreenReasonCode, Judgement,
    ReasonClass, RequirementRow, RowOutcome, is_acceptance_test_name,
};
use super::scope_verdict::clip;

/// NUnit names a run record carries at most; a longer list was cut.
pub const FAILED_NAMES_CAP: usize = 50;

fn is_acceptance_name(name: &JsString) -> bool {
    is_acceptance_test_name(&name.to_string_lossy())
}

/// Does a red run fail only on the system's acceptance checks? Every failed name has to be an
/// acceptance test, nothing may have been left out, and a list at the cap is a cut list.
pub fn fails_only_on_acceptance(failed_names: Option<&[JsString]>, omitted: Option<f64>) -> bool {
    let Some(names) = failed_names.filter(|names| !names.is_empty()) else {
        return false;
    };
    if names.len() >= FAILED_NAMES_CAP || omitted.is_some_and(|n| n != 0.0) {
        return false;
    }
    names.iter().all(is_acceptance_name)
}

/// A worker's run record, as far as the acceptance exemption needs it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct WorkerRunRecord {
    pub found: bool,
    pub stamp_missing: Option<bool>,
    pub red_only_by_failures: Option<bool>,
    pub total: Option<f64>,
    pub failed: Option<f64>,
    pub failed_names: Option<Vec<JsString>>,
}

impl From<&PlaymodeRunEvidence> for WorkerRunRecord {
    fn from(run: &PlaymodeRunEvidence) -> Self {
        WorkerRunRecord {
            found: run.found,
            stamp_missing: run.stamp_missing,
            red_only_by_failures: run.red_only_by_failures,
            total: run.total,
            failed: run.failed,
            failed_names: run.failed_names.clone(),
        }
    }
}

/// A record red only because acceptance tests failed. Runtime exceptions, a failed process, a
/// suite that mostly never ran and counts that do not add up still fail the sprint.
pub fn record_fails_only_on_acceptance(record: Option<&WorkerRunRecord>) -> bool {
    let Some(record) = record else { return false };
    if !record.found || record.red_only_by_failures != Some(true) {
        return false;
    }
    let named = record.failed_names.as_ref().map_or(0, Vec::len);
    fails_only_on_acceptance(
        record.failed_names.as_deref(),
        Some(record.failed.unwrap_or(0.0) - named as f64),
    )
}

/// Whether a red verdict read off the tool's prose fails only on acceptance tests. When the line
/// names nothing, or names only acceptance tests and leaves some out, this attempt's fresh run
/// record decides: one with its own stamp, red only on acceptance tests, and with the counts the
/// line states.
pub fn prose_fails_only_on_acceptance(
    prose: Option<&TaskTestVerdict>,
    record: Option<&WorkerRunRecord>,
) -> bool {
    let named: Vec<JsString> = prose
        .and_then(|p| p.failed_tests.as_ref())
        .map(|names| names.iter().map(|n| n.as_str().into()).collect())
        .unwrap_or_default();
    let omitted = prose.and_then(|p| p.failed_tests_omitted).unwrap_or(0.0);
    if !named.iter().all(is_acceptance_name) {
        return false;
    }
    if !named.is_empty() && omitted == 0.0 {
        return fails_only_on_acceptance(Some(&named), Some(0.0));
    }
    let Some(record) = record else { return false };
    if !record_fails_only_on_acceptance(Some(record)) || record.stamp_missing == Some(true) {
        return false;
    }
    // The counts are the only tie between the line and the record: a red line with none is red
    // for a reason no failed name answers.
    let detail = prose.map(|p| p.detail.units()).unwrap_or(&[]);
    let Ok(Some(counts)) = re!(r"(\d+) of (\d+) tests? failed", "i").exec_u(detail) else {
        return false;
    };
    let number = |group: usize| {
        counts
            .group(detail, group)
            .map(|digits| sb_js::number::to_number(&String::from_utf16_lossy(digits)))
    };
    number(1) == record.failed && number(2) == record.total && record.total.is_some()
}

/// The run's work never reached the project: the executor's own stamp at the start of a line.
pub fn publication_lost(text: Option<&JsString>) -> bool {
    text.is_some_and(|text| {
        re!(r"(?:^|\n)\s*PUBLICATION FAILED: ", "")
            .test_u(text.units())
            .unwrap_or(false)
    })
}

/// How many of the run's `error` keys the machinery threw: all of them behind a lost publication,
/// else `Math.max(0, Math.min(errors, counted ?? 0))`.
fn thrown_errors(errors: f64, counted: Option<f64>, lost: bool) -> f64 {
    if lost {
        return errors;
    }
    let counted = counted.unwrap_or(0.0);
    if counted.is_nan() {
        return counted;
    }
    errors.min(counted).max(0.0)
}

fn errors_among(keys: &[TerminalKey]) -> usize {
    keys.iter().filter(|k| **k == TerminalKey::Error).count()
}

fn but_errors(keys: &[TerminalKey]) -> Vec<TerminalKey> {
    keys.iter()
        .copied()
        .filter(|k| *k != TerminalKey::Error)
        .collect()
}

/// The run ended on the machinery, not on the work: every `error` it carries was thrown outside
/// the worker's run, and no key of the worker's own is red.
pub fn infrastructure_only(
    integrity: Option<&TaskRunIntegrity>,
    settled_text: Option<&JsString>,
) -> bool {
    let Some(integrity) = integrity else {
        return publication_lost(settled_text);
    };
    let keys = &integrity.run.terminal_keys;
    let errors = errors_among(keys) as f64;
    if errors == 0.0 {
        return false;
    }
    let lost = publication_lost(settled_text);
    if thrown_errors(errors, integrity.infrastructure_errors, lost) < errors {
        return false;
    }
    worst_terminal(but_errors(keys)).is_none_or(|rest| !RED_TERMINALS.contains(&rest))
}

/// How a run ended once the machinery's `error` keys are set aside: with an outage or a red key
/// beside them, those keys speak. The count of thrown errors is made explicit, so the judge can
/// tell an `error` the worker's own run raised. A run decoded from legacy stamps is left as it is.
pub fn worker_integrity(
    integrity: Option<TaskRunIntegrity>,
    settled_text: Option<&JsString>,
) -> Option<TaskRunIntegrity> {
    let mut integrity = integrity?;
    if integrity.run.source != RunIntegritySource::Spine {
        return Some(integrity);
    }
    let errors = errors_among(&integrity.run.terminal_keys) as f64;
    let lost = publication_lost(settled_text);
    let thrown = thrown_errors(errors, integrity.infrastructure_errors, lost);
    if errors > 0.0 && thrown == errors {
        let rest = but_errors(&integrity.run.terminal_keys);
        if let Some(beside) = worst_terminal(rest.iter().copied())
            && (RED_TERMINALS.contains(&beside) || OUTAGE_TERMINALS.contains(&beside))
        {
            integrity.run.terminal_keys = rest;
            integrity.run.worst = beside;
            integrity.infrastructure_errors = Some(0.0);
            return Some(integrity);
        }
    }
    integrity.infrastructure_errors = Some(thrown);
    Some(integrity)
}

/// The run stopped on the provider: the worst key it carried is an outage.
pub fn ended_on_outage(integrity: Option<&RunIntegrity>) -> bool {
    let Some(integrity) = integrity else {
        return false;
    };
    let keys = std::iter::once(integrity.worst).chain(integrity.terminal_keys.iter().copied());
    worst_terminal(keys).is_some_and(|worst| OUTAGE_TERMINALS.contains(&worst))
}

/// A row the writer returned no check for. An outage measured nothing; every other cause is the
/// system's own check failing to exist. Neither is charged.
pub fn writer_fault_class(cause: AcceptanceWriteFaultCause) -> ReasonClass {
    match cause {
        AcceptanceWriteFaultCause::CallFailed | AcceptanceWriteFaultCause::NoWriter => {
            ReasonClass::Unmeasurable
        }
        _ => ReasonClass::CheckFault,
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct WorkerDispute {
    /// The test name or row id the line names.
    pub target: JsString,
    pub reason: JsString,
}

/// Lines read from the end of a report: a dispute is a closing statement.
const WORKER_LINE_WINDOW: usize = 50;

/// `ACCEPTANCE DISPUTE <test name or row id>: <reason>` lines among the last lines of the
/// worker's report, each target once (the last word on it wins). The pattern spells
/// [`ACCEPTANCE_DISPUTE_PREFIX`] with `\s+` for its space.
pub fn parse_worker_lines(output: Option<&JsString>) -> Vec<WorkerDispute> {
    let Some(output) = output.filter(|o| !o.is_empty()) else {
        return Vec::new();
    };
    let lines = re!(r"\r?\n", "")
        .split_u(output.units())
        .unwrap_or_default();
    let pattern = re!(
        r"^\s*(?:[-*>]\s*)?ACCEPTANCE\s+DISPUTE\s+([^\s:]+)\s*:\s*(\S.*)$",
        ""
    );
    let mut disputes: Vec<WorkerDispute> = Vec::new();
    for line in lines
        .iter()
        .skip(lines.len().saturating_sub(WORKER_LINE_WINDOW))
    {
        let Ok(Some(found)) = pattern.exec_u(line) else {
            continue;
        };
        let group = |i: usize| found.group(line, i).unwrap_or(&[]);
        let quotes = [u16::from(b'`'), u16::from(b'"'), u16::from(b'\'')];
        let bare: Vec<u16> = group(1)
            .iter()
            .copied()
            .filter(|u| !quotes.contains(u))
            .collect();
        let target = JsString::from_units(sb_js::trim_units(&bare).to_vec());
        let reason = clip(&JsString::from_units(group(2).to_vec()), 600);
        if target.is_empty() || reason.is_empty() {
            continue;
        }
        match disputes.iter_mut().find(|d| d.target == target) {
            Some(known) => known.reason = reason,
            None => disputes.push(WorkerDispute { target, reason }),
        }
    }
    disputes
}

#[derive(Clone, Debug, PartialEq)]
pub struct TimeBoxSplit {
    pub kept: Vec<RequirementRow>,
    pub moved: Vec<RequirementRow>,
}

/// A milestone over its time box keeps half of what is still open, in GDD order, and hands the
/// rest to a sprint split off from it. Rows that already pass stay where they are.
pub fn time_box_split(rows: &[RequirementRow]) -> TimeBoxSplit {
    let mut open: Vec<RequirementRow> = rows
        .iter()
        .filter(|row| row.last.as_ref().map(|l| l.outcome) != Some(RowOutcome::Pass))
        .cloned()
        .collect();
    sb_js::sort_by(&mut open, |a, b| {
        for d in [a.span.start - b.span.start, a.line - b.line] {
            if d != 0.0 && !d.is_nan() {
                return d;
            }
        }
        f64::from(cmp16(&a.rid, &b.rid) as i8)
    });
    let moved = open.split_off(open.len().div_ceil(2));
    TimeBoxSplit { kept: open, moved }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ResubmitWhy {
    Unbound,
    Unmeasurable,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ScopeAction {
    Advance,
    /// Red: the worker is sent back with the failing rows named.
    Bounce {
        count_attempt: bool,
    },
    /// The provider stopped the run: the existing outage path, never charged.
    Outage,
    /// Nothing the worker did is measured yet: sent back once without charge.
    ResubmitUncharged {
        why: ResubmitWhy,
    },
    /// The budget for this milestone ran out.
    Park,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct ScopeBudgets {
    /// Scope bounces already sent for this milestone.
    pub bounces: f64,
    /// Bounces past it park the milestone.
    pub max_bounces: f64,
    /// Uncharged resubmits already spent on a machine reason.
    pub resubmits: f64,
}

/// One uncharged resubmit for a measurement the machine could not take, then the milestone parks.
pub const MAX_SCOPE_RESUBMITS: f64 = 1.0;

/// What the campaign does with a verdict. A check fault that reaches this point survived its
/// repair, and the milestone parks.
pub fn next_scope_action(judgement: &Judgement, budgets: ScopeBudgets) -> ScopeAction {
    let (state, reasons) = match judgement {
        Judgement::Green { .. } => return ScopeAction::Advance,
        Judgement::NotGreen { state, reasons } => (*state, reasons),
    };
    if state == ReasonClass::Red {
        if budgets.bounces >= budgets.max_bounces {
            return ScopeAction::Park;
        }
        return ScopeAction::Bounce {
            count_attempt: budgets.bounces > 0.0,
        };
    }
    if state == ReasonClass::CheckFault {
        return ScopeAction::Park;
    }
    if reasons.iter().any(|r| {
        r.code == GreenReasonCode::Terminal
            && r.terminal.is_some_and(|t| OUTAGE_TERMINALS.contains(&t))
    }) {
        return ScopeAction::Outage;
    }
    // A row the writer could not observe: the worker is told once, uncharged. The told round is
    // red in the judge, so it never reaches this branch again.
    if !reasons.is_empty()
        && reasons
            .iter()
            .all(|r| r.code == GreenReasonCode::RowUnbound)
    {
        return ScopeAction::ResubmitUncharged {
            why: ResubmitWhy::Unbound,
        };
    }
    if budgets.resubmits < MAX_SCOPE_RESUBMITS {
        return ScopeAction::ResubmitUncharged {
            why: ResubmitWhy::Unmeasurable,
        };
    }
    ScopeAction::Park
}

pub const SCOPE_GATE_MARKER: &str = "\n\n[SCOPE GATE — latest measurement]";
const BOUNCE_TEXT_CAP: usize = 5_000;
const REASONS_LISTED: usize = 12;

/// Remove the previous scope gate block, so the prompt carries only the latest measurement.
pub fn without_scope_block(prompt: &JsString) -> JsString {
    let marker = JsString::from(SCOPE_GATE_MARKER);
    match prompt.index_of(&marker, 0) {
        Some(cut) => JsString::from_units(prompt.units().get(..cut).unwrap_or_default().to_vec()),
        None => prompt.clone(),
    }
}

fn reason_line(reason: &GreenReason, failures: &HashMap<String, JsString>) -> JsString {
    let mut out = JsString::from("- ");
    if reason.code == GreenReasonCode::RowUnbound {
        out.push_str(reason.rid.as_deref().unwrap_or("a row"));
        out.push_str(
            ": the system's check cannot observe it. Make this observable through a public type or service: ",
        );
        out.push(&clip(&reason.detail, 300));
        return out;
    }
    out.push(&clip(&reason.detail, 600));
    let Some(test) = &reason.test_name else {
        return out;
    };
    out.push_str(&format!(" [test {test}]"));
    if let Some(message) = failures.get(test)
        && reason.detail.index_of(&clip(message, 80), 0).is_none()
    {
        out.push_str(" — the check said: ");
        out.push(&clip(message, 300));
    }
    out
}

/// `text.slice(0, max)`.
fn cut_at(text: &JsString, max: usize) -> JsString {
    text.slice(0, Some(max as i64))
}

/// `revision.slice(0, 8) || "the committed tree"`.
fn short_revision(revision: &str) -> JsString {
    if revision.is_empty() {
        return "the committed tree".into();
    }
    cut_at(&revision.into(), 8)
}

/// The block appended to the prompt of a sprint the scope gate sent back: each failing row by its
/// GDD sentence, its test and what the test said. `state` and `reasons` are a not-green verdict's.
pub fn scope_bounce_text(
    state: ReasonClass,
    reasons: &[GreenReason],
    revision: &str,
    failures: &HashMap<String, JsString>,
) -> JsString {
    let mut text = JsString::from(SCOPE_GATE_MARKER);
    text.push_str("\n");
    if state == ReasonClass::Red {
        text.push_str("THE MILESTONE IS NOT GREEN on ");
        text.push(&short_revision(revision));
        text.push_str(": the system's acceptance checks of its GDD rows do not pass.");
    } else {
        text.push_str("THE MILESTONE WAS NOT MEASURED on ");
        text.push(&short_revision(revision));
        text.push_str(
            ": the system could not run its acceptance checks to a verdict. This attempt is not charged.",
        );
    }
    for reason in reasons.iter().take(REASONS_LISTED) {
        text.push_str("\n");
        text.push(&reason_line(reason, failures));
    }
    if reasons.len() > REASONS_LISTED {
        text.push_str(&format!(
            "\n- … and {} more reason(s).",
            reasons.len() - REASONS_LISTED
        ));
    }
    text.push_str(&format!(
        "\nYour own tests do not close these rows: the checks under {ACCEPTANCE_DIR} are the system's, read-only, and restored before every measurement. \
         Make the game do what each row says, then report.\n\
         If a check is wrong about the GDD, write `{ACCEPTANCE_DISPUTE_PREFIX} <test name or row id>: <why>` as one of the last lines of your report; its writer reviews it. A dispute never passes a row."
    ));
    if text.len() > BOUNCE_TEXT_CAP {
        let mut cut = cut_at(&text, BOUNCE_TEXT_CAP - 1);
        cut.push_str("…");
        return cut;
    }
    text
}

/// The scope gate's missing proofs at delivery, in the campaign's own words. The check-fault and
/// not-admitted wordings are ones the delivery budget reads as unmeasurable.
pub const SCOPE_CHECKS_FAULTED_PROOF: &str =
    "system-written acceptance checks could not be made to work";
pub const SCOPE_NOT_ADMITTED_PROOF: &str = "the acceptance run was not admitted";

#[derive(Clone, Debug, PartialEq)]
pub struct ScopeDeliveryProofs {
    pub proofs: Vec<JsString>,
    pub rows_failing: bool,
    pub checks_faulted: bool,
    pub unmeasured: bool,
}

/// Rows referred to by their GDD label (or id), a few at most.
fn row_refs(rows: &[&RequirementRow]) -> JsString {
    const MAX: usize = 3;
    let mut out = JsString::new();
    for (i, row) in rows.iter().take(MAX).enumerate() {
        if i > 0 {
            out.push_str("; ");
        }
        match &row.label {
            Some(label) => out.push(label),
            None => out.push_str(&row.rid),
        }
        out.push_str(" \"");
        out.push(&clip(&row.text, 80));
        out.push_str("\"");
    }
    if rows.len() > MAX {
        out.push_str(&format!("; and {} more", rows.len() - MAX));
    }
    out
}

fn proof(head: &str, tail: &JsString) -> JsString {
    let mut out = JsString::from(head);
    out.push(tail);
    out
}

pub struct ScopeDeliveryInput<'a> {
    pub verdict: Option<&'a Judgement>,
    pub revision: &'a str,
    pub rows: &'a [RequirementRow],
    pub check_fault_rows: &'a [RequirementRow],
}

/// What the scope gate still holds against delivery: the final milestone's failing rows, every
/// row whose check is at fault, and a final acceptance run the system could not admit.
pub fn scope_delivery_proofs(input: &ScopeDeliveryInput<'_>) -> ScopeDeliveryProofs {
    let mut proofs = Vec::new();
    let by_rid: HashMap<&str, &RequirementRow> =
        input.rows.iter().map(|r| (r.rid.as_str(), r)).collect();
    let mut rows_failing = false;
    let mut unmeasured = false;
    if let Some(Judgement::NotGreen { state, reasons }) = input.verdict {
        let recorded = |reason: Option<&GreenReason>| {
            let detail = reason.map_or_else(|| "no reason recorded".into(), |r| r.detail.clone());
            clip(&detail, 300)
        };
        let mut seen = HashSet::new();
        let red_rows: Vec<&RequirementRow> = reasons
            .iter()
            .filter(|r| r.reason_class == ReasonClass::Red)
            .filter_map(|r| r.rid.as_deref())
            .filter(|rid| seen.insert(*rid))
            .filter_map(|rid| by_rid.get(rid).copied())
            .collect();
        if !red_rows.is_empty() {
            rows_failing = true;
            let mut line =
                JsString::from(format!("{} GDD row(s) not passing on ", red_rows.len()).as_str());
            line.push(&short_revision(input.revision));
            line.push_str(": ");
            line.push(&row_refs(&red_rows));
            proofs.push(cut_at(&line, 400));
        } else if *state == ReasonClass::Red {
            rows_failing = true;
            let mut line = proof(
                "the scope gate is not green on ",
                &short_revision(input.revision),
            );
            line.push_str(": ");
            line.push(&recorded(reasons.first()));
            proofs.push(line);
        }
        let refused = reasons.iter().find(|r| {
            r.code == GreenReasonCode::RunNotAdmitted
                || (r.code == GreenReasonCode::RowUnmeasured && r.rid.is_none())
        });
        if let Some(refused) = refused {
            unmeasured = true;
            let head = format!("{SCOPE_NOT_ADMITTED_PROOF}: ");
            proofs.push(proof(&head, &recorded(Some(refused))));
        } else if *state == ReasonClass::Unmeasurable && !rows_failing {
            unmeasured = true;
            let head = format!("{SCOPE_NOT_ADMITTED_PROOF} to a verdict: ");
            proofs.push(proof(&head, &recorded(reasons.first())));
        }
    }
    let faulted: Vec<&RequirementRow> = input.check_fault_rows.iter().collect();
    if !faulted.is_empty() {
        let head = format!(
            "{SCOPE_CHECKS_FAULTED_PROOF} for {} row(s), so a person decides: ",
            faulted.len()
        );
        proofs.push(cut_at(&proof(&head, &row_refs(&faulted)), 400));
    }
    ScopeDeliveryProofs {
        proofs,
        rows_failing,
        checks_faulted: !faulted.is_empty(),
        unmeasured,
    }
}
