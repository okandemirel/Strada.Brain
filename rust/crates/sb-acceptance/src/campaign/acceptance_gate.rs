//! `campaign/acceptance-gate.ts`: one acceptance measurement. The system's own checks of a
//! milestone's GDD rows, and every row that passed before, run in one filtered batch on the
//! committed revision.
//!
//! A worker writes the records the other gates read, so nothing here is taken on trust: the
//! checks are restored from the stored bytes first (what differed is tamper), the previous record
//! is removed so the one read afterwards can only be this run's, and the record is admitted only
//! when it is this run's, ran exactly the tests asked for, skipped none, and its counts add up.
//! Failures past the record's name cap are run again in chunks until every one has a name; a
//! failure followed by a pass on its one re-run is flaky. A revision that moved while the run ran
//! measured nothing.
//!
//! The campaign injects everything that touches the editor, git or the ledger.

use std::collections::HashSet;
use std::fs;
use std::rc::Rc;

use sb_contracts::{AppError, LocalFuture};
use sb_js::json::{Object, Value};
use sb_js::number::number_to_string;
use sb_js::{JsError, JsString, jsre};
use sb_rt::{start, yield_now};

use crate::campaign::acceptance_files::{AcceptanceMaterializeMode, AcceptanceSyncResult};
use crate::campaign::playmode_run::{PLAYMODE_RUN_RECORD_REL, PlaymodeRunEvidence};
use crate::campaign::scope_settle::FAILED_NAMES_CAP;
use crate::campaign::scope_types::*;
use crate::campaign::scope_verdict::{
    ExpectedAcceptanceTest, TestAttribution, attribute_run, lower,
};

/// One filtered batch, as the campaign ran it under its own ticket.
#[derive(Clone, Debug)]
pub struct AcceptanceBatch {
    /// The id the campaign's ticket issued for this run.
    pub run_id: Option<String>,
    /// The run record read back after the run (`Recordings/tests/playmode-last.json`).
    pub record: PlaymodeRunEvidence,
    /// The tool's own output: failure messages and compile errors are only there.
    pub content: Option<JsString>,
    /// Why the campaign refused this run's evidence.
    pub refused: Option<AcceptanceRefusal>,
}

/// What `lock` answers.
#[derive(Clone)]
pub struct AcceptanceLock {
    pub acquired: bool,
    pub release: Rc<dyn Fn() -> Result<(), AppError>>,
}

/// A promise, or what a function that throws before returning one gives.
pub type Pending<T> = LocalFuture<'static, Result<T, AppError>>;

pub type RunBatch = Rc<dyn Fn(JsString) -> Pending<AcceptanceBatch>>;

pub type Restore = Rc<
    dyn Fn(
        &[AcceptanceSource],
        AcceptanceMaterializeMode,
    ) -> Result<AcceptanceSyncResult, AppError>,
>;

pub type AssemblyRefusal = Rc<dyn Fn() -> Result<Option<AcceptanceRefusal>, AppError>>;

#[derive(Clone)]
pub struct AcceptanceGateDeps {
    pub project_root: String,
    /// Runs one batch with this NUnit -testFilter. Absent: no runner is wired, and nothing is
    /// admitted.
    pub run_batch: Option<RunBatch>,
    /// The revision results bind to; "" when nothing binds the tree.
    pub revision: Rc<dyn Fn() -> Pending<String>>,
    /// Write the stored checks and the harness over whatever the folder holds, and say what
    /// differed.
    pub restore: Restore,
    /// Take ephemeral checks back out of the project.
    pub remove_ephemeral: Rc<dyn Fn() -> Result<(), AppError>>,
    /// Why no acceptance assembly can be built here, if so.
    pub assembly_refusal: Option<AssemblyRefusal>,
    /// Serialize against the other writers of the project tree.
    pub lock: Option<Rc<dyn Fn() -> Pending<AcceptanceLock>>>,
    /// After a run that wrote into the project, once the lock is let go: the campaign brings the
    /// code index up to date.
    pub after_release: Option<Rc<dyn Fn() -> Pending<()>>>,
}

