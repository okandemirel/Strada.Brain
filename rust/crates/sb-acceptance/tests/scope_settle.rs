//! `src/campaign/scope-settle.test.ts`: what the settle path does with a scope verdict. Invented
//! rows only.
//!
//! The prose verdicts are those `deriveTestVerdict` of the original gave, read from the recorded
//! cases. `UNMEASURABLE_PROOF_RE` stands here as a copy until `campaign-manager` is ported.

#![allow(clippy::unwrap_used)]

use std::collections::HashMap;
use std::path::PathBuf;

use sb_acceptance::campaign::playmode_run::PlaymodeRunEvidence;
use sb_acceptance::campaign::scope_settle::*;
use sb_acceptance::campaign::scope_types::*;
use sb_acceptance::campaign::scope_verdict::judge_milestone;
use sb_contracts::tasks::test_verdict::{TaskRunIntegrity, TaskTestVerdict};
use sb_js::JsString;
use sb_js::json::Value;
use sb_values::agents::autonomy::terminal_key::{RunIntegrity, RunIntegritySource, TerminalKey};

fn js(text: &str) -> JsString {
    text.into()
}

fn lossy(text: &JsString) -> String {
    text.to_string_lossy()
}

fn row(label: &str, start: u32, outcome: Option<RowOutcome>) -> RequirementRow {
    RequirementRow {
        rid: format!("req-{start:03}-abcdef{start}"),
        encoded: js(label),
        label: Some(js(label)),
        text: js(&format!(
            "{label}: the lantern must glow when the ferry docks."
        )),
        section: js("Ferry Rules"),
        section_path: None,
        section_number: None,
        line: f64::from(start),
        span: RowSpan {
            start: f64::from(start),
            end: f64::from(start + 10),
        },
        kind: RequirementKind::Rule,
        source: RequirementSource::Extracted,
        bounds: None,
        owner: None,
        ownership: Vec::new(),
        status: RequirementStatus::Open,
        excluded_because: None,
        waiver: None,
        checks: Vec::new(),
        last: outcome.map(|outcome| RowResult {
            revision: "r".into(),
            run_id: None,
            at_ms: 1.0,
            outcome,
            detail: js(""),
            compiled_before: None,
            check_sha: None,
            passed_with: None,
        }),
        gdd_sha256: "sha".into(),
        gdd_revision: 1.0,
    }
}

fn reason(class: ReasonClass, code: GreenReasonCode, detail: &str) -> GreenReason {
    GreenReason {
        reason_class: class,
        code,
        detail: js(detail),
        rid: None,
        test_name: None,
        terminal: None,
    }
}

fn red(detail: &str) -> GreenReason {
    reason(ReasonClass::Red, GreenReasonCode::RowFailing, detail)
}

fn not_green(state: ReasonClass, reasons: Vec<GreenReason>) -> Judgement {
    Judgement::NotGreen { state, reasons }
}

const A1: &str = "Strada.Acceptance.M1.Acceptance_M1.R001_abc";
const A2: &str = "Strada.Acceptance.M1.Acceptance_M1.R002_abc";

#[test]
fn is_true_only_for_a_complete_list_of_acceptance_names_under_the_cap() {
    let names = vec![js(A1), js(A2)];
    assert!(fails_only_on_acceptance(Some(&names), Some(0.0)));
    assert!(fails_only_on_acceptance(Some(&names), None));
    let mixed = [names.clone(), vec![js("Ferry.Tests.Dock.Opens")]].concat();
    assert!(!fails_only_on_acceptance(Some(&mixed), Some(0.0)));
    assert!(!fails_only_on_acceptance(Some(&names), Some(1.0)));
    assert!(!fails_only_on_acceptance(Some(&[]), Some(0.0)));
    assert!(!fails_only_on_acceptance(None, Some(0.0)));
    let capped: Vec<JsString> = (0..FAILED_NAMES_CAP)
        .map(|i| js(&format!("Strada.Acceptance.M1.Acceptance_M1.R{i}_x")))
        .collect();
    assert!(!fails_only_on_acceptance(Some(&capped), Some(0.0)));
}

