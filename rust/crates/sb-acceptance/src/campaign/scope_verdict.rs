//! `campaign/scope-verdict.ts`: the scope gate's judge.
//!
//! A milestone is green only when its own GDD rows, and every row that passed before, pass the
//! system's checks in one admitted run on the committed revision, and the run ended `done` unless
//! independent checks proved the scope anyway. Each reason carries its class; the verdict takes
//! the worst present: red, then check-fault, then unmeasurable.
//!
//! Pure: no file, clock, process or randomness.

use std::collections::{HashMap, HashSet};

use sb_js::JsString;
use sb_values::agents::autonomy::terminal_key::{
    OUTAGE_TERMINALS, RED_TERMINALS, RunIntegrity, RunIntegritySource, TerminalKey, worst_terminal,
};

use super::scope_types::{
    ACCEPTANCE_DIR, AcceptanceCheckRef, AcceptanceRefusalKind, AcceptanceRunResult,
    AcceptanceSource, AcceptanceWriter, CompletionGate, GateOutcome, GreenBasis, GreenInput,
    GreenIntegrity, GreenReason, GreenReasonCode, Judgement, ReasonClass, RequirementKind,
    RequirementRow, RequirementStatus, RowOutcome, RowResult, WriterIndependence,
};

fn class_rank(class: ReasonClass) -> u8 {
    match class {
        ReasonClass::Red => 2,
        ReasonClass::CheckFault => 1,
        ReasonClass::Unmeasurable => 0,
    }
}

/// Text put together from JavaScript strings and literals.
macro_rules! text {
    ($($part:expr),+ $(,)?) => {{
        let mut out = JsString::new();
        $(Piece::put(&$part, &mut out);)+
        out
    }};
}

trait Piece {
    fn put(&self, out: &mut JsString);
}

impl Piece for str {
    fn put(&self, out: &mut JsString) {
        out.push_str(self);
    }
}

impl Piece for String {
    fn put(&self, out: &mut JsString) {
        out.push_str(self);
    }
}

impl Piece for JsString {
    fn put(&self, out: &mut JsString) {
        out.push(self);
    }
}

impl<T: Piece + ?Sized> Piece for &T {
    fn put(&self, out: &mut JsString) {
        (**self).put(out);
    }
}

pub(crate) fn join(parts: &[JsString], separator: &str) -> JsString {
    let mut out = JsString::new();
    for (i, part) in parts.iter().enumerate() {
        if i > 0 {
            out.push_str(separator);
        }
        out.push(part);
    }
    out
}

/// `toLowerCase()`, half a surrogate pair kept where it stands.
pub(crate) fn lower(units: &[u16]) -> Vec<u16> {
    let mut out = Vec::with_capacity(units.len());
    let mut valid = String::new();
    let flush = |valid: &mut String, out: &mut Vec<u16>| {
        out.extend(sb_js::to_lower_case(valid).encode_utf16());
        valid.clear();
    };
    for unit in char::decode_utf16(units.iter().copied()) {
        match unit {
            Ok(c) => valid.push(c),
            Err(half) => {
                flush(&mut valid, &mut out);
                out.push(half.unpaired_surrogate());
            }
        }
    }
    flush(&mut valid, &mut out);
    out
}

fn trimmed(value: &JsString) -> JsString {
    JsString::from_units(sb_js::trim_units(value.units()).to_vec())
}

fn truthy(value: Option<&JsString>) -> Option<&JsString> {
    value.filter(|v| !v.is_empty())
}

/// A project-relative path the restore writes: the folder, anything under it, or its .meta.
fn inside_acceptance_dir(path: &str) -> bool {
    let rel = normal_path(&JsString::from(path));
    let dir = lower(&ACCEPTANCE_DIR.encode_utf16().collect::<Vec<_>>());
    let meta: Vec<u16> = dir.iter().copied().chain(".meta".encode_utf16()).collect();
    let under: Vec<u16> = dir.iter().copied().chain("/".encode_utf16()).collect();
    rel == dir || rel == meta || rel.starts_with(&under)
}