/// What a measurement is asked for.
pub struct AcceptanceMeasureRequest<'a> {
    pub sources: &'a [AcceptanceSource],
    pub expected: &'a [ExpectedAcceptanceTest],
    pub mode: AcceptanceMaterializeMode,
    /// Tests that compiled in an earlier run: one that no longer does is a fail, not a check
    /// fault.
    pub compiled_before: &'a HashSet<JsString>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct AcceptanceMeasurement {
    pub run: AcceptanceRunResult,
    /// One entry per expected test, by full name, in the order first asked for.
    pub tests: Vec<(JsString, TestAttribution)>,
}

fn units(text: &str) -> Vec<u16> {
    text.encode_utf16().collect()
}

fn trim(text: &[u16]) -> JsString {
    JsString::from_units(sb_js::trim_units(text).to_vec())
}

fn text_of(parts: &[&[u16]]) -> JsString {
    JsString::from_units(parts.concat())
}

fn group_u(m: &jsre::Match, input: &[u16], i: usize) -> Vec<u16> {
    m.group(input, i).map(<[u16]>::to_vec).unwrap_or_default()
}

/// "name" lines under "Failed:" in the tool's output, each followed by its indented message.
pub fn failure_messages_in(content: Option<&JsString>) -> Result<Vec<AcceptanceFailure>, JsError> {
    let Some(content) = content.filter(|c| !c.is_empty()) else {
        return Ok(Vec::new());
    };
    let mut out = Vec::new();
    let lines = re!(r"\r?\n", "").split_u(content.units())?;
    let mut in_failed = false;
    let mut current: Option<(JsString, Vec<Vec<u16>>)> = None;
    let flush = |current: &mut Option<(JsString, Vec<Vec<u16>>)>,
                 out: &mut Vec<AcceptanceFailure>|
     -> Result<(), JsError> {
        if let Some((name, message)) = current.take() {
            let joined = message.join(&u16::from(b' '));
            let flat = re!(r"\s+", "g").replace_u(&joined, " ")?;
            out.push(AcceptanceFailure {
                name,
                message: trim(&flat),
            });
        }
        Ok(())
    };
    for line in &lines {
        if re!(r"^Failed:\s*$", "").test_u(line)? {
            in_failed = true;
            continue;
        }
        if !in_failed {
            continue;
        }
        if sb_js::trim_units(line).is_empty() {
            // A blank line closes the list only when nothing is open beneath it.
            if current.is_none() {
                in_failed = false;
            }
            continue;
        }
        let name = re!(r"^ {2}(\S.*)$", "").exec_u(line)?;
        if let Some(name) = name
            && !re!(r"^ {3,}", "").test_u(line)?
        {
            flush(&mut current, &mut out)?;
            current = Some((trim(&group_u(&name, line, 1)), Vec::new()));
            continue;
        }
        if let Some((_, message)) = &mut current
            && re!(r"^ {4,}", "").test_u(line)?
            && !re!(r"^\s*--- output ---", "").test_u(line)?
        {
            if message.join(&u16::from(b' ')).len() < 1_200 {
                message.push(sb_js::trim_units(line).to_vec());
            }
            continue;
        }
        if !re!(r"^\s", "").test_u(line)? {
            flush(&mut current, &mut out)?;
            in_failed = false;
        }
    }
    flush(&mut current, &mut out)?;
    Ok(out)
}