/// `deriveTestVerdict` of one line of the verification tool, as the original gave it.
fn prose(line: &str) -> (TaskTestVerdict, Option<bool>) {
    let fixture = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../fixtures/sb-acceptance/W6-ACC3/cases-settle.json");
    let cases = sb_replay::load(&fixture).unwrap();
    let case = cases
        .iter()
        .find(|c| {
            c.op == "derive"
                && c.input.get("line").and_then(Value::as_str) == Some(&JsString::from(line))
        })
        .unwrap();
    let sb_replay::Outcome::Ok(got) = &case.expect else {
        panic!("a verdict");
    };
    let verdict = TaskTestVerdict {
        detail: got.get("detail").and_then(Value::as_str).unwrap().clone(),
        failed_tests: got
            .get("failedTests")
            .and_then(Value::as_array)
            .map(|names| names.iter().map(|n| lossy(n.as_str().unwrap())).collect()),
        failed_tests_omitted: got.get("failedTestsOmitted").and_then(Value::as_number),
        ..Default::default()
    };
    (verdict, got.get("testsGreen").and_then(Value::as_bool))
}

fn worker_record(change: impl FnOnce(&mut WorkerRunRecord)) -> WorkerRunRecord {
    let mut record = WorkerRunRecord {
        found: true,
        stamp_missing: None,
        red_only_by_failures: Some(true),
        total: Some(9.0),
        failed: Some(1.0),
        failed_names: Some(vec![js(A1)]),
    };
    change(&mut record);
    record
}

fn waived(verdict: &TaskTestVerdict, record: Option<&WorkerRunRecord>) -> bool {
    prose_fails_only_on_acceptance(Some(verdict), record)
}

#[test]
fn the_whole_suite_line_names_nothing_the_attempts_record_of_the_same_run_decides() {
    let (unfiltered, _) = prose(
        "PlayMode verification FAILED: 1 of 9 tests failed (unfiltered — the whole PlayMode suite).",
    );
    assert_eq!(unfiltered.failed_tests, None);
    assert!(waived(&unfiltered, Some(&worker_record(|_| ()))));
    // No record, a record of another run, one red for another reason, one with no stamp of its
    // own, or a mixed one.
    assert!(!waived(&unfiltered, None));
    for record in [
        worker_record(|r| r.total = Some(12.0)),
        worker_record(|r| r.red_only_by_failures = Some(false)),
        worker_record(|r| r.stamp_missing = Some(true)),
        worker_record(|r| r.failed_names = Some(vec![js("Ferry.Tests.Dock.Opens")])),
    ] {
        assert!(!waived(&unfiltered, Some(&record)), "{record:?}");
    }
    // A failure the record counts and does not name could be anything.
    let (two, _) = prose(
        "PlayMode verification FAILED: 2 of 9 tests failed (unfiltered — the whole PlayMode suite).",
    );
    assert!(!waived(
        &two,
        Some(&worker_record(|r| r.failed = Some(2.0)))
    ));
}

#[test]
fn a_red_line_with_no_counts_is_tied_to_no_record_so_no_record_waives_it() {
    for line in [
        "EditMode tests all passed, but the game threw while running. A passing assertion does not mean nothing broke.",
        "PlayMode verification FAILED: the scene did not load",
        "PlayMode verification FAILED: no test executed, because the project does not compile — the test assembly was never built. Fix these first:",
    ] {
        let (verdict, green) = prose(line);
        assert_eq!(green, Some(false), "{line}");
        assert!(!waived(&verdict, Some(&worker_record(|_| ()))), "{line}");
    }
}