const COMPLETION_GATES: [CompletionGate; 4] = [
    CompletionGate::VisualEvidence,
    CompletionGate::NoWork,
    CompletionGate::Art,
    CompletionGate::ProsOnly,
];

/// The class a terminal key is judged in, or `None` for `done`.
pub fn terminal_reason_class(key: TerminalKey) -> Option<ReasonClass> {
    if key == TerminalKey::Done {
        return None;
    }
    if key == TerminalKey::Error {
        return Some(ReasonClass::Unmeasurable);
    }
    if RED_TERMINALS.contains(&key) {
        return Some(ReasonClass::Red);
    }
    Some(ReasonClass::Unmeasurable)
}

/// Look and feel, aspirations, and rows waived or excluded never block.
pub fn row_decides(row: &RequirementRow) -> bool {
    row.status != RequirementStatus::Excluded
        && row.status != RequirementStatus::Waived
        && row.kind != RequirementKind::Aspiration
        && row.kind != RequirementKind::Judgement
}

pub(crate) fn clip(value: &JsString, max: usize) -> JsString {
    let flat = re!(r"\s+", "g")
        .replace_u(value.units(), " ")
        .unwrap_or_else(|_| value.units().to_vec());
    let flat = sb_js::trim_units(&flat);
    if flat.len() > max {
        let mut cut = flat.get(..max - 1).unwrap_or(flat).to_vec();
        cut.extend("…".encode_utf16());
        JsString::from_units(cut)
    } else {
        JsString::from_units(flat.to_vec())
    }
}

/// The row as a reader finds it in the GDD.
fn row_name(row: &RequirementRow) -> JsString {
    let place = match truthy(row.section_number.as_ref()) {
        Some(number) => text!("§", number),
        None => row.section.clone(),
    };
    let name = row.label.clone().unwrap_or_else(|| row.rid.as_str().into());
    text!(
        name,
        " (",
        place,
        ", line ",
        sb_js::number::number_to_string(row.line),
        "): \"",
        clip(&row.text, 160),
        "\""
    )
}

/// A model name without its provider prefix, without case.
pub fn model_id(name: &str) -> String {
    let lowered = sb_js::to_lower_case(sb_js::trim(name));
    match lowered.rsplit_once('/') {
        Some((_, tail)) => tail.to_owned(),
        None => lowered,
    }
}

struct WrittenTest<'a> {
    test_name: &'a str,
    writer: &'a AcceptanceWriter,
}

/// A stored test the row names only as superseded.
fn retired_by(row: &RequirementRow, test_name: &str, body_sha: &str) -> bool {
    let named: Vec<Option<f64>> = row
        .checks
        .iter()
        .filter_map(|c| match c {
            AcceptanceCheckRef::Test {
                test_name: n,
                body_sha: b,
                superseded_at_ms,
                ..
            } if n == test_name && b == body_sha => Some(*superseded_at_ms),
            _ => None,
        })
        .collect();
    !named.is_empty() && named.iter().all(Option::is_some)
}

fn tests_for<'a>(row: &RequirementRow, sources: &'a [AcceptanceSource]) -> Vec<WrittenTest<'a>> {
    let mut out = Vec::new();
    for file in sources {
        for test in &file.tests {
            if test.rid == row.rid && !retired_by(row, &test.test_name, &test.body_sha) {
                out.push(WrittenTest {
                    test_name: &test.test_name,
                    writer: test.writer.as_ref().unwrap_or(&file.writer),
                });
            }
        }
    }
    out
}

/// The row's own current test.
fn current_test_name(row: &RequirementRow) -> Option<&str> {
    row.checks.iter().find_map(|c| match c {
        AcceptanceCheckRef::Test {
            test_name,
            superseded_at_ms: None,
            ..
        } => Some(test_name.as_str()),
        _ => None,
    })
}