/// `path(line,col): error CSxxxx: message` lines that name a file under the acceptance folder.
pub fn acceptance_compile_errors_in(
    content: Option<&JsString>,
) -> Result<Vec<AcceptanceCompileError>, JsError> {
    let Some(content) = content.filter(|c| !c.is_empty()) else {
        return Ok(Vec::new());
    };
    let mut out = Vec::new();
    let mut seen: HashSet<Vec<u16>> = HashSet::new();
    let pattern = re!(
        r#"([^\s"'()]*StradaAcceptance[\\/][^\s"'()]+?\.cs)\((\d+)(?:,\d+)?\)\s*:\s*error\s+(CS\d+)\s*:\s*(.+)$"#,
        "i"
    );
    for line in re!(r"\r?\n", "").split_u(content.units())? {
        if !re!(r"error\s+CS\d+", "i").test_u(&line)? {
            continue;
        }
        let Some(found) = pattern.exec_u(&line)? else {
            continue;
        };
        let path: Vec<u16> = group_u(&found, &line, 1)
            .into_iter()
            .map(|u| {
                if u == u16::from(b'\\') {
                    u16::from(b'/')
                } else {
                    u
                }
            })
            .collect();
        // The index is found in the lowered path and applied to the path as written.
        let lowered = lower(&path);
        let needle = lower(&units(ACCEPTANCE_DIR));
        let at = lowered.windows(needle.len()).rposition(|w| w == needle);
        let rel = match at {
            Some(at) => path.get(at..).unwrap_or_default().to_vec(),
            None => path,
        };
        let number = group_u(&found, &line, 2);
        let code = group_u(&found, &line, 3);
        let colon = [u16::from(b':')];
        let key = [&rel[..], &colon, &number, &colon, &code].concat();
        if !seen.insert(key) {
            continue;
        }
        let message = trim(&group_u(&found, &line, 4)).slice(0, Some(400));
        out.push(AcceptanceCompileError {
            path: JsString::from_units(rel),
            line: Some(sb_js::number::to_number(&String::from_utf16_lossy(&number))),
            code: Some(JsString::from_units(code)),
            message,
        });
    }
    Ok(out)
}

fn refusal(kind: AcceptanceRefusalKind, detail: impl Into<JsString>) -> AcceptanceRefusal {
    AcceptanceRefusal {
        kind,
        detail: detail.into(),
    }
}

fn count(value: Option<&Value>) -> Option<f64> {
    let n = value.and_then(|v| match v {
        Value::Number(n) => Some(*n),
        _ => None,
    })?;
    (n.is_finite() && n.fract() == 0.0 && n >= 0.0).then_some(n)
}

fn or_unknown(n: Option<f64>) -> String {
    n.map_or_else(|| "?".to_owned(), number_to_string)
}

/// Does the record read back describe the run an admitted receipt vouches for? The receipt has to
/// state the counts and the very filter asked for.
pub fn acceptance_disagrees_with_receipt(
    payload: Option<&Object>,
    record: &PlaymodeRunEvidence,
    filter: &JsString,
) -> Option<String> {
    let field = |key: &str| payload.and_then(|p| p.get(key));
    let (Some(total), Some(passed), Some(failed)) = (
        count(field("total")),
        count(field("passed")),
        count(field("failed")),
    ) else {
        return Some("the acceptance run's receipt was admitted but states no counts — nothing ties the record to the run".to_owned());
    };
    let scope = field("filter")
        .and_then(Value::as_str)
        .map_or_else(JsString::new, |f| trim(f.units()));
    if scope != trim(filter.units()) {
        return Some(
            "the acceptance run's receipt names another test filter than the one asked for"
                .to_owned(),
        );
    }
    let skipped = count(field("skipped")).unwrap_or(0.0);
    let same = record.total == Some(total)
        && record.passed == Some(passed)
        && record.failed == Some(failed)
        && record.skipped.unwrap_or(0.0) == skipped;
    (!same).then(|| {
        format!(
            "the acceptance record is not the run its receipt describes (receipt: {} passed, {} failed of {}; record: {} passed, {} failed of {})",
            number_to_string(passed),
            number_to_string(failed),
            number_to_string(total),
            or_unknown(record.passed),
            or_unknown(record.failed),
            or_unknown(record.total),
        )
    })
}