#[test]
fn a_line_that_names_its_tests_decides_by_them() {
    let (named, _) = prose(&format!(
        "PlayMode verification FAILED: 2 of 2 tests failed (filter: {A1};{A2})"
    ));
    assert!(waived(&named, None));
    let (mixed, _) = prose(&format!(
        "PlayMode verification FAILED: 2 of 2 tests failed (filter: {A1};Ferry.Tests.Dock.Opens)"
    ));
    let record = worker_record(|r| {
        r.total = Some(2.0);
        r.failed = Some(2.0);
        r.failed_names = Some(vec![js(A1), js(A2)]);
    });
    assert!(!waived(&mixed, Some(&record)));
}

#[test]
fn a_line_that_names_only_acceptance_tests_and_leaves_some_out_the_record_names_the_rest() {
    let six: Vec<String> = (0..6)
        .map(|i| format!("Strada.Acceptance.M1.Acceptance_M1.R00{i}_cccccc"))
        .collect();
    let (cut, _) = prose(&format!(
        "PlayMode verification FAILED: 6 of 6 tests failed (filter: {})",
        six.join(";")
    ));
    assert_eq!(cut.failed_tests_omitted, Some(1.0));
    assert!(!waived(&cut, None));
    let record = worker_record(|r| {
        r.total = Some(6.0);
        r.failed = Some(6.0);
        r.failed_names = Some(six.iter().map(|n| js(n)).collect());
    });
    assert!(waived(&cut, Some(&record)));
}

#[test]
fn record_fails_only_on_acceptance_every_failure_named_and_nothing_else_red() {
    let only = |record: WorkerRunRecord| record_fails_only_on_acceptance(Some(&record));
    assert!(only(worker_record(|_| ())));
    assert!(!only(worker_record(
        |r| r.red_only_by_failures = Some(false)
    )));
    assert!(!only(worker_record(|r| r.found = false)));
    assert!(!only(worker_record(|r| r.failed = Some(2.0))));
    assert!(!record_fails_only_on_acceptance(None));
    // A record as `read_playmode_run` gives it.
    let run = PlaymodeRunEvidence {
        found: true,
        red_only_by_failures: Some(true),
        failed: Some(1.0),
        failed_names: Some(vec![js(A1)]),
        ..Default::default()
    };
    assert!(only(WorkerRunRecord::from(&run)));
}

// ---- how the run ended ------------------------------------------------------------------------------

fn integrity(keys: &[TerminalKey], thrown: Option<f64>) -> TaskRunIntegrity {
    TaskRunIntegrity {
        run: RunIntegrity {
            terminal_keys: keys.to_vec(),
            worst: keys[0],
            source: RunIntegritySource::Spine,
            worker_models: Vec::new(),
            nodes: None,
            unverified_nodes: None,
        },
        infrastructure_errors: thrown,
    }
}

use TerminalKey::{Done, Error, MaxStepsReached, ProviderAbort, ProviderQuota, TaskStuck};

fn machinery(keys: &[TerminalKey], thrown: Option<f64>, text: &str) -> bool {
    infrastructure_only(Some(&integrity(keys, thrown)), Some(&js(text)))
}

#[test]
fn an_error_the_node_bridge_threw_is_the_machinerys_one_of_the_workers_own_is_not() {
    assert!(machinery(&[Error], Some(1.0), ""));
    assert!(machinery(&[Error, Done], Some(1.0), ""));
    assert!(!machinery(&[Error], None, ""));
    assert!(!machinery(&[Error, Error], Some(1.0), ""));
    assert!(!machinery(&[Error, TaskStuck], Some(1.0), ""));
    assert!(!machinery(&[Done], None, ""));
}

#[test]
fn a_lost_publication_counts_as_the_machinerys() {
    let stamp = "PUBLICATION FAILED: the workspace commit threw before the work reached the project (EIO). The workspace is kept for salvage.";
    let lost = |text: &str| publication_lost(Some(&js(text)));
    assert!(lost(stamp));
    assert!(lost(&format!("Done.\n\n{stamp}")));
    assert!(!lost("I wrote a note saying PUBLICATION FAILED: maybe"));
    assert!(machinery(&[Error], None, stamp));
    assert!(infrastructure_only(None, Some(&js(stamp))));
    assert!(!machinery(&[Error, MaxStepsReached], None, stamp));
}

