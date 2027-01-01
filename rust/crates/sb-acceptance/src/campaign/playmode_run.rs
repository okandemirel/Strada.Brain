//! `campaign/playmode-run.ts`: the last PlayMode run as the NUnit file states it.
//!
//! The delivery gate's verdict comes from `Recordings/tests/playmode-last.json`, which the
//! verification tool writes from the results it parsed. When that file is fresh for the sprint it
//! is the verdict; the tool's prose stays the fallback. The clock is passed in.

use std::fs;
use std::path::Path;

use sb_js::JsString;
use sb_js::json::{Object, Value};
use sb_js::number::number_to_string;

use super::file_freshness::written_before;

/// `join("Recordings", "tests", "playmode-last.json")`.
pub const PLAYMODE_RUN_RECORD_REL: &str = "Recordings/tests/playmode-last.json";

/// How far behind the attempt's start a record's own stamp may be and still belong to this
/// attempt: the runner can be another machine.
pub const CLOCK_SKEW_TOLERANCE_MS: f64 = 5.0 * 60_000.0;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct PlaymodeRunEvidence {
    /// No failure, at least one pass, and counts that add up.
    pub green: Option<bool>,
    /// Red only because tests failed: read as passes, the failures would leave a green record.
    pub red_only_by_failures: Option<bool>,
    pub found: bool,
    pub stale: Option<bool>,
    /// The file exists but is not a run record.
    pub malformed: Option<bool>,
    /// The record carries no usable `measuredAt` of its own.
    pub stamp_missing: Option<bool>,
    /// The run id the writer stamped, when it stamped one.
    pub run_id: Option<JsString>,
    pub total: Option<f64>,
    pub passed: Option<f64>,
    pub failed: Option<f64>,
    pub skipped: Option<f64>,
    pub failed_names: Option<Vec<JsString>>,
    pub unfiltered: Option<bool>,
    pub filter: Option<JsString>,
    pub measured_at: Option<JsString>,
    /// One sentence in the shape the gate and the report print.
    pub detail: Option<JsString>,
}

#[cfg(unix)]
fn mtime_ms(meta: &fs::Metadata) -> Option<f64> {
    use std::os::unix::fs::MetadataExt;
    Some(meta.mtime() as f64 * 1000.0 + meta.mtime_nsec() as f64 / 1e6)
}

#[cfg(not(unix))]
fn mtime_ms(meta: &fs::Metadata) -> Option<f64> {
    let since = meta.modified().ok()?.duration_since(std::time::UNIX_EPOCH);
    let since = since.ok()?;
    Some(since.as_secs() as f64 * 1e3 + f64::from(since.subsec_nanos()) / 1e6)
}

fn not_found() -> PlaymodeRunEvidence {
    PlaymodeRunEvidence::default()
}

fn stale() -> PlaymodeRunEvidence {
    PlaymodeRunEvidence {
        stale: Some(true),
        ..not_found()
    }
}

fn malformed() -> PlaymodeRunEvidence {
    PlaymodeRunEvidence {
        malformed: Some(true),
        ..not_found()
    }
}

/// A string of the record that holds more than white space.
fn worded(value: Option<&Value>) -> Option<&JsString> {
    value
        .and_then(Value::as_str)
        .filter(|s| !sb_js::trim_units(s.units()).is_empty())
}

fn trimmed(value: &JsString) -> JsString {
    JsString::from_units(sb_js::trim_units(value.units()).to_vec())
}

/// A finite number of the record.
fn num(value: Option<&Value>) -> Option<f64> {
    value.and_then(Value::as_number).filter(|n| n.is_finite())
}

fn whole(v: f64) -> bool {
    v.is_finite() && v.fract() == 0.0 && v >= 0.0
}

/// A sentence put together from literals and the record's own strings.
fn sentence(parts: &[&[u16]]) -> JsString {
    JsString::from_units(parts.concat())
}

fn units(text: &str) -> Vec<u16> {
    text.encode_utf16().collect()
}

pub fn read_playmode_run(
    project_root: &str,
    since_ms: f64,
    expect_run_id: Option<&str>,
    now_ms: f64,
) -> PlaymodeRunEvidence {
    let path = sb_js::path::join(&[project_root, PLAYMODE_RUN_RECORD_REL]);
    let path = Path::new(&path);
    if !path.exists() {
        return not_found();
    }
    let Some(mtime) = fs::metadata(path).ok().as_ref().and_then(mtime_ms) else {
        return not_found();
    };
    // One read, one object: the stamp and the counts must come from the same record.
    let Ok(bytes) = fs::read(path) else {
        return not_found();
    };
    // The file clock is this machine's, so a file written before the attempt began is a previous
    // attempt's result; the skew allowance is for the record's own stamp only.
    if written_before(mtime, since_ms) {
        return stale();
    }
    let parsed = sb_js::json::parse(&String::from_utf8_lossy(&bytes));
    let Some(raw) = parsed.as_ref().ok().and_then(Value::as_object) else {
        return malformed();
    };
    evidence_of(raw, since_ms, expect_run_id, now_ms)
}