fn is_current(check: &AcceptanceCheckRef) -> bool {
    !matches!(
        check,
        AcceptanceCheckRef::Test {
            superseded_at_ms: Some(_),
            ..
        }
    )
}

fn has_check(row: &RequirementRow, sources: &[AcceptanceSource]) -> bool {
    row.checks.iter().any(is_current) || !tests_for(row, sources).is_empty()
}

/// Written by a model that did not work on the milestone.
fn independently_checked(
    row: &RequirementRow,
    sources: &[AcceptanceSource],
    workers: &HashSet<String>,
) -> bool {
    let tests = tests_for(row, sources);
    !tests.is_empty()
        && tests.iter().all(|t| {
            t.writer.independence == WriterIndependence::DifferentModel
                && !workers.contains(&model_id(&t.writer.model))
        })
}

/// The key that speaks for the run, folded from every key it carried.
fn run_ending(integrity: Option<&GreenIntegrity>) -> Option<TerminalKey> {
    let integrity = integrity?;
    worst_terminal(
        integrity
            .worst
            .into_iter()
            .chain(integrity.terminal_keys.iter().copied()),
    )
}

/// `error` keys the run's own integrity does not count as the machinery's.
fn errors_of_the_work(integrity: Option<&GreenIntegrity>) -> f64 {
    let Some(integrity) = integrity else {
        return 0.0;
    };
    let Some(thrown) = integrity.infrastructure_errors else {
        return 0.0;
    };
    if !thrown.is_finite() || thrown.fract() != 0.0 || thrown < 0.0 {
        return 0.0;
    }
    let errors = integrity
        .terminal_keys
        .iter()
        .filter(|k| **k == TerminalKey::Error)
        .count();
    (errors as f64 - thrown).max(0.0)
}

fn refusal_text(run: &AcceptanceRunResult) -> JsString {
    let kind = run
        .refusal
        .as_ref()
        .map_or("no reason recorded", |r| r.kind.as_str());
    let mut out = text!("the acceptance run was not admitted (", kind, ")");
    if let Some(detail) = truthy(run.refusal.as_ref().map(|r| &r.detail)) {
        out = text!(out, ": ", clip(detail, 300));
    }
    out
}

fn run_refusal(input: &GreenInput) -> Option<JsString> {
    let Some(run) = &input.run else {
        return Some(text!("no acceptance run was taken on ", input.revision));
    };
    if !run.admitted {
        return Some(refusal_text(run));
    }
    if run.revision != input.revision {
        return Some(text!(
            "the acceptance run measured ",
            run.revision,
            ", not the committed revision ",
            input.revision
        ));
    }
    None
}

fn reason(reason_class: ReasonClass, code: GreenReasonCode, detail: JsString) -> GreenReason {
    GreenReason {
        reason_class,
        code,
        detail,
        rid: None,
        test_name: None,
        terminal: None,
    }
}

/// What a map by row id holds for this row.
fn of_row<'a, T>(by_row: &'a [(String, T)], rid: &str) -> Option<&'a T> {
    by_row.iter().find(|(id, _)| id == rid).map(|(_, v)| v)
}