#[test]
fn an_outage_is_the_worst_key_only_when_no_red_key_is_there() {
    let outage = |keys: &[TerminalKey]| ended_on_outage(Some(&integrity(keys, None).run));
    assert!(outage(&[ProviderQuota]));
    assert!(outage(&[ProviderAbort, Done]));
    assert!(!outage(&[ProviderQuota, TaskStuck]));
    assert!(!ended_on_outage(None));
}

#[test]
fn worker_integrity_gives_the_machinerys_errors_way_and_makes_the_count_explicit() {
    let settle = |keys: &[TerminalKey], thrown: Option<f64>, text: &str| {
        worker_integrity(Some(integrity(keys, thrown)), Some(&js(text))).unwrap()
    };
    // An outage behind a bridge throw is an outage.
    let outage = settle(&[Error, ProviderQuota], Some(1.0), "");
    assert_eq!(outage.run.worst, ProviderQuota);
    assert_eq!(outage.run.terminal_keys, [ProviderQuota]);
    assert!(ended_on_outage(Some(&outage.run)));
    assert!(!ended_on_outage(Some(
        &integrity(&[Error, ProviderQuota], Some(1.0)).run
    )));
    // A red key beside it speaks too; nothing beside it stays the machinery's error.
    assert_eq!(
        settle(&[Error, TaskStuck], Some(1.0), "").run.worst,
        TaskStuck
    );
    let done = settle(&[Error, Done], Some(1.0), "");
    assert_eq!(done.run.worst, Error);
    assert_eq!(done.infrastructure_errors, Some(1.0));
    // An error nobody counted as thrown is the worker's.
    let own = settle(&[Error, ProviderQuota], None, "");
    assert_eq!(own.run.worst, Error);
    assert_eq!(own.infrastructure_errors, Some(0.0));
    // The executor's lost-publication stamp counts every error as thrown.
    let stamp = "PUBLICATION FAILED: the workspace commit threw.";
    assert_eq!(
        settle(&[Error, ProviderAbort], None, stamp).run.worst,
        ProviderAbort
    );
    // Legacy stamps carry no count and are left alone.
    let mut legacy = integrity(&[Error], None);
    legacy.run.source = RunIntegritySource::LegacyStamp;
    assert_eq!(
        worker_integrity(Some(legacy.clone()), Some(&js(""))),
        Some(legacy)
    );
    assert_eq!(worker_integrity(None, Some(&js(""))), None);
}

#[test]
fn an_outage_of_the_writer_is_unmeasurable_every_other_cause_is_a_check_fault() {
    use AcceptanceWriteFaultCause::*;
    assert_eq!(writer_fault_class(CallFailed), ReasonClass::Unmeasurable);
    assert_eq!(writer_fault_class(NoWriter), ReasonClass::Unmeasurable);
    for cause in [Lint, Unparseable, Missing, NoRow, Budget] {
        assert_eq!(writer_fault_class(cause), ReasonClass::CheckFault);
    }
}

#[test]
fn reads_disputes_from_the_end_of_the_report_one_per_target() {
    let report = [
        "Implemented the dock.",
        "ACCEPTANCE DISPUTE req-002-abcdef: the GDD says only lit piers, the check also requires a lantern",
        "- ACCEPTANCE DISPUTE Strada.Acceptance.M1.Acceptance_M1.R003_ccc: it times out before the ferry arrives",
        "ACCEPTANCE DISPUTE req-002-abcdef: second thoughts — the check boots the wrong scene",
    ]
    .join("\n");
    let dispute = |target: &str, reason: &str| WorkerDispute {
        target: js(target),
        reason: js(reason),
    };
    assert_eq!(
        parse_worker_lines(Some(&js(&report))),
        [
            dispute(
                "req-002-abcdef",
                "second thoughts — the check boots the wrong scene"
            ),
            dispute(
                "Strada.Acceptance.M1.Acceptance_M1.R003_ccc",
                "it times out before the ferry arrives"
            ),
        ]
    );
}

