//! `src/campaign/playmode-run.test.ts`: the NUnit-derived run record the campaign reads ahead of
//! the tool's prose.

#![allow(clippy::unwrap_used)]

use std::path::PathBuf;
use std::time::{Duration, UNIX_EPOCH};

use sb_acceptance::campaign::file_freshness::FILE_MTIME_TOLERANCE_MS;
use sb_acceptance::campaign::playmode_run::*;
use sb_js::JsString;
use sb_replay::TempDir;

/// The clock the record is read at, and the mtime a record is written with.
const NOW: u64 = 1_900_000_000_000;

struct Root(TempDir);

impl Root {
    fn new() -> Self {
        Root(TempDir::new().unwrap())
    }

    fn path(&self) -> PathBuf {
        PathBuf::from(self.0.join(PLAYMODE_RUN_RECORD_REL))
    }

    /// Writes the record with the clock's own mtime.
    fn write(&self, body: &str) {
        let path = self.path();
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, body).unwrap();
        self.touch(NOW);
    }

    fn touch(&self, ms: u64) {
        std::fs::File::options()
            .write(true)
            .open(self.path())
            .unwrap()
            .set_modified(UNIX_EPOCH + Duration::from_millis(ms))
            .unwrap();
    }

    fn read(&self, since_ms: f64) -> PlaymodeRunEvidence {
        self.read_for(since_ms, None)
    }

    fn read_for(&self, since_ms: f64, run_id: Option<&str>) -> PlaymodeRunEvidence {
        read_playmode_run(&self.0.path(), since_ms, run_id, NOW as f64)
    }
}

const fn now() -> f64 {
    NOW as f64
}

fn iso(ms: f64) -> String {
    sb_js::date::to_iso_string(ms).unwrap()
}

/// A record of these properties: the later of two of a name wins, as in `{ ...a, ...b }`.
fn json(fields: &[&str]) -> String {
    format!("{{{}}}", fields.join(","))
}

fn js(text: &str) -> JsString {
    text.into()
}

fn detail(run: &PlaymodeRunEvidence) -> String {
    run.detail.as_ref().unwrap().to_string_lossy()
}

#[track_caller]
fn assert_found_green(run: &PlaymodeRunEvidence, green: bool) {
    assert!(run.found);
    assert_eq!(run.green, Some(green));
}

#[track_caller]
fn assert_stale(run: &PlaymodeRunEvidence) {
    assert!(!run.found);
    assert_eq!(run.stale, Some(true));
}