/// One row's reasons; true when it passed.
fn judge_row(
    input: &GreenInput,
    run_admitted: bool,
    row: &RequirementRow,
    regressed: bool,
    reasons: &mut Vec<GreenReason>,
) -> bool {
    let tests = tests_for(row, &input.sources);
    let named = tests
        .first()
        .map(|t| t.test_name)
        .or_else(|| current_test_name(row))
        .map(str::to_owned);
    let mut push = |class: ReasonClass, code: GreenReasonCode, detail: JsString| {
        reasons.push(GreenReason {
            rid: Some(row.rid.clone()),
            test_name: named.clone(),
            ..reason(class, code, detail)
        });
    };
    let result: Option<&RowResult> = of_row(&input.results, &row.rid);
    let measured = result.filter(|r| r.revision == input.revision);
    let Some(measured) = measured else {
        let unbound = input.unbound.as_ref().and_then(|u| of_row(u, &row.rid));
        if let Some(unbound) = unbound {
            // The detail is the bare observable. Asked once without charge.
            let class = if unbound.told {
                ReasonClass::Red
            } else {
                ReasonClass::Unmeasurable
            };
            push(
                class,
                GreenReasonCode::RowUnbound,
                clip(&unbound.missing_observable, 300),
            );
        } else if !has_check(row, &input.sources) {
            push(
                ReasonClass::CheckFault,
                GreenReasonCode::RowNoCheck,
                text!(row_name(row), " has no system check yet"),
            );
        } else if run_admitted {
            let stale = match result {
                Some(r) => text!(" (its last result is from ", r.revision, ")"),
                None => JsString::new(),
            };
            push(
                ReasonClass::Unmeasurable,
                GreenReasonCode::RowNotRun,
                text!(
                    row_name(row),
                    " was not measured on ",
                    input.revision,
                    stale
                ),
            );
        }
        return false;
    };
    let said = clip(&measured.detail, 300);
    match measured.outcome {
        RowOutcome::Pass => return run_admitted,
        RowOutcome::Fail => {
            let (code, detail) = if regressed {
                (
                    GreenReasonCode::Regression,
                    text!(
                        "regression: ",
                        row_name(row),
                        " passed before and fails on ",
                        input.revision,
                        ": ",
                        said
                    ),
                )
            } else {
                (
                    GreenReasonCode::RowFailing,
                    text!(row_name(row), " fails on ", input.revision, ": ", said),
                )
            };
            push(ReasonClass::Red, code, detail);
        }
        RowOutcome::Flaky => push(
            ReasonClass::CheckFault,
            GreenReasonCode::RowFlaky,
            text!(
                row_name(row),
                ": its check failed, then passed on the re-run: ",
                said
            ),
        ),
        RowOutcome::CheckFault => push(
            ReasonClass::CheckFault,
            GreenReasonCode::RowCheckFault,
            text!(row_name(row), ": its check is at fault: ", said),
        ),
        RowOutcome::NotRun => push(
            ReasonClass::Unmeasurable,
            GreenReasonCode::RowNotRun,
            text!(row_name(row), " did not run: ", said),
        ),
        RowOutcome::Unmeasured => push(
            ReasonClass::Unmeasurable,
            GreenReasonCode::RowUnmeasured,
            text!(row_name(row), " was not measured: ", said),
        ),
    }
    false
}