/// Is this record the run that was asked for?
fn admission(
    batch: &AcceptanceBatch,
    filter: &JsString,
    expected: usize,
) -> Option<AcceptanceRefusal> {
    use AcceptanceRefusalKind as Kind;
    if let Some(refused) = &batch.refused {
        return Some(refused.clone());
    }
    let record = &batch.record;
    if !record.found {
        let stale = record.stale == Some(true);
        return Some(refusal(
            if stale {
                Kind::ForeignRecord
            } else {
                Kind::NoRecord
            },
            if stale {
                "the run record on disk is another run's (its run id or its time is not this run's)"
            } else if record.malformed == Some(true) {
                "the run left a record that is not a run record"
            } else {
                "the run left no record"
            },
        ));
    }
    if let (Some(asked), Some(named)) = (&batch.run_id, &record.run_id)
        && *named != *asked.as_str()
    {
        return Some(refusal(
            Kind::ForeignRecord,
            text_of(&[
                &units("the record names run "),
                named.units(),
                &units(", not "),
                &units(asked),
            ]),
        ));
    }
    if record.filter.as_ref().map_or(&[][..], JsString::units) != filter.units() {
        return Some(refusal(
            Kind::ForeignRecord,
            "the record's test filter is not the one this run asked for",
        ));
    }
    let total = record.total.unwrap_or(-1.0);
    let failed = record.failed.unwrap_or(-1.0);
    let passed = record.passed.unwrap_or(-1.0);
    let skipped = record.skipped.unwrap_or(0.0);
    let n = number_to_string;
    if skipped > 0.0 {
        return Some(refusal(
            Kind::Skipped,
            format!("{} of the {} test(s) were skipped", n(skipped), n(total)),
        ));
    }
    if total != expected as f64 {
        return Some(refusal(
            Kind::CountMismatch,
            format!(
                "the run counted {} test(s), not the {expected} asked for — a check that does not compile is left out of the run",
                n(total)
            ),
        ));
    }
    if passed < 0.0 || failed < 0.0 || passed + failed != total {
        return Some(refusal(
            Kind::CountMismatch,
            format!(
                "the record's counts do not add up ({} passed, {} failed of {})",
                n(passed),
                n(failed),
                n(total)
            ),
        ));
    }
    None
}

/// The names a record gives its failures, trimmed.
fn names_of(record: &PlaymodeRunEvidence) -> Vec<JsString> {
    record
        .failed_names
        .iter()
        .flatten()
        .map(|n| trim(n.units()))
        .collect()
}

struct Taken {
    batch: Result<AcceptanceBatch, JsString>,
    filter: JsString,
}

/// `runOnce`: the previous record removed, then one batch.
async fn run_once(project_root: String, run_batch: RunBatch, subset: Vec<JsString>) -> Rc<Taken> {
    // NUnit's -testFilter takes full names separated by ";".
    let parts: Vec<&[u16]> = subset.iter().map(JsString::units).collect();
    let filter = JsString::from_units(parts.join(&u16::from(b';')));
    let record = sb_js::path::join(&[&project_root, PLAYMODE_RUN_RECORD_REL]);
    if let Err(error) = remove_forced(&record) {
        let batch = Err(JsString::from(
            format!("the previous run record could not be removed ({error})").as_str(),
        ));
        return Rc::new(Taken { batch, filter });
    }
    let batch = start(run_batch(filter.clone()))
        .await
        .map_err(|e| JsString::from(e.message.as_str()));
    Rc::new(Taken { batch, filter })
}

/// `rmSync(path, { force: true })`: its error's message.
fn remove_forced(path: &str) -> Result<(), String> {
    let failed = |e: &std::io::Error, call: &str| {
        let reason = sb_log::node_fs::reason(e);
        format!("{reason}, {call} '{path}'")
    };
    match fs::symlink_metadata(path) {
        Ok(found) if found.is_dir() => Err(format!(
            "Path is a directory: rm returned EISDIR (is a directory) {path}"
        )),
        Ok(_) => match fs::remove_file(path) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(failed(&e, "unlink")),
            _ => Ok(()),
        },
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(failed(&e, "lstat")),
    }
}

/// The run, and what it says per test.
struct Outcome<'a> {
    names: Vec<JsString>,
    revision: String,
    request: &'a AcceptanceMeasureRequest<'a>,
}