#[test]
fn all_skipped_is_not_green_a_filter_wins_and_counts_that_do_not_add_up_are_not_a_run() {
    let root = Root::new();
    root.write(
        r#"{"total":10,"passed":0,"failed":0,"skipped":10,"unfiltered":true,"filter":"OnlyOne"}"#,
    );
    let skipped = root.read(0.0);
    assert_found_green(&skipped, false);
    assert_eq!(skipped.unfiltered, Some(false));
    assert!(detail(&skipped).contains("NONE ran to a pass"));

    root.write(r#"{"total":100,"passed":3,"failed":0,"skipped":0,"unfiltered":true}"#);
    assert_found_green(&root.read(0.0), false);

    root.write(r#"{"total":117,"passed":117,"failed":0,"skipped":0,"unfiltered":true}"#);
    let all = root.read(0.0);
    assert_found_green(&all, true);
    assert_eq!(all.unfiltered, Some(true));

    // Counts that are not whole non-negative numbers are not a run record.
    root.write(r#"{"total":1,"passed":2,"failed":0,"skipped":-1,"unfiltered":true}"#);
    assert_found_green(&root.read(0.0), false);
    // An invalid explicit field is not an absent one.
    root.write(r#"{"total":10,"failed":0,"passed":"0","skipped":"10","unfiltered":true}"#);
    assert_found_green(&root.read(0.0), false);

    root.write(
        r#"{"total":2,"passed":2,"failed":0,"skipped":0,"unfiltered":true,"categories":"Smoke"}"#,
    );
    let narrowed = root.read(0.0);
    assert_found_green(&narrowed, true);
    assert_eq!(narrowed.unfiltered, Some(false));
}

#[test]
fn red_only_by_failures_is_true_only_when_the_failures_alone_make_the_record_red() {
    let root = Root::new();
    let red =
        r#""total":9,"passed":8,"failed":1,"skipped":0,"failedNames":["A.B.C"],"unfiltered":true"#;
    let expect = |run: PlaymodeRunEvidence, green: bool, only: bool| {
        assert_eq!(run.green, Some(green));
        assert_eq!(run.red_only_by_failures, Some(only));
    };
    root.write(&json(&[red, r#""result":"Failed""#]));
    expect(root.read(0.0), false, true);
    root.write(&json(&[red]));
    expect(root.read(0.0), false, true);
    // Each of these is red on its own account.
    for other in [
        r#""exceptions":2"#,
        r#""exitCode":3"#,
        r#""result":"Inconclusive""#,
        r#""total":30,"skipped":21"#,
        r#""total":10"#,
    ] {
        root.write(&json(&[red, other]));
        assert_eq!(root.read(0.0).red_only_by_failures, Some(false), "{other}");
    }
    root.write(r#"{"total":9,"passed":9,"failed":0,"skipped":0,"unfiltered":true}"#);
    expect(root.read(0.0), true, false);
}

/// The record as Strada.MCP's writePlaymodeRunRecord writes it for a red run.
fn mcp_red(fields: &str) -> String {
    let base = format!(
        r#""measuredAt":"{}","result":"Failed(Child)","total":9,"passed":8,"failed":1,"skipped":0,"failedNames":["A.B.C"],"filter":null,"categories":null,"exceptions":0,"exitCode":2,"reason":"tests-failed","unfiltered":true"#,
        iso(now())
    );
    if fields.is_empty() {
        json(&[&base])
    } else {
        json(&[&base, fields])
    }
}

#[test]
fn reads_the_producers_own_red_record_as_red_only_by_its_failures() {
    let root = Root::new();
    root.write(&mcp_red(""));
    let run = root.read(0.0);
    assert_found_green(&run, false);
    assert_eq!(run.red_only_by_failures, Some(true));
    root.write(&mcp_red(r#""result":"Failed""#));
    let run = root.read(0.0);
    assert_eq!(run.green, Some(false));
    assert_eq!(run.red_only_by_failures, Some(true));
}

#[test]
fn every_other_way_the_producers_record_can_end_stays_red_on_its_own_account() {
    let root = Root::new();
    for other in [
        // the game threw beside the failures
        r#""exceptions":1"#,
        // killed at its allowance, or any exit that is not Unity's tests-failed one
        r#""exitCode":-1"#,
        r#""exitCode":1"#,
        r#""exitCode":3,"reason":"run-failed""#,
        // exit 2 under a reason that is not the failures'
        r#""reason":"threw""#,
        r#""reason":"process-failed""#,
        // exit 2 with no failure counted is not a run red by its failures
        r#""failed":0,"passed":9,"failedNames":[]"#,
        r#""result":"Inconclusive""#,
        r#""result":"Failed(Error)""#,
    ] {
        root.write(&mcp_red(other));
        assert_eq!(root.read(0.0).red_only_by_failures, Some(false), "{other}");
    }
    // ...and the tests-failed exit never turns a record green.
    root.write(&mcp_red(
        r#""failed":0,"passed":9,"failedNames":[],"result":"Passed""#,
    ));
    assert_eq!(root.read(0.0).green, Some(false));
}

#[test]
fn absent_and_stale_are_not_evidence() {
    let root = Root::new();
    assert_eq!(root.read(0.0), PlaymodeRunEvidence::default());
    root.write(r#"{"total":10,"passed":10,"failed":0,"unfiltered":true}"#);
    root.touch(NOW - 3_600_000);
    assert_stale(&root.read(now() - 60_000.0));
}

#[test]
fn a_record_one_kernel_tick_before_the_attempt_is_fresh_and_one_past_the_allowance_is_stale() {
    let root = Root::new();
    root.write(r#"{"total":42,"passed":42,"failed":0,"skipped":0,"unfiltered":true}"#);
    // The attempt began 10 ms after the file's mtime, then past the allowance.
    assert_found_green(&root.read(now() + 10.0), true);
    assert_stale(&root.read(now() + FILE_MTIME_TOLERANCE_MS + 20.0));
}

#[test]
fn green_unfiltered_the_sentence_comes_from_the_counts_and_the_arguments() {
    let root = Root::new();
    root.write(r#"{"total":83,"passed":83,"failed":0,"skipped":0,"failedNames":[],"filter":null,"categories":null,"unfiltered":true,"measuredAt":"2026-09-10T15:00:00.000Z"}"#);
    let run = root.read(0.0);
    assert!(run.found);
    assert_eq!(run.total, Some(83.0));
    assert_eq!(run.failed, Some(0.0));
    assert_eq!(run.unfiltered, Some(true));
    assert_eq!(
        detail(&run),
        "PlayMode verification passed: 83 of 83 tests passed (unfiltered — the whole PlayMode suite)"
    );
}

#[test]
fn red_with_names_and_a_filtered_run_says_which_filter() {
    let root = Root::new();
    root.write(r#"{"total":91,"passed":89,"failed":2,"failedNames":["A.B.TollPaid_OpensTheGate","A.B.Other"],"filter":"Tollgate.*","unfiltered":false}"#);
    let run = root.read(0.0);
    assert_eq!(
        detail(&run),
        "PlayMode verification FAILED: 2 of 91 tests failed (filter: Tollgate.*)"
    );
    assert_eq!(
        run.failed_names,
        Some(vec![js("A.B.TollPaid_OpensTheGate"), js("A.B.Other")])
    );
    assert_eq!(run.unfiltered, Some(false));
    root.write(r#"{"total":0,"passed":0,"failed":0,"unfiltered":true}"#);
    assert_eq!(
        detail(&root.read(0.0)),
        "PlayMode run (NUnit): 0 tests executed (unfiltered — the whole PlayMode suite)"
    );
}

#[test]
fn never_throws_on_a_malformed_record_and_says_malformed_rather_than_silent() {
    let root = Root::new();
    for body in ["null", "42", "[]", "{", "\"green\""] {
        root.write(body);
        let run = root.read(0.0);
        assert!(!run.found);
        assert_eq!(run.malformed, Some(true));
        assert_eq!(run.green, None);
    }
    // A record missing either count is malformed, not absent.
    for body in [
        r#"{"passed":42,"unfiltered":true}"#,
        r#"{"total":42,"passed":42,"unfiltered":true}"#,
        r#"{"failed":0,"passed":42,"unfiltered":true}"#,
    ] {
        root.write(body);
        let run = root.read(0.0);
        assert!(!run.found);
        assert_eq!(run.malformed, Some(true));
    }
}

const GREEN_42: &str = r#""total":42,"passed":42,"failed":0,"skipped":0,"unfiltered":true"#;

fn measured(ms: f64) -> String {
    format!(r#""measuredAt":"{}""#, iso(ms))
}

#[test]
fn a_touched_file_does_not_refresh_yesterdays_run_the_records_own_stamp_decides() {
    let root = Root::new();
    let attempt_start = now() - 60_000.0;
    let at = |ms: f64| {
        root.write(&json(&[GREEN_42, &measured(ms)]));
        root.read(attempt_start)
    };
    // Written now (fresh mtime), measured yesterday.
    assert_stale(&at(attempt_start - 24.0 * 3_600_000.0));
    // The same record measured during the attempt is the proof it claims to be.
    assert_found_green(&at(attempt_start + 1_000.0), true);

    // An unparseable or absent stamp is reported as missing.
    root.write(&json(&[GREEN_42, r#""measuredAt":"not a date""#]));
    let run = root.read(attempt_start);
    assert_found_green(&run, true);
    assert_eq!(run.stamp_missing, Some(true));
    root.write(&json(&[GREEN_42]));
    let run = root.read(attempt_start);
    assert!(run.found);
    assert_eq!(run.stamp_missing, Some(true));
    // A stamped record carries no such flag.
    assert_eq!(at(attempt_start + 1_000.0).stamp_missing, None);

    // A runner whose clock is minutes behind still belongs to this attempt.
    assert_found_green(&at(attempt_start - 2.0 * 60_000.0), true);
    assert_stale(&at(attempt_start - 30.0 * 60_000.0));
    // The window is exactly the declared skew tolerance.
    assert_found_green(
        &at(attempt_start - (CLOCK_SKEW_TOLERANCE_MS - 1_000.0)),
        true,
    );
    assert_stale(&at(attempt_start - (CLOCK_SKEW_TOLERANCE_MS + 1_000.0)));
}

#[test]
fn rejects_a_stamp_from_the_future() {
    let root = Root::new();
    root.write(&json(&[
        GREEN_42,
        r#""measuredAt":"2099-01-01T00:00:00.000Z""#,
    ]));
    let run = root.read(now() - 60_000.0);
    assert!(run.found);
    assert_eq!(run.stamp_missing, Some(true));
}

#[test]
fn the_file_clock_is_exact_and_the_records_own_stamp_carries_the_skew_allowance() {
    let root = Root::new();
    let attempt_start = now();
    // Written before the attempt began, whatever the record says about itself.
    root.write(&json(&[GREEN_42, &measured(attempt_start + 1_000.0)]));
    root.touch(NOW - 60_000);
    assert_stale(&root.read(attempt_start));
    // Written during the attempt by a runner whose clock is two minutes behind.
    root.write(&json(&[
        GREEN_42,
        &measured(attempt_start - 2.0 * 60_000.0),
    ]));
    assert_found_green(&root.read(attempt_start), true);
}

#[test]
fn refuses_a_record_stamped_with_another_attempts_run_id_and_accepts_one_with_none() {
    let root = Root::new();
    let attempt_start = now() - 60_000.0;
    let green = [GREEN_42, &measured(attempt_start + 1_000.0)].join(",");
    let green = green.as_str();
    let mine = Some("m3-1-1700000000000");

    // A tool that does not echo the id yet behaves as before.
    root.write(&json(&[green]));
    assert_found_green(&root.read_for(attempt_start, mine), true);
    // The attempt's own id is accepted and carried.
    root.write(&json(&[green, r#""runId":"m3-1-1700000000000""#]));
    let run = root.read_for(attempt_start, mine);
    assert_found_green(&run, true);
    assert_eq!(run.run_id, Some(js("m3-1-1700000000000")));
    // Another attempt's record is not this attempt's proof.
    root.write(&json(&[green, r#""runId":"m3-0-1600000000000""#]));
    assert_stale(&root.read_for(attempt_start, mine));
    // With no expectation, an id changes nothing.
    assert_found_green(&root.read(attempt_start), true);
}

/// A green record of this moment, of `total` tests, with these properties beside its counts.
fn fresh(total: u32, passed: u32, skipped: u32, more: &str) -> String {
    let base = format!(
        r#""unfiltered":true,"measuredAt":"{}","total":{total},"passed":{passed},"failed":0,"skipped":{skipped}"#,
        iso(now())
    );
    if more.is_empty() {
        json(&[&base])
    } else {
        json(&[&base, more])
    }
}

#[test]
fn a_run_the_runner_itself_calls_failed_or_inconclusive_is_not_green() {
    let root = Root::new();
    root.write(&fresh(42, 42, 0, r#""result":"Failed""#));
    let run = root.read(0.0);
    assert_found_green(&run, false);
    assert!(detail(&run).contains("own verdict is \"Failed\""));
    root.write(&fresh(42, 42, 0, r#""result":"Inconclusive""#));
    assert_eq!(root.read(0.0).green, Some(false));
    // ...and its own "Passed" changes nothing about a run that already stands.
    root.write(&fresh(42, 42, 0, r#""result":"Passed""#));
    assert_eq!(root.read(0.0).green, Some(true));
}

#[test]
fn a_run_that_threw_is_not_green() {
    let root = Root::new();
    root.write(&fresh(42, 42, 0, r#""exceptions":2"#));
    let run = root.read(0.0);
    assert_eq!(run.green, Some(false));
    assert!(detail(&run).contains("2 runtime exception(s)"));
}

#[test]
fn a_suite_most_of_which_never_ran_is_not_a_whole_suite_pass() {
    let root = Root::new();
    root.write(&fresh(100, 1, 99, ""));
    let barely = root.read(0.0);
    assert_eq!(barely.green, Some(false));
    assert!(detail(&barely).contains("99 of 100 tests never ran"));
    // A couple of platform exclusions stand, and the verdict says so.
    root.write(&fresh(148, 146, 2, ""));
    let with_skips = root.read(0.0);
    assert_eq!(with_skips.green, Some(true));
    assert!(detail(&with_skips).contains("2 SKIPPED"));
    // ...and a run with none says nothing about skipping.
    root.write(&fresh(148, 148, 0, ""));
    assert!(!detail(&root.read(0.0)).contains("SKIPPED"));
}

#[test]
fn is_not_green_when_the_runner_exited_non_zero() {
    let root = Root::new();
    root.write(&fresh(10, 10, 0, r#""exceptions":0,"exitCode":42"#));
    let died = root.read(0.0);
    assert_eq!(died.green, Some(false));
    assert!(detail(&died).contains("the runner exited 42"));
    // Exit 0 beside the same counts is green...
    root.write(&fresh(10, 10, 0, r#""exceptions":0,"exitCode":0"#));
    assert_eq!(root.read(0.0).green, Some(true));
    // ...and a record that says nothing about its exit reads as before.
    root.write(&fresh(10, 10, 0, r#""exceptions":0"#));
    assert_eq!(root.read(0.0).green, Some(true));
}