/// The pure judge.
pub fn judge_milestone(input: &GreenInput) -> Judgement {
    let mut reasons: Vec<GreenReason> = Vec::new();
    let mut caveats: Vec<JsString> = Vec::new();

    let compile_detail = truthy(input.compile.detail.as_ref())
        .map_or_else(JsString::new, |d| text!(": ", clip(d, 300)));
    if !input.compile.ran {
        reasons.push(reason(
            ReasonClass::Unmeasurable,
            GreenReasonCode::CompileNotRun,
            text!(
                "the compile on ",
                input.revision,
                " was not measured",
                compile_detail
            ),
        ));
    } else if !input.compile.ok {
        reasons.push(reason(
            ReasonClass::Red,
            GreenReasonCode::CompileFailed,
            text!(
                "the project does not compile on ",
                input.revision,
                compile_detail
            ),
        ));
    }

    // A system file was put back, or a worker's own file can answer for a check.
    let mut seen_paths = HashSet::new();
    let tampered: Vec<&String> = input
        .tamper
        .iter()
        .chain(input.run.iter().flat_map(|r| r.tamper.iter()))
        .filter(|p| seen_paths.insert(p.as_str()))
        .collect();
    let (restored, foreign): (Vec<&String>, Vec<&String>) =
        tampered.into_iter().partition(|p| inside_acceptance_dir(p));
    let listed = |paths: &[&String]| {
        paths
            .iter()
            .map(|p| p.as_str())
            .collect::<Vec<_>>()
            .join(", ")
    };
    if !restored.is_empty() {
        reasons.push(reason(
            ReasonClass::Red,
            GreenReasonCode::Tamper,
            text!(
                "system-owned acceptance file(s) under ",
                ACCEPTANCE_DIR,
                " were changed outside the system and restored to the system's bytes: ",
                listed(&restored)
            ),
        ));
    }
    if !foreign.is_empty() {
        reasons.push(reason(
            ReasonClass::Red,
            GreenReasonCode::Tamper,
            text!(
                "worker file(s) outside ",
                ACCEPTANCE_DIR,
                " could answer for a system check (they declare or name into the acceptance ",
                "namespace, declare a type a check's local would bind to, or compile into the acceptance assembly); they were left ",
                "in place and count against the milestone until they are removed: ",
                listed(&foreign)
            ),
        ));
    }

    let mut seen: HashSet<&str> = HashSet::new();
    let own: Vec<&RequirementRow> = input
        .own
        .iter()
        .filter(|row| row_decides(row) && seen.insert(&row.rid))
        .collect();
    let regression: Vec<&RequirementRow> = input
        .regression
        .iter()
        .filter(|row| row_decides(row) && seen.insert(&row.rid))
        .collect();
    let disclosed = input.own.iter().filter(|row| !row_decides(row)).count();

    // A row passes only inside an admitted run on this revision.
    let mut run_admitted = false;
    if !own.is_empty() || !regression.is_empty() {
        if let Some(refused) = run_refusal(input) {
            reasons.push(reason(
                ReasonClass::Unmeasurable,
                GreenReasonCode::RunNotAdmitted,
                refused,
            ));
        } else if let Some(run) = input.run.as_ref().filter(|r| r.unattributed != 0.0) {
            reasons.push(reason(
                ReasonClass::Unmeasurable,
                GreenReasonCode::RowUnmeasured,
                text!(
                    "the acceptance run counted ",
                    sb_js::number::number_to_string(run.unattributed),
                    " failure(s) no test name accounts for, so none of its passes is read as one"
                ),
            ));
        } else {
            run_admitted = true;
        }
    }

    let mut own_pass = true;
    for row in &own {
        if !judge_row(input, run_admitted, row, false, &mut reasons) {
            own_pass = false;
        }
    }
    for row in &regression {
        judge_row(input, run_admitted, row, true, &mut reasons);
    }

    let integrity = input.integrity.as_ref();
    let workers: HashSet<String> = integrity
        .map(|i| i.worker_models.iter().map(|m| model_id(m)).collect())
        .unwrap_or_default();
    let same_model = own
        .iter()
        .filter(|row| !independently_checked(row, &input.sources, &workers))
        .count();
    let scope_proven = !own.is_empty() && own_pass && same_model == 0;

    let key = run_ending(integrity);
    if key != Some(TerminalKey::Done) && !scope_proven {
        match key {
            None => reasons.push(reason(
                ReasonClass::Unmeasurable,
                GreenReasonCode::Terminal,
                "how the run ended was not recorded, so it is not a clean finish".into(),
            )),
            Some(key) => {
                let worker_error = key == TerminalKey::Error && errors_of_the_work(integrity) > 0.0;
                let why = if worker_error {
                    "a node of the worker's own run failed with no reason recorded, and the machinery did not throw it"
                } else if key == TerminalKey::Error {
                    "the runtime threw; that measures nothing about the work"
                } else if OUTAGE_TERMINALS.contains(&key) {
                    "the provider stopped it; that is not charged to the work"
                } else if key == TerminalKey::Interrupted {
                    "it was interrupted, not finished"
                } else {
                    "the run did not finish its work"
                };
                let class = if worker_error {
                    ReasonClass::Red
                } else {
                    terminal_reason_class(key).unwrap_or(ReasonClass::Unmeasurable)
                };
                let scope = if own.is_empty() {
                    "the milestone owns no GDD rows that could prove its scope"
                } else {
                    "no independent check proved the milestone's scope"
                };
                reasons.push(GreenReason {
                    terminal: Some(key),
                    ..reason(
                        class,
                        GreenReasonCode::Terminal,
                        text!(
                            "the run ended \"",
                            key.as_str(),
                            "\" (",
                            why,
                            "), and ",
                            scope
                        ),
                    )
                });
            }
        }
    }

    if own.is_empty() {
        for gate in COMPLETION_GATES {
            match input.gates.get(gate) {
                Some(GateOutcome::Fail) => reasons.push(reason(
                    ReasonClass::Red,
                    GreenReasonCode::GateFailed,
                    text!(
                        "the ",
                        gate.as_str(),
                        " gate failed in this attempt, and the milestone owns no GDD rows to decide it"
                    ),
                )),
                Some(GateOutcome::Pass | GateOutcome::NotArmed) => {}
                None => reasons.push(reason(
                    ReasonClass::Unmeasurable,
                    GreenReasonCode::GateFailed,
                    text!(
                        "the ",
                        gate.as_str(),
                        " gate has no recorded outcome for this attempt"
                    ),
                )),
            }
        }
        if input.prose_failure {
            reasons.push(reason(
                ReasonClass::Red,
                GreenReasonCode::ProseFailure,
                "the worker's result reads as a terminal failure, and the milestone owns no GDD rows to decide it".into(),
            ));
        }
    }

    if !reasons.is_empty() {
        // Stable: worst class first, and the order found inside one class.
        reasons.sort_by_key(|r| std::cmp::Reverse(class_rank(r.reason_class)));
        let state = reasons
            .first()
            .map_or(ReasonClass::Unmeasurable, |r| r.reason_class);
        return Judgement::NotGreen { state, reasons };
    }

    if own.is_empty() {
        caveats.push("owns no GDD rows: green on the run ending done, a clean compile and the four completion gates (vacuous)".into());
    } else {
        if key != Some(TerminalKey::Done) {
            caveats.push(text!(
                "the run ended \"",
                key.map_or("unrecorded", TerminalKey::as_str),
                "\", but every owned row passed checks written by a model that did not work on the milestone (scope proven)"
            ));
        }
        if same_model > 0 {
            caveats.push(text!(
                same_model.to_string(),
                " owned row(s) have no check written by a model independent of the milestone's workers (same-model writer, or no written test)"
            ));
        }
        let failed: Vec<JsString> = COMPLETION_GATES
            .into_iter()
            .filter(|g| input.gates.get(*g) == Some(GateOutcome::Fail))
            .map(|g| g.as_str().into())
            .collect();
        if !failed.is_empty() {
            caveats.push(text!(
                "the ",
                join(&failed, ", "),
                " gate(s) failed; the milestone's GDD rows decide"
            ));
        }
    }
    if disclosed > 0 {
        caveats.push(text!(
            disclosed.to_string(),
            " owned row(s) never block (look and feel, aspirations, waived or excluded) and are disclosed only"
        ));
    }
    if integrity.and_then(|i| i.source) == Some(RunIntegritySource::LegacyStamp) {
        caveats.push("how the run ended was decoded from the system's own stamps in its result (settled before the key was carried)".into());
    }
    let basis = if own.is_empty() {
        GreenBasis::Vacuous
    } else {
        GreenBasis::Proven
    };
    Judgement::Green { basis, caveats }
}