impl Outcome<'_> {
    fn result(&self, mut run: AcceptanceRunResult) -> AcceptanceMeasurement {
        run.expected = self.names.clone();
        run.revision = self.revision.clone();
        let tests = attribute_run(&run, self.request.expected, self.request.compiled_before).tests;
        AcceptanceMeasurement { run, tests }
    }

    fn not_admitted(&self, why: AcceptanceRefusal, tamper: Vec<String>) -> AcceptanceMeasurement {
        self.result(AcceptanceRunResult {
            refusal: Some(why),
            tamper,
            ..AcceptanceRunResult::default()
        })
    }
}

/// Run the expected acceptance tests once and say, per test, what the run proves. A run that
/// could not be taken is a refusal, not an error: the judge reads it as not measured.
pub async fn measure_acceptance(
    deps: AcceptanceGateDeps,
    request: &AcceptanceMeasureRequest<'_>,
) -> Result<AcceptanceMeasurement, AppError> {
    use AcceptanceRefusalKind as Kind;
    let mut outcome = Outcome {
        names: request
            .expected
            .iter()
            .map(|t| trim(t.test_name.units()))
            .collect(),
        revision: String::new(),
        request,
    };

    let Some(run_batch) = deps.run_batch.clone() else {
        return Ok(outcome.not_admitted(
            refusal(Kind::NoRunner, "no acceptance runner is configured (unity_playmode_verify is not wired to the campaign)"),
            Vec::new(),
        ));
    };
    if let Some(refused) = match &deps.assembly_refusal {
        Some(assembly_refusal) => assembly_refusal()?,
        None => None,
    } {
        return Ok(outcome.not_admitted(refused, Vec::new()));
    }

    let lock = match &deps.lock {
        Some(lock) => Some(start(lock()).await?),
        None => None,
    };
    if lock.as_ref().is_some_and(|l| !l.acquired) {
        return Ok(outcome.not_admitted(
            refusal(Kind::Lock, "another writer holds the project write lock"),
            Vec::new(),
        ));
    }
    let measured = measure_locked(&deps, run_batch, &mut outcome).await;
    // The `finally`.
    if request.mode == AcceptanceMaterializeMode::Ephemeral {
        // Left behind, the next restore puts the folder right again.
        let _ = (deps.remove_ephemeral)();
    }
    if let Some(lock) = &lock {
        (lock.release)()?;
    }
    match &deps.after_release {
        Some(after_release) => start(after_release()).await?,
        None => yield_now().await,
    }
    measured
}