fn evidence_of(
    raw: &Object,
    since_ms: f64,
    expect_run_id: Option<&str>,
    now_ms: f64,
) -> PlaymodeRunEvidence {
    // A record from another attempt is not this attempt's proof. The id is compared only when
    // both sides have one.
    let run_id = worded(raw.get("runId")).map(trimmed);
    if let (Some(expected), Some(stamped)) = (expect_run_id, &run_id)
        && !expected.is_empty()
        && stamped.units() != units(expected)
    {
        return stale();
    }
    let stamped = raw.get("measuredAt").and_then(measured_at_ms);
    if stamped.is_some_and(|at| at + CLOCK_SKEW_TOLERANCE_MS < since_ms) {
        return stale();
    }
    // A stamp from the future is no stamp.
    let stamp_missing = stamped.is_none_or(|at| at > now_ms + CLOCK_SKEW_TOLERANCE_MS);
    let (Some(total), Some(failed)) = (num(raw.get("total")), num(raw.get("failed"))) else {
        return malformed();
    };
    // An invalid explicit field is not an absent one.
    let invalid_field = ["passed", "skipped"]
        .iter()
        .any(|key| raw.get(*key).is_some() && num(raw.get(*key)).is_none());
    let passed = num(raw.get("passed")).unwrap_or(total - failed);
    let skipped = num(raw.get("skipped")).unwrap_or(0.0);
    let categories = worded(raw.get("categories"));
    // `categories` narrows a run exactly as `filter` does.
    let filter = worded(raw.get("filter")).or(categories);
    // A filter string beside the `unfiltered` flag wins.
    let unfiltered =
        raw.get("unfiltered").and_then(Value::as_bool) == Some(true) && filter.is_none();
    let consistent = !invalid_field
        && whole(total)
        && whole(passed)
        && whole(failed)
        && whole(skipped)
        && (passed + failed + skipped == total
            || (num(raw.get("skipped")).is_none() && passed + failed == total));
    // Without coercion: a name that is not a string is dropped, the failed count is what is read.
    let failed_names: Vec<JsString> = raw
        .get("failedNames")
        .and_then(Value::as_array)
        .unwrap_or(&[])
        .iter()
        .filter_map(|name| worded(Some(name)))
        .take(50)
        .cloned()
        .collect();
    // The producer's own verdict and exit outrank the counts printed beside them.
    let overall = raw
        .get("result")
        .and_then(Value::as_str)
        .map(trimmed)
        .unwrap_or_default();
    let exit_code = num(raw.get("exitCode"));
    let process_failed = raw.get("exitCode").is_some() && exit_code != Some(0.0);
    let overall_says_pass = overall.is_empty()
        || re!(r"^(?:passed|success|succeeded|ok)$", "i")
            .test_u(overall.units())
            .unwrap_or(false);
    let exceptions = num(raw.get("exceptions")).unwrap_or(0.0);
    // Unity exits 2 when tests failed and states the run "Failed(Child)": a red run's own
    // signature is not a red of its own beside its failures.
    let reason = raw.get("reason").and_then(Value::as_str).map(trimmed);
    let exit_of_failures = exit_code == Some(2.0)
        && reason
            .as_ref()
            .is_none_or(|r| r.units() == units("tests-failed"));
    let result_of_failures = overall_says_pass
        || re!(r"^failed(?:\(child\))?$", "i")
            .test_u(overall.units())
            .unwrap_or(false);
    // A suite most of which never ran is not a whole-suite pass.
    let mostly_skipped = skipped > passed;

    let scope = if unfiltered {
        units("unfiltered — the whole PlayMode suite")
    } else {
        let narrowed = filter.or_else(|| raw.get("categories").and_then(Value::as_str));
        let narrowed = narrowed.map_or_else(|| units("narrowed"), |n| n.units().to_vec());
        [units("filter: "), narrowed].concat()
    };
    let said = |text: String| sentence(&[&units(&text), &units(" ("), &scope, &units(")")]);
    let n = number_to_string;
    let detail = if total == 0.0 {
        said("PlayMode run (NUnit): 0 tests executed".to_owned())
    } else if !consistent {
        said(format!(
            "PlayMode run (NUnit): counts do not add up — {} passed, {} failed, {} skipped of {}",
            n(passed),
            n(failed),
            n(skipped),
            n(total)
        ))
    } else if failed == 0.0 && passed == 0.0 {
        said(format!(
            "PlayMode run (NUnit): {} test(s) collected, NONE ran to a pass — {} skipped",
            n(total),
            n(skipped)
        ))
    } else if !overall_says_pass {
        sentence(&[
            &units("PlayMode run (NUnit): the runner's own verdict is \""),
            overall.units(),
            &units(&format!("\" — {} of {} passed (", n(passed), n(total))),
            &scope,
            &units(")"),
        ])
    } else if exceptions > 0.0 {
        said(format!(
            "PlayMode run (NUnit): {} runtime exception(s) during the run — {} of {} passed",
            n(exceptions),
            n(passed),
            n(total)
        ))
    } else if process_failed {
        said(format!(
            "PlayMode run (NUnit): the runner exited {} — {} of {} passed",
            exit_code.map_or_else(|| "with an unreadable code".to_owned(), n),
            n(passed),
            n(total)
        ))
    } else if mostly_skipped {
        said(format!(
            "PlayMode run (NUnit): {} of {} tests never ran — {} passed",
            n(skipped),
            n(total),
            n(passed)
        ))
    } else if failed == 0.0 {
        let left_out = if skipped > 0.0 {
            format!(", {} SKIPPED", n(skipped))
        } else {
            String::new()
        };
        said(format!(
            "PlayMode verification passed: {} of {} tests passed{left_out}",
            n(passed),
            n(total)
        ))
    } else {
        said(format!(
            "PlayMode verification FAILED: {} of {} tests failed",
            n(failed),
            n(total)
        ))
    };

    PlaymodeRunEvidence {
        found: true,
        run_id,
        stamp_missing: stamp_missing.then_some(true),
        green: Some(
            consistent
                && failed == 0.0
                && passed > 0.0
                && overall_says_pass
                && exceptions == 0.0
                && !mostly_skipped
                && !process_failed,
        ),
        red_only_by_failures: Some(
            consistent
                && failed > 0.0
                && result_of_failures
                && exceptions == 0.0
                && (!process_failed || exit_of_failures)
                && skipped <= passed + failed,
        ),
        total: Some(total),
        passed: Some(passed),
        failed: Some(failed),
        skipped: num(raw.get("skipped")),
        failed_names: Some(failed_names),
        unfiltered: Some(unfiltered),
        filter: filter.cloned(),
        measured_at: raw.get("measuredAt").and_then(Value::as_str).cloned(),
        detail: Some(detail),
        stale: None,
        malformed: None,
    }
}