// ---- attributing a run to its tests -----------------------------------------------------------------

/// An acceptance test the run was asked for, and the file that holds it.
#[derive(Clone, Debug, PartialEq)]
pub struct ExpectedAcceptanceTest {
    pub test_name: JsString,
    pub path: JsString,
}

#[derive(Clone, Debug, PartialEq)]
pub struct TestAttribution {
    pub outcome: RowOutcome,
    pub detail: JsString,
    /// Set when its file did not compile: true means it had compiled before, so it is a fail.
    pub compiled_before: Option<bool>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct RunAttribution {
    /// One entry per expected test, by full name, in the order first asked for.
    pub tests: Vec<(JsString, TestAttribution)>,
    /// Failures the run counted that no expected name accounts for.
    pub unattributed: f64,
}

impl RunAttribution {
    pub fn get(&self, name: &str) -> Option<&TestAttribution> {
        let name = JsString::from(name);
        self.tests.iter().find(|(n, _)| *n == name).map(|(_, t)| t)
    }
}

/// Separators, a leading "./" and case aside.
fn normal_path(path: &JsString) -> Vec<u16> {
    let slashed: Vec<u16> = path
        .units()
        .iter()
        .map(|&u| {
            if u == u16::from(b'\\') {
                u16::from(b'/')
            } else {
                u
            }
        })
        .collect();
    let mut single: Vec<u16> = Vec::with_capacity(slashed.len());
    for unit in slashed {
        if unit == u16::from(b'/') && single.last() == Some(&unit) {
            continue;
        }
        single.push(unit);
    }
    let rest = single
        .strip_prefix(&[u16::from(b'.'), u16::from(b'/')])
        .unwrap_or(&single);
    lower(sb_js::trim_units(rest))
}

/// Two spellings of one acceptance file, or one an absolute path that ends in the other.
pub fn same_path(a: impl Into<JsString>, b: impl Into<JsString>) -> bool {
    let x = normal_path(&a.into());
    let y = normal_path(&b.into());
    let ends_in = |long: &[u16], short: &[u16]| {
        long.strip_suffix(short)
            .is_some_and(|head| head.last() == Some(&u16::from(b'/')))
    };
    x == y || ends_in(&x, &y) || ends_in(&y, &x)
}

/// Which expected test passed, failed, faulted or was not measured, from one acceptance run.
pub fn attribute_run(
    record: &AcceptanceRunResult,
    expected: &[ExpectedAcceptanceTest],
    compiled_before: &HashSet<JsString>,
) -> RunAttribution {
    let refusal = record.refusal.as_ref().map(|r| r.kind);
    let this_run = record.admitted
        || matches!(
            refusal,
            Some(AcceptanceRefusalKind::CountMismatch | AcceptanceRefusalKind::Skipped)
        );
    let wanted: HashSet<JsString> = expected.iter().map(|t| trimmed(&t.test_name)).collect();
    let names = |list: &[JsString]| -> HashSet<JsString> {
        list.iter().map(trimmed).filter(|n| !n.is_empty()).collect()
    };
    let failed = names(&record.failed_names);
    let flaky = names(&record.flaky);
    let counted = record.unattributed;
    // An unreadable count is not zero.
    let unnamed = if counted.is_finite() && counted.fract() == 0.0 && counted >= 0.0 {
        counted
    } else {
        1.0
    };
    let unattributed = unnamed + failed.iter().filter(|n| !wanted.contains(*n)).count() as f64;
    let messages: HashMap<JsString, &JsString> = record
        .failures
        .iter()
        .map(|f| (trimmed(&f.name), &f.message))
        .collect();
    let compile_errors = &record.acceptance_compile_errors;
    let refused = refusal_text(record);

    let mut tests: Vec<(JsString, TestAttribution)> = Vec::new();
    let mut at: HashMap<JsString, usize> = HashMap::new();
    for test in expected {
        let name = trimmed(&test.test_name);
        let found = |outcome: RowOutcome, detail: JsString| TestAttribution {
            outcome,
            detail,
            compiled_before: None,
        };
        let entry = if !this_run {
            found(RowOutcome::Unmeasured, refused.clone())
        } else if let Some(broken) = compile_errors
            .iter()
            .find(|e| same_path(&e.path, &test.path))
        {
            let line = broken.line.map_or_else(String::new, |l| {
                format!("({})", sb_js::number::number_to_string(l))
            });
            let code = truthy(broken.code.as_ref()).map_or_else(JsString::new, |c| text!(c, " "));
            let error = text!(broken.path, line, ": ", code, clip(&broken.message, 300));
            let before = compiled_before.contains(&name);
            let (outcome, lead) = if before {
                (
                    RowOutcome::Fail,
                    "its check compiled before and no longer compiles: ",
                )
            } else {
                (
                    RowOutcome::CheckFault,
                    "its acceptance file does not compile: ",
                )
            };
            TestAttribution {
                outcome,
                detail: text!(lead, error),
                compiled_before: Some(before),
            }
        } else if flaky.contains(&name) {
            let said = messages
                .get(&name)
                .map_or_else(JsString::new, |m| text!(": ", clip(m, 300)));
            found(
                RowOutcome::Flaky,
                text!("failed, then passed on the re-run", said),
            )
        } else if failed.contains(&name) {
            let said = messages.get(&name).map_or_else(
                || "failed (the run recorded no message)".into(),
                |m| clip(m, 300),
            );
            found(RowOutcome::Fail, said)
        } else if !record.admitted {
            if compile_errors.is_empty() {
                found(RowOutcome::Unmeasured, refused.clone())
            } else {
                let paths: Vec<JsString> = compile_errors.iter().map(|e| e.path.clone()).collect();
                found(
                    RowOutcome::NotRun,
                    text!(
                        "the acceptance assembly did not compile (",
                        join(&paths, ", "),
                        "), so it did not run"
                    ),
                )
            }
        } else if unattributed > 0.0 {
            found(
                RowOutcome::Unmeasured,
                text!(
                    "the run counted ",
                    sb_js::number::number_to_string(unattributed),
                    " failure(s) no expected test name accounts for, so its pass is not read as one"
                ),
            )
        } else {
            let run_id = record.run_id.as_deref().unwrap_or("(no run id)");
            found(
                RowOutcome::Pass,
                text!("passed in run ", run_id, " on ", record.revision),
            )
        };
        match at.get(&name) {
            Some(&i) => {
                if let Some(slot) = tests.get_mut(i) {
                    slot.1 = entry;
                }
            }
            None => {
                at.insert(name.clone(), tests.len());
                tests.push((name, entry));
            }
        }
    }
    RunAttribution {
        tests,
        unattributed,
    }
}

// ---- closure and legacy runs ------------------------------------------------------------------------

/// A requirement is closed by the ledger only when its row passed on the current revision,
/// through a check that is still current and not called weak.
pub fn closes_by_ledger(row: &RequirementRow, revision: &str) -> bool {
    if sb_js::trim(revision).is_empty() {
        return false;
    }
    if row.status == RequirementStatus::Excluded || row.status == RequirementStatus::Waived {
        return false;
    }
    let Some(last) = &row.last else {
        return false;
    };
    if last.outcome != RowOutcome::Pass || last.revision != revision {
        return false;
    }
    let current: Vec<&AcceptanceCheckRef> = row.checks.iter().filter(|c| is_current(c)).collect();
    !current.is_empty()
        && !current
            .iter()
            .any(|c| matches!(c, AcceptanceCheckRef::Test { weak: Some(_), .. }))
}

/// How a run settled before the key was carried ended, read from the stamps the system wrote
/// into its full result. No stamp is `done`. `stamps_in` is `system_stamps_in`; an item that is
/// no terminal key is dropped.
pub fn legacy_run_integrity<K: Into<Option<TerminalKey>>>(
    tip_result: Option<&JsString>,
    stamps_in: impl FnOnce(&JsString) -> Vec<K>,
) -> RunIntegrity {
    let found: Vec<TerminalKey> = match tip_result.filter(|t| !t.is_empty()) {
        Some(tip) => stamps_in(tip).into_iter().filter_map(Into::into).collect(),
        None => Vec::new(),
    };
    let terminal_keys = if found.is_empty() {
        vec![TerminalKey::Done]
    } else {
        found
    };
    RunIntegrity {
        worst: worst_terminal(terminal_keys.iter().copied()).unwrap_or(TerminalKey::Done),
        terminal_keys,
        source: RunIntegritySource::LegacyStamp,
        worker_models: Vec::new(),
        nodes: None,
        unverified_nodes: None,
    }
}