/// The body of the `try`.
async fn measure_locked(
    deps: &AcceptanceGateDeps,
    run_batch: RunBatch,
    outcome: &mut Outcome<'_>,
) -> Result<AcceptanceMeasurement, AppError> {
    use AcceptanceRefusalKind as Kind;
    let request = outcome.request;
    let tamper = match (deps.restore)(request.sources, request.mode) {
        Ok(synced) => synced.tamper,
        Err(error) => {
            return Ok(outcome.not_admitted(
                refusal(
                    Kind::RunnerError,
                    format!(
                        "the stored checks could not be written into the project ({})",
                        error.message
                    ),
                ),
                Vec::new(),
            ));
        }
    };
    outcome.revision = start((deps.revision)()).await?;
    if outcome.revision.is_empty() {
        return Ok(outcome.not_admitted(
            refusal(Kind::TreeMoved, "no revision binds the project tree (it has uncommitted changes, or its repository cannot be read), so no result could be bound to one"),
            tamper,
        ));
    }

    let run_once = |subset: Vec<JsString>| {
        start(run_once(
            deps.project_root.clone(),
            run_batch.clone(),
            subset,
        ))
    };

    let first = run_once(outcome.names.clone()).await;
    let batch = match &first.batch {
        Ok(batch) => batch,
        Err(error) => {
            return Ok(outcome.not_admitted(
                refusal(
                    Kind::RunnerError,
                    text_of(&[
                        &units("the acceptance run could not be taken: "),
                        error.slice(0, Some(400)).units(),
                    ]),
                ),
                tamper,
            ));
        }
    };
    let compile_errors = acceptance_compile_errors_in(batch.content.as_ref()).map_err(js_error)?;
    let mut failures = failure_messages_in(batch.content.as_ref()).map_err(js_error)?;
    let refused = admission(batch, &first.filter, outcome.names.len());
    let record = &batch.record;
    let mut failed_names = names_of(record);
    failed_names.retain(|n| !n.is_empty());
    let counted = record.failed.unwrap_or(failed_names.len() as f64);
    let unnamed = |named: usize| {
        let left = counted - named as f64;
        if left.is_nan() { left } else { left.max(0.0) }
    };
    let mut unattributed = unnamed(failed_names.len());

    // PAST THE CAP: every expected name the record did not name is run again, a chunk at a time,
    // until the failures counted are all named; an unnamed failure is never a pass.
    if refused.is_none() && unattributed > 0.0 && failed_names.len() >= FAILED_NAMES_CAP {
        let mut named: Vec<JsString> = Vec::new();
        let mut seen = HashSet::new();
        for name in &failed_names {
            if seen.insert(name.clone()) {
                named.push(name.clone());
            }
        }
        let rest: Vec<JsString> = outcome
            .names
            .iter()
            .filter(|n| !seen.contains(*n))
            .cloned()
            .collect();
        for chunk in rest.chunks(FAILED_NAMES_CAP) {
            let again = run_once(chunk.to_vec()).await;
            let Ok(taken) = &again.batch else { break };
            if admission(taken, &again.filter, chunk.len()).is_some() {
                break;
            }
            let mut more = names_of(&taken.record);
            more.retain(|n| chunk.contains(n));
            for name in &more {
                if seen.insert(name.clone()) {
                    named.push(name.clone());
                }
            }
            failures.extend(failure_messages_in(taken.content.as_ref()).map_err(js_error)?);
            if taken.record.failed.unwrap_or(0.0) > more.len() as f64 {
                break;
            }
        }
        failed_names = named;
        unattributed = unnamed(failed_names.len());
    }

    // ONE RE-RUN of what failed: a check that fails and then passes measured the harness or the
    // clock, not the game. Named failures only.
    let mut flaky: Vec<JsString> = Vec::new();
    if refused.is_none() && !failed_names.is_empty() && unattributed == 0.0 {
        let again = run_once(failed_names.clone()).await;
        if let Ok(taken) = &again.batch
            && admission(taken, &again.filter, failed_names.len()).is_none()
        {
            let still_failing: HashSet<JsString> = names_of(&taken.record).into_iter().collect();
            if taken.record.failed.unwrap_or(0.0) == still_failing.len() as f64 {
                flaky = failed_names
                    .iter()
                    .filter(|n| !still_failing.contains(*n))
                    .cloned()
                    .collect();
            }
        }
    }

    // THE TREE MOVED while the run ran: whatever it says, it does not describe one revision.
    let after = start((deps.revision)()).await?;
    if after != outcome.revision {
        let cut = |revision: &str| JsString::from(revision).slice(0, Some(8)).units().to_vec();
        let mut moved_to = cut(&after);
        if moved_to.is_empty() {
            moved_to = units("no revision");
        }
        return Ok(outcome.result(AcceptanceRunResult {
            refusal: Some(refusal(
                Kind::TreeMoved,
                text_of(&[
                    &units("the revision moved while the acceptance run ran ("),
                    &cut(&outcome.revision),
                    &units(" → "),
                    &moved_to,
                    &units(")"),
                ]),
            )),
            tamper,
            run_id: batch.run_id.clone(),
            acceptance_compile_errors: compile_errors,
            ..AcceptanceRunResult::default()
        }));
    }

    failed_names.retain(|n| !flaky.contains(n));
    Ok(outcome.result(AcceptanceRunResult {
        admitted: refused.is_none(),
        refusal: refused,
        run_id: batch.run_id.clone(),
        total: record.total,
        failed_names,
        unattributed,
        flaky,
        acceptance_compile_errors: compile_errors,
        tamper,
        failures,
        ..AcceptanceRunResult::default()
    }))
}

fn js_error(error: JsError) -> AppError {
    AppError {
        name: format!("{:?}", error.kind),
        ..AppError::new(error.message)
    }
}