#[test]
fn ignores_a_dispute_buried_before_the_last_fifty_lines() {
    let mut lines = vec!["ACCEPTANCE DISPUTE req-001-x: early".to_owned()];
    lines.extend((0..60).map(|i| format!("line {i}")));
    assert_eq!(parse_worker_lines(Some(&js(&lines.join("\n")))), []);
}

#[test]
fn keeps_half_of_the_rows_that_do_not_pass_in_gdd_order() {
    let (pass, fail) = (Some(RowOutcome::Pass), Some(RowOutcome::Fail));
    let rows = [
        row("EF-6", 60, fail),
        row("EF-1", 10, pass),
        row("EF-3", 30, fail),
        row("EF-2", 20, pass),
        row("EF-4", 40, fail),
        row("EF-5", 50, None),
    ];
    let split = time_box_split(&rows);
    let labels = |rows: &[RequirementRow]| -> Vec<String> {
        rows.iter()
            .map(|r| lossy(r.label.as_ref().unwrap()))
            .collect()
    };
    assert_eq!(labels(&split.kept), ["EF-3", "EF-4"]);
    assert_eq!(labels(&split.moved), ["EF-5", "EF-6"]);
}

const BUDGETS: ScopeBudgets = ScopeBudgets {
    bounces: 0.0,
    max_bounces: 2.0,
    resubmits: 0.0,
};

fn resubmitted(resubmits: f64) -> ScopeBudgets {
    ScopeBudgets {
        resubmits,
        ..BUDGETS
    }
}

#[test]
fn red_a_free_bounce_a_charged_one_then_park() {
    let j = not_green(ReasonClass::Red, vec![red("EF-2 fails")]);
    let after = |bounces: f64| next_scope_action(&j, ScopeBudgets { bounces, ..BUDGETS });
    assert_eq!(
        after(0.0),
        ScopeAction::Bounce {
            count_attempt: false
        }
    );
    assert_eq!(
        after(1.0),
        ScopeAction::Bounce {
            count_attempt: true
        }
    );
    assert_eq!(after(2.0), ScopeAction::Park);
}

#[test]
fn a_check_fault_that_survived_its_repair_parks_an_outage_takes_the_outage_path() {
    let fault = reason(ReasonClass::CheckFault, GreenReasonCode::RowCheckFault, "x");
    assert_eq!(
        next_scope_action(&not_green(ReasonClass::CheckFault, vec![fault]), BUDGETS),
        ScopeAction::Park
    );
    let outage = GreenReason {
        terminal: Some(ProviderQuota),
        ..reason(
            ReasonClass::Unmeasurable,
            GreenReasonCode::Terminal,
            "quota",
        )
    };
    assert_eq!(
        next_scope_action(
            &not_green(ReasonClass::Unmeasurable, vec![outage]),
            resubmitted(5.0)
        ),
        ScopeAction::Outage
    );
}

#[test]
fn unmeasurable_an_unbound_round_is_free_a_machine_reason_resubmits_once() {
    let unbound = GreenReason {
        rid: Some("r1".into()),
        ..reason(
            ReasonClass::Unmeasurable,
            GreenReasonCode::RowUnbound,
            "the pier",
        )
    };
    assert_eq!(
        next_scope_action(
            &not_green(ReasonClass::Unmeasurable, vec![unbound]),
            resubmitted(1.0)
        ),
        ScopeAction::ResubmitUncharged {
            why: ResubmitWhy::Unbound
        }
    );
    let refused = reason(
        ReasonClass::Unmeasurable,
        GreenReasonCode::RunNotAdmitted,
        "no runner",
    );
    let j = not_green(ReasonClass::Unmeasurable, vec![refused]);
    assert_eq!(
        next_scope_action(&j, BUDGETS),
        ScopeAction::ResubmitUncharged {
            why: ResubmitWhy::Unmeasurable
        }
    );
    assert_eq!(next_scope_action(&j, resubmitted(1.0)), ScopeAction::Park);
}