/// An ISO timestamp the writer stamped, or `None` when it is absent or unreadable.
pub fn measured_at_ms(value: &Value) -> Option<f64> {
    let text = worded(Some(value))?;
    Some(sb_js::date::parse(&text.to_string_lossy())).filter(|ms| ms.is_finite())
}

/// Why a suite record is not the run an admitted receipt describes, or `None` when it is.
///
/// The producer's receipt states the counts it read and the scope it ran; the record is a file in
/// the project that anything can write. A receipt that states no counts binds nothing, and one
/// for a narrowed run is not the whole suite.
pub fn suite_disagrees_with_receipt(
    payload: Option<&Object>,
    run: &PlaymodeRunEvidence,
) -> Option<JsString> {
    let field = |key: &str| payload.and_then(|p| p.get(key));
    let count = |key: &str| field(key).and_then(Value::as_number).filter(|n| whole(*n));
    let (Some(total), Some(passed), Some(failed)) =
        (count("total"), count("passed"), count("failed"))
    else {
        return Some(
            "the suite receipt was admitted but states no counts — nothing ties the record to the run"
                .into(),
        );
    };
    let narrowed = worded(field("filter")).or_else(|| worded(field("categories")));
    if let Some(narrowed) = narrowed {
        let narrowed = trimmed(narrowed).slice(0, Some(80));
        return Some(sentence(&[
            &units("the suite receipt says the run was narrowed ("),
            narrowed.units(),
            &units("), not the whole suite"),
        ]));
    }
    let skipped = count("skipped").unwrap_or(0.0);
    let same = run.total == Some(total)
        && run.passed == Some(passed)
        && run.failed == Some(failed)
        && run.skipped.unwrap_or(0.0) == skipped;
    if same {
        return None;
    }
    let n = number_to_string;
    let or_unknown = |v: Option<f64>| v.map_or_else(|| "?".to_owned(), n);
    Some(
        format!(
            "the suite record is not the run the receipt describes (receipt: {} passed, {} failed of {}; record: {} passed, {} failed of {})",
            n(passed),
            n(failed),
            n(total),
            or_unknown(run.passed),
            or_unknown(run.failed),
            or_unknown(run.total)
        )
        .as_str()
        .into(),
    )
}