#[test]
fn green_advances() {
    let green = Judgement::Green {
        basis: GreenBasis::Proven,
        caveats: Vec::new(),
    };
    assert_eq!(next_scope_action(&green, BUDGETS), ScopeAction::Advance);
}

#[test]
fn names_each_failing_row_its_test_and_what_the_check_said_and_how_to_dispute() {
    let test = "Strada.Acceptance.M1.Acceptance_M1.R002_x";
    let reasons = [
        GreenReason {
            rid: Some("r2".into()),
            test_name: Some(test.into()),
            ..red(
                "EF-2 (§2, line 8): \"EF-2: A rider must board only from a lit pier.\" fails on abc: expected lit",
            )
        },
        GreenReason {
            rid: Some("r1".into()),
            ..reason(
                ReasonClass::Unmeasurable,
                GreenReasonCode::RowUnbound,
                "the pier the ferry is docked at",
            )
        },
    ];
    let failures = HashMap::from([(test.to_owned(), js("Expected: lit But was: dark"))]);
    let block = scope_bounce_text(ReasonClass::Red, &reasons, "abcdef1234567890", &failures);
    let text = lossy(&block);
    assert!(text.starts_with(SCOPE_GATE_MARKER));
    for part in [
        "EF-2: A rider must board only from a lit pier.",
        "[test Strada.Acceptance.M1.Acceptance_M1.R002_x]",
        "Expected: lit But was: dark",
        "Make this observable through a public type or service: the pier the ferry is docked at",
        "ACCEPTANCE DISPUTE <test name or row id>: <why>",
        "abcdef12",
    ] {
        assert!(text.contains(part), "{part}");
    }
    let prompt = js(&format!("do the work{text}"));
    assert_eq!(without_scope_block(&prompt), js("do the work"));
    let again = format!("{}{text}", lossy(&without_scope_block(&prompt)));
    assert_eq!(again.split(SCOPE_GATE_MARKER).count(), 2);
}

/// `UNMEASURABLE_PROOF_RE` of `campaign-manager.ts`.
fn unmeasurable(proof: &JsString) -> bool {
    sb_js::Regex::new(
        r"(?:the built player was never run on a machine that can run it|the GDD coverage audit did not run|no tool for it in this run|the compile check did not run|the player build did not run|no compile verifier is configured|no player builder is configured|no player runner is configured|unity_build_player is not registered|no test verifier is configured|unity_playmode_verify is not registered|the built player was never played to a verdict|system-written acceptance checks could not be made to work|the acceptance run was not admitted)",
        "i",
    )
    .unwrap()
    .test(&lossy(proof))
    .unwrap()
}

#[test]
fn names_the_failing_rows_the_check_faults_and_a_refused_run() {
    let r1 = row("EF-1", 10, None);
    let r2 = row("EF-2", 20, None);
    let verdict = not_green(
        ReasonClass::Red,
        vec![
            GreenReason {
                rid: Some(r1.rid.clone()),
                ..red("EF-1 fails")
            },
            reason(
                ReasonClass::Unmeasurable,
                GreenReasonCode::RunNotAdmitted,
                "the acceptance run was not admitted (no-runner)",
            ),
        ],
    );
    let out = scope_delivery_proofs(&ScopeDeliveryInput {
        verdict: Some(&verdict),
        revision: "0123456789abcdef",
        rows: &[r1, r2.clone()],
        check_fault_rows: &[r2],
    });
    assert!(out.rows_failing);
    assert!(out.checks_faulted);
    assert!(out.unmeasured);
    let proofs: Vec<String> = out.proofs.iter().map(lossy).collect();
    assert!(proofs[0].starts_with("1 GDD row(s) not passing on 01234567: EF-1"));
    let admitted = out
        .proofs
        .iter()
        .find(|p| lossy(p).starts_with(SCOPE_NOT_ADMITTED_PROOF))
        .unwrap();
    let faulted = out
        .proofs
        .iter()
        .find(|p| lossy(p).starts_with(SCOPE_CHECKS_FAULTED_PROOF))
        .unwrap();
    assert!(lossy(faulted).contains("EF-2"));
    // A check nobody could make work, and a run the system could not admit, revive twice and
    // then ask a person; a failing row is the game's and does not.
    assert!(unmeasurable(faulted));
    assert!(unmeasurable(admitted));
    assert!(!unmeasurable(&out.proofs[0]));
}

#[test]
fn a_green_final_milestone_holds_nothing_back_but_the_check_faults_left_elsewhere() {
    let verdict = Judgement::Green {
        basis: GreenBasis::Proven,
        caveats: Vec::new(),
    };
    let out = scope_delivery_proofs(&ScopeDeliveryInput {
        verdict: Some(&verdict),
        revision: "r",
        rows: &[],
        check_fault_rows: &[],
    });
    assert_eq!(out.proofs, Vec::<JsString>::new());
}

// ---- tamper is worded for who has to act --------------------------------------------------------------

fn tamper_input(tamper: &[&str]) -> GreenInput {
    GreenInput {
        milestone_id: "m1".into(),
        mode: ScopeGateMode::On,
        revision: "rev1".into(),
        compile: CompileMeasure {
            ran: true,
            ok: true,
            detail: None,
        },
        tamper: tamper.iter().map(|p| (*p).to_owned()).collect(),
        own: Vec::new(),
        regression: Vec::new(),
        results: Vec::new(),
        run: None,
        sources: Vec::new(),
        integrity: Some(
            RunIntegrity {
                terminal_keys: vec![Done],
                worst: Done,
                source: RunIntegritySource::Spine,
                worker_models: Vec::new(),
                nodes: None,
                unverified_nodes: None,
            }
            .into(),
        ),
        gates: Gates {
            visual_evidence: Some(GateOutcome::Pass),
            no_work: Some(GateOutcome::Pass),
            art: Some(GateOutcome::Pass),
            pros_only: Some(GateOutcome::Pass),
        },
        prose_failure: false,
        unbound: None,
    }
}

fn tamper_reasons(tamper: &[&str]) -> Vec<GreenReason> {
    match judge_milestone(&tamper_input(tamper)) {
        Judgement::NotGreen { reasons, .. } => reasons,
        Judgement::Green { .. } => panic!("green"),
    }
}

fn matches_end(text: &str, end: &str) {
    assert!(text.ends_with(end), "{text}");
}

#[test]
fn a_restored_system_file_and_a_workers_file_outside_are_two_findings_with_two_instructions() {
    let reasons = tamper_reasons(&[
        "Assets/StradaAcceptance/Acceptance_M1.cs",
        "Assets/Game/Spoof.cs",
        "Packages/x/Spoof.asmref",
    ]);
    let tamper: Vec<&GreenReason> = reasons
        .iter()
        .filter(|r| r.code == GreenReasonCode::Tamper)
        .collect();
    assert_eq!(tamper.len(), 2);
    let first = lossy(&tamper[0].detail);
    matches_end(
        &first,
        "restored to the system's bytes: Assets/StradaAcceptance/Acceptance_M1.cs",
    );
    let second = lossy(&tamper[1].detail);
    assert!(second.contains("outside Assets/StradaAcceptance could answer for a system check"));
    matches_end(
        &second,
        "until they are removed: Assets/Game/Spoof.cs, Packages/x/Spoof.asmref",
    );
    assert!(!second.contains("Acceptance_M1.cs"));
    assert!(tamper.iter().all(|r| r.reason_class == ReasonClass::Red));
}

#[test]
fn only_a_workers_file_no_sentence_claims_anything_was_restored() {
    let reasons = tamper_reasons(&["Assets/Game/Spoof.cs"]);
    let tamper = reasons.iter().filter(|r| r.code == GreenReasonCode::Tamper);
    assert_eq!(tamper.count(), 1);
    assert!(!lossy(&reasons[0].detail).contains("restored"));
}
