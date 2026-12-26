//! `campaign/scope-verdict.test.ts`, case by case.

#![allow(clippy::unwrap_used)]

use std::collections::HashSet;

use sb_acceptance::campaign::scope_types::*;
use sb_acceptance::campaign::scope_verdict::*;
use sb_js::JsString;
use sb_js::json::{Object, Value};
use sb_values::agents::autonomy::terminal_key::{
    OUTAGE_TERMINALS, RED_TERMINALS, RunIntegritySource, TERMINAL_KEYS, TerminalKey,
};
use sb_values::agents::autonomy::terminal_outcome::system_stamps_in;
use sb_values::agents::resilience_messages::{MessageKey, get_resilience_message};

const REV: &str = "rev-committed-0001";
const OTHER_REV: &str = "rev-earlier-0000";
const FILE: &str = "Assets/StradaAcceptance/M1/Acceptance_M1.cs";
const OTHER_FILE: &str = "Assets/StradaAcceptance/M2/Acceptance_M2.cs";

fn s(text: &str) -> JsString {
    text.into()
}

fn name_of(rid: &str) -> String {
    format!("Strada.Acceptance.M1.Acceptance_M1.R_{rid}")
}

fn check(test_name: &str, path: &str, body_sha: &str) -> AcceptanceCheckRef {
    AcceptanceCheckRef::Test {
        test_name: test_name.into(),
        path: path.into(),
        body_sha: body_sha.into(),
        constructs: None,
        superseded_at_ms: None,
        weak: None,
    }
}

fn retired(
    test_name: &str,
    body_sha: &str,
    superseded: Option<f64>,
    weak: Option<&str>,
) -> AcceptanceCheckRef {
    AcceptanceCheckRef::Test {
        test_name: test_name.into(),
        path: FILE.into(),
        body_sha: body_sha.into(),
        constructs: None,
        superseded_at_ms: superseded,
        weak: weak.map(s),
    }
}

fn row(rid: &str) -> RequirementRow {
    RequirementRow {
        rid: rid.into(),
        encoded: s(&format!("The rule {rid} must hold. ⟦{rid}⟧")),
        label: None,
        text: s(&format!("The rule {rid} must hold.")),
        section: s("Kiln rules"),
        section_path: None,
        section_number: Some(s("21.4")),
        line: 42.0,
        span: RowSpan {
            start: 0.0,
            end: 10.0,
        },
        kind: RequirementKind::Rule,
        source: RequirementSource::Extracted,
        bounds: None,
        owner: None,
        ownership: Vec::new(),
        status: RequirementStatus::Open,
        excluded_because: None,
        waiver: None,
        checks: vec![check(&name_of(rid), FILE, &format!("body-{rid}"))],
        last: None,
        gdd_sha256: "gdd-sha".into(),
        gdd_revision: 1.0,
        stored: Default::default(),
    }
}

fn with(rid: &str, change: impl FnOnce(&mut RequirementRow)) -> RequirementRow {
    let mut r = row(rid);
    change(&mut r);
    r
}

fn source_by(rids: &[&str], independence: WriterIndependence, model: &str) -> AcceptanceSource {
    AcceptanceSource {
        milestone_id: "m1".into(),
        path: FILE.into(),
        sha256: "file-sha".into(),
        source: s("// system-rendered C#"),
        writer: AcceptanceWriter {
            provider: "writer-provider".into(),
            model: model.into(),
            independence,
        },
        revisions: 1.0,
        tests: rids
            .iter()
            .map(|rid| test_ref(rid, &format!("body-{rid}")))
            .collect(),
    }
}

fn test_ref(rid: &str, body: &str) -> AcceptanceTestRef {
    AcceptanceTestRef {
        rid: rid.into(),
        test_name: name_of(rid),
        body_sha: body.into(),
        constructs: None,
        writer: None,
        check: None,
    }
}

fn source(rids: &[&str]) -> AcceptanceSource {
    source_by(rids, WriterIndependence::DifferentModel, "writer-model")
}

fn same_model(rids: &[&str]) -> AcceptanceSource {
    source_by(rids, WriterIndependence::SameModel, "writer-model")
}

fn result(outcome: RowOutcome) -> RowResult {
    RowResult {
        revision: REV.into(),
        run_id: Some("run-1".into()),
        at_ms: 1.0,
        outcome,
        detail: s(&format!("{} detail", outcome.as_str())),
        compiled_before: None,
        check_sha: None,
        passed_with: None,
    }
}

/// `results[rid]`, there or added.
fn slot<'a>(results: &'a mut Vec<(String, RowResult)>, rid: &str) -> &'a mut RowResult {
    let at = results.iter().position(|(id, _)| id == rid);
    let at = at.unwrap_or_else(|| {
        results.push((rid.to_owned(), result(RowOutcome::Pass)));
        results.len() - 1
    });
    &mut results[at].1
}

fn results(list: &[(&str, RowOutcome)]) -> Vec<(String, RowResult)> {
    list.iter()
        .map(|(rid, o)| ((*rid).to_owned(), result(*o)))
        .collect()
}

fn run() -> AcceptanceRunResult {
    AcceptanceRunResult {
        admitted: true,
        run_id: Some("run-1".into()),
        revision: REV.into(),
        total: Some(0.0),
        ..AcceptanceRunResult::default()
    }
}

fn run_with(change: impl FnOnce(&mut AcceptanceRunResult)) -> AcceptanceRunResult {
    let mut r = run();
    change(&mut r);
    r
}

fn refused(kind: AcceptanceRefusalKind, detail: &str) -> AcceptanceRunResult {
    run_with(|r| {
        r.admitted = false;
        r.refusal = Some(AcceptanceRefusal {
            kind,
            detail: s(detail),
        });
    })
}

fn integrity(worst: TerminalKey) -> GreenIntegrity {
    integrity_keys(worst, &[worst])
}

fn integrity_keys(worst: TerminalKey, keys: &[TerminalKey]) -> GreenIntegrity {
    GreenIntegrity {
        terminal_keys: keys.to_vec(),
        worst: Some(worst),
        source: Some(RunIntegritySource::Spine),
        worker_models: vec!["worker-model".into()],
        infrastructure_errors: None,
    }
}

fn gates(outcome: GateOutcome) -> Gates {
    Gates {
        visual_evidence: Some(outcome),
        no_work: Some(outcome),
        art: Some(outcome),
        pros_only: Some(outcome),
    }
}

fn set_gate(gates: &mut Gates, gate: CompletionGate, outcome: Option<GateOutcome>) {
    match gate {
        CompletionGate::VisualEvidence => gates.visual_evidence = outcome,
        CompletionGate::NoWork => gates.no_work = outcome,
        CompletionGate::Art => gates.art = outcome,
        CompletionGate::ProsOnly => gates.pros_only = outcome,
    }
}

const GATES: [CompletionGate; 4] = [
    CompletionGate::VisualEvidence,
    CompletionGate::NoWork,
    CompletionGate::Art,
    CompletionGate::ProsOnly,
];

/// Everything passes: two owned rows, both checked by a model that did not work on the milestone.
fn input_of(own: Vec<RequirementRow>, regression: Vec<RequirementRow>) -> GreenInput {
    let rids: Vec<String> = own
        .iter()
        .chain(&regression)
        .map(|r| r.rid.clone())
        .collect();
    let refs: Vec<&str> = rids.iter().map(String::as_str).collect();
    GreenInput {
        milestone_id: "m1".into(),
        mode: ScopeGateMode::On,
        revision: REV.into(),
        compile: CompileMeasure {
            ran: true,
            ok: true,
            detail: None,
        },
        tamper: Vec::new(),
        results: rids
            .iter()
            .map(|r| (r.clone(), result(RowOutcome::Pass)))
            .collect(),
        sources: vec![source(&refs)],
        own,
        regression,
        run: Some(run()),
        integrity: Some(integrity(TerminalKey::Done)),
        gates: gates(GateOutcome::Pass),
        prose_failure: false,
        unbound: None,
    }
}

fn input() -> GreenInput {
    input_of(vec![row("r1"), row("r2")], Vec::new())
}

fn changed(change: impl FnOnce(&mut GreenInput)) -> GreenInput {
    let mut i = input();
    change(&mut i);
    i
}

fn vacuous(change: impl FnOnce(&mut GreenInput)) -> GreenInput {
    let mut i = input_of(Vec::new(), Vec::new());
    i.results.clear();
    i.sources.clear();
    i.run = None;
    change(&mut i);
    i
}

fn not_green(j: Judgement) -> (ReasonClass, Vec<GreenReason>) {
    match j {
        Judgement::NotGreen { state, reasons } => (state, reasons),
        Judgement::Green { basis, caveats } => {
            panic!("expected not green, got green ({basis:?}; {caveats:?})")
        }
    }
}

fn green_of(j: Judgement) -> (GreenBasis, String) {
    match j {
        Judgement::Green { basis, caveats } => (
            basis,
            caveats
                .iter()
                .map(JsString::to_string_lossy)
                .collect::<Vec<_>>()
                .join(" "),
        ),
        Judgement::NotGreen { state, reasons } => {
            panic!("expected green, got {state:?}: {reasons:?}")
        }
    }
}

fn is_green(input: &GreenInput) -> bool {
    matches!(judge_milestone(input), Judgement::Green { .. })
}

fn codes(reasons: &[GreenReason]) -> Vec<&'static str> {
    reasons.iter().map(|r| r.code.as_str()).collect()
}

fn text_of(reason: &GreenReason) -> String {
    reason.detail.to_string_lossy()
}

const REFUSALS: [AcceptanceRefusalKind; 9] = [
    AcceptanceRefusalKind::NoRunner,
    AcceptanceRefusalKind::NoAssembly,
    AcceptanceRefusalKind::Lock,
    AcceptanceRefusalKind::NoRecord,
    AcceptanceRefusalKind::ForeignRecord,
    AcceptanceRefusalKind::CountMismatch,
    AcceptanceRefusalKind::Skipped,
    AcceptanceRefusalKind::TreeMoved,
    AcceptanceRefusalKind::RunnerError,
];

// ---- the rule ---------------------------------------------------------------------------------------

#[test]
fn positive_control_every_owned_row_passing() {
    let (basis, caveats) = green_of(judge_milestone(&input()));
    assert_eq!(basis, GreenBasis::Proven);
    assert_eq!(caveats, "");
}

#[test]
fn one_case_per_reason() {
    use ReasonClass::{CheckFault, Red, Unmeasurable};
    use RowOutcome::{CheckFault as AtFault, Fail, Flaky, NotRun, Pass, Unmeasured};
    let compile = |ran, ok, detail: Option<&str>| {
        changed(|i| {
            i.compile = CompileMeasure {
                ran,
                ok,
                detail: detail.map(s),
            }
        })
    };
    let with_results = |list: &[(&str, RowOutcome)]| changed(|i| i.results = results(list));
    let other = |o| RowResult {
        revision: OTHER_REV.into(),
        ..result(o)
    };
    let cases = vec![
        (
            compile(false, false, Some("no verifier")),
            Unmeasurable,
            "compile-not-run",
        ),
        (compile(false, true, None), Unmeasurable, "compile-not-run"),
        (
            compile(true, false, Some("3 errors")),
            Red,
            "compile-failed",
        ),
        (changed(|i| i.tamper = vec![FILE.into()]), Red, "tamper"),
        (
            changed(|i| i.run = Some(run_with(|r| r.tamper = vec![FILE.into()]))),
            Red,
            "tamper",
        ),
        (changed(|i| i.run = None), Unmeasurable, "run-not-admitted"),
        (
            changed(|i| i.run = Some(run_with(|r| r.revision = OTHER_REV.into()))),
            Unmeasurable,
            "run-not-admitted",
        ),
        (
            changed(|i| i.run = Some(run_with(|r| r.unattributed = 3.0))),
            Unmeasurable,
            "row-unmeasured",
        ),
        (
            with_results(&[("r1", Fail), ("r2", Pass)]),
            Red,
            "row-failing",
        ),
        (
            with_results(&[("r1", Flaky), ("r2", Pass)]),
            CheckFault,
            "row-flaky",
        ),
        (
            with_results(&[("r1", AtFault), ("r2", Pass)]),
            CheckFault,
            "row-check-fault",
        ),
        (
            with_results(&[("r1", NotRun), ("r2", Pass)]),
            Unmeasurable,
            "row-not-run",
        ),
        (
            with_results(&[("r1", Unmeasured), ("r2", Pass)]),
            Unmeasurable,
            "row-unmeasured",
        ),
        (with_results(&[("r2", Pass)]), Unmeasurable, "row-not-run"),
        (
            changed(|i| {
                *slot(&mut i.results, "r1") = other(Pass);
            }),
            Unmeasurable,
            "row-not-run",
        ),
        (
            changed(|i| {
                i.own = vec![with("r1", |r| r.checks.clear()), row("r2")];
                i.sources = vec![source(&["r2"])];
                i.results = results(&[("r2", Pass)]);
            }),
            CheckFault,
            "row-no-check",
        ),
        (
            changed(|i| {
                i.integrity = Some(integrity(TerminalKey::TaskStuck));
                i.sources = vec![same_model(&["r1", "r2"])];
            }),
            Red,
            "terminal",
        ),
    ];
    for (given, state, code) in cases {
        let (got, reasons) = not_green(judge_milestone(&given));
        assert_eq!(got, state, "{code}");
        assert!(codes(&reasons).contains(&code), "{code}: {reasons:?}");
    }
}

#[test]
fn every_refusal_of_the_run_is_unmeasurable() {
    for kind in REFUSALS {
        let detail = format!("{} detail", kind.as_str());
        let (state, reasons) = not_green(judge_milestone(&changed(|i| {
            i.run = Some(refused(kind, &detail))
        })));
        assert_eq!(state, ReasonClass::Unmeasurable);
        let reason = reasons
            .iter()
            .find(|r| r.code == GreenReasonCode::RunNotAdmitted)
            .unwrap();
        assert!(text_of(reason).contains(kind.as_str()));
    }
    let (state, _) = not_green(judge_milestone(&changed(|i| {
        i.run = Some(refused(AcceptanceRefusalKind::TreeMoved, "HEAD moved"))
    })));
    assert_eq!(state, ReasonClass::Unmeasurable);
}

#[test]
fn unmeasured_never_reads_as_a_pass() {
    use RowOutcome::{CheckFault, Fail, Flaky, NotRun, Pass, Unmeasured};
    for outcome in [Fail, Flaky, NotRun, CheckFault, Unmeasured] {
        assert!(!is_green(&changed(
            |i| i.results = results(&[("r1", outcome), ("r2", Pass)])
        )));
        let mut regressed = input_of(vec![row("r1"), row("r2")], vec![row("g1")]);
        regressed.results = results(&[("r1", Pass), ("r2", Pass), ("g1", outcome)]);
        assert!(!is_green(&regressed), "{outcome:?}");
    }
    assert!(!is_green(&changed(|i| i.results.clear())));
    assert!(!is_green(&changed(|i| {
        *slot(&mut i.results, "r1") = RowResult {
            revision: OTHER_REV.into(),
            ..result(Pass)
        };
    })));
    // An outcome nobody defined has no value here; a reader of stored text gets none.
    assert_eq!(RowOutcome::parse("passed"), None);
    for kind in REFUSALS {
        assert!(!is_green(&changed(|i| i.run = Some(refused(kind, "")))));
    }
}

#[test]
fn a_real_red_stays_red() {
    let failing = || {
        let mut r = results(&[("r1", RowOutcome::Fail), ("r2", RowOutcome::Unmeasured)]);
        slot(&mut r, "r1").detail = s("Expected 57 but was 38");
        r
    };
    type Change = Box<dyn Fn(&mut GreenInput)>;
    let mut variants: Vec<Change> = vec![
        Box::new(|_| {}),
        Box::new(|i| {
            i.compile = CompileMeasure {
                ran: false,
                ok: false,
                detail: None,
            }
        }),
        Box::new(|i| {
            *slot(&mut i.results, "r2") = result(RowOutcome::Flaky);
        }),
        Box::new(|i| {
            i.own = vec![row("r1"), with("r2", |r| r.checks.clear())];
            i.sources = vec![source(&["r1"])];
        }),
        Box::new(|i| i.run = Some(run_with(|r| r.unattributed = 2.0))),
    ];
    for key in OUTAGE_TERMINALS
        .into_iter()
        .chain([TerminalKey::Interrupted, TerminalKey::Error])
    {
        variants.push(Box::new(move |i| i.integrity = Some(integrity(key))));
    }
    for change in variants {
        let given = changed(|i| {
            i.results = failing();
            change(i);
        });
        let (state, reasons) = not_green(judge_milestone(&given));
        assert_eq!(state, ReasonClass::Red);
        let red = reasons
            .iter()
            .find(|r| r.code == GreenReasonCode::RowFailing)
            .unwrap();
        assert_eq!(red.rid.as_deref(), Some("r1"));
        assert_eq!(red.test_name.as_deref(), Some(name_of("r1").as_str()));
        assert!(text_of(red).contains("Expected 57 but was 38"));
    }
}

#[test]
fn a_failure_from_a_run_that_was_not_admitted_is_still_a_failure() {
    let (state, reasons) = not_green(judge_milestone(&changed(|i| {
        i.run = Some(refused(AcceptanceRefusalKind::Skipped, "1 skipped"));
        i.results = results(&[("r1", RowOutcome::Fail), ("r2", RowOutcome::Pass)]);
    })));
    assert_eq!(state, ReasonClass::Red);
    assert!(codes(&reasons).contains(&"row-failing"));
    assert!(codes(&reasons).contains(&"run-not-admitted"));
}

#[test]
fn a_regression_row_that_fails_is_red_and_names_the_row() {
    let g1 = with("g1", |r| {
        r.label = Some(s("Q-28"));
        r.text = s("Kilns must never fire above their rated heat.");
        r.section_number = Some(s("21.6"));
    });
    let mut given = input_of(vec![row("r1"), row("r2")], vec![g1]);
    slot(&mut given.results, "g1").outcome = RowOutcome::Fail;
    slot(&mut given.results, "g1").detail = s("kiln B fired 23 degrees over its rating");
    let (state, reasons) = not_green(judge_milestone(&given));
    assert_eq!(state, ReasonClass::Red);
    let reason = reasons
        .iter()
        .find(|r| r.code == GreenReasonCode::Regression)
        .unwrap();
    assert_eq!(reason.rid.as_deref(), Some("g1"));
    assert_eq!(reason.test_name.as_deref(), Some(name_of("g1").as_str()));
    for part in [
        "Q-28",
        "Kilns must never fire above their rated heat.",
        "kiln B fired 23 degrees over its rating",
    ] {
        assert!(text_of(reason).contains(part), "{part}");
    }
    let elsewhere = with("g2", |r| {
        r.checks = vec![
            AcceptanceCheckRef::Test {
                test_name: "Strada.Acceptance.M0.Acceptance_M0.R_old".into(),
                path: OTHER_FILE.into(),
                body_sha: "b0".into(),
                constructs: None,
                superseded_at_ms: Some(3.0),
                weak: None,
            },
            check("Strada.Acceptance.M0.Acceptance_M0.R_g2", OTHER_FILE, "b1"),
        ];
    });
    let mut k = input_of(vec![row("r1"), row("r2")], vec![elsewhere]);
    k.sources = vec![source(&["r1", "r2"])];
    *slot(&mut k.results, "g2") = result(RowOutcome::Fail);
    let (_, reasons) = not_green(judge_milestone(&k));
    let found = reasons
        .iter()
        .find(|r| r.code == GreenReasonCode::Regression)
        .unwrap();
    assert_eq!(
        found.test_name.as_deref(),
        Some("Strada.Acceptance.M0.Acceptance_M0.R_g2")
    );
}

#[test]
fn a_row_both_owned_and_regressed_is_judged_once() {
    let mut given = input_of(vec![row("r1"), row("r2")], vec![row("r1")]);
    given.results = results(&[("r1", RowOutcome::Fail), ("r2", RowOutcome::Pass)]);
    let (_, reasons) = not_green(judge_milestone(&given));
    let of: Vec<&str> = reasons
        .iter()
        .filter(|r| r.rid.as_deref() == Some("r1"))
        .map(|r| r.code.as_str())
        .collect();
    assert_eq!(of, ["row-failing"]);
}

/// The judged input is stored with a hash over its text: its maps keep the order they were built in.
#[test]
fn the_input_keeps_the_order_of_its_rows() {
    let rids: Vec<String> = (0..40).rev().map(|n| format!("req-{n:03}")).collect();
    let mut input = changed(|_| {});
    input.results = rids
        .iter()
        .map(|r| (r.clone(), result(RowOutcome::Pass)))
        .collect();
    let told = Unbound {
        missing_observable: s("the kiln's heat"),
        told: false,
    };
    input.unbound = Some(rids.iter().map(|r| (r.clone(), told.clone())).collect());
    let input = input.clone();
    let measured: Vec<String> = input.results.into_iter().map(|(rid, _)| rid).collect();
    let unbound = input.unbound.unwrap_or_default();
    let unbound: Vec<String> = unbound.into_iter().map(|(rid, _)| rid).collect();
    assert_eq!(measured, rids);
    assert_eq!(unbound, rids);
}

#[test]
fn reasons_come_worst_first() {
    let of = |second| {
        changed(|i| {
            i.compile = CompileMeasure {
                ran: false,
                ok: false,
                detail: None,
            };
            i.results = results(&[("r1", RowOutcome::Flaky), ("r2", second)]);
        })
    };
    let (state, reasons) = not_green(judge_milestone(&of(RowOutcome::Fail)));
    assert_eq!(state, ReasonClass::Red);
    let classes: Vec<&str> = reasons.iter().map(|r| r.reason_class.as_str()).collect();
    assert_eq!(classes, ["red", "check-fault", "unmeasurable"]);
    let (state, _) = not_green(judge_milestone(&of(RowOutcome::Pass)));
    assert_eq!(state, ReasonClass::CheckFault);
}

// ---- the terminal key and scope proven --------------------------------------------------------------

#[test]
fn terminal_reason_class_of_every_key() {
    for key in TERMINAL_KEYS {
        let expected = if key == TerminalKey::Done {
            None
        } else if RED_TERMINALS.contains(&key) && key != TerminalKey::Error {
            Some(ReasonClass::Red)
        } else {
            Some(ReasonClass::Unmeasurable)
        };
        assert_eq!(terminal_reason_class(key), expected, "{key:?}");
    }
}

#[test]
fn table_every_key_by_writer() {
    for key in TERMINAL_KEYS {
        let (basis, caveats) = green_of(judge_milestone(&changed(|i| {
            i.integrity = Some(integrity(key))
        })));
        assert_eq!(basis, GreenBasis::Proven);
        if key == TerminalKey::Done {
            assert_eq!(caveats, "");
        } else {
            assert!(caveats.contains(key.as_str()));
        }
        let same = judge_milestone(&changed(|i| {
            i.integrity = Some(integrity(key));
            i.sources = vec![same_model(&["r1", "r2"])];
        }));
        if key == TerminalKey::Done {
            let (_, caveats) = green_of(same);
            assert!(caveats.contains("same model") || caveats.contains("same-model"));
        } else {
            let (state, reasons) = not_green(same);
            assert_eq!(Some(state), terminal_reason_class(key));
            let terminal = reasons
                .iter()
                .find(|r| r.code == GreenReasonCode::Terminal)
                .unwrap();
            assert_eq!(terminal.terminal, Some(key));
        }
    }
}

#[test]
fn an_error_the_settle_counted_as_the_workers_own_is_red() {
    let keys = [TerminalKey::Error, TerminalKey::Done];
    let of = |thrown: Option<f64>, independent: bool| {
        changed(|i| {
            if !independent {
                i.sources = vec![same_model(&["r1", "r2"])];
            }
            let mut held = integrity_keys(TerminalKey::Error, &keys);
            held.infrastructure_errors = thrown;
            i.integrity = Some(held);
        })
    };
    let (state, reasons) = not_green(judge_milestone(&of(Some(0.0), false)));
    assert_eq!(state, ReasonClass::Red);
    let terminal = reasons
        .iter()
        .find(|r| r.code == GreenReasonCode::Terminal)
        .unwrap();
    assert!(text_of(terminal).contains("worker's own run failed"));
    assert_eq!(
        not_green(judge_milestone(&of(Some(1.0), false))).0,
        ReasonClass::Unmeasurable
    );
    assert_eq!(
        not_green(judge_milestone(&of(None, false))).0,
        ReasonClass::Unmeasurable
    );
    assert_eq!(
        green_of(judge_milestone(&of(Some(0.0), true))).0,
        GreenBasis::Proven
    );
}

#[test]
fn a_test_the_row_retired_is_not_the_rows_check() {
    let name = name_of("r1");
    let weak = with("r1", |r| {
        r.checks = vec![retired(
            &name,
            "body-r1",
            Some(5.0),
            Some("it asserts a literal"),
        )];
    });
    let mut given = input_of(vec![weak, row("r2")], Vec::new());
    given.results = results(&[("r2", RowOutcome::Pass)]);
    let (_, reasons) = not_green(judge_milestone(&given));
    let reason = reasons
        .iter()
        .find(|r| r.rid.as_deref() == Some("r1"))
        .unwrap();
    assert_eq!(reason.code, GreenReasonCode::RowNoCheck);
    assert_eq!(reason.reason_class, ReasonClass::CheckFault);
    let replaced = || {
        with("r1", |r| {
            r.checks = vec![
                retired(&name, "body-old", Some(5.0), Some("it asserts a literal")),
                check(&name, FILE, "body-r1"),
            ];
        })
    };
    let fresh = input_of(vec![replaced(), row("r2")], Vec::new());
    assert_eq!(green_of(judge_milestone(&fresh)).0, GreenBasis::Proven);
    let mut left = source_by(&[], WriterIndependence::SameModel, "worker-model");
    left.path = OTHER_FILE.into();
    left.tests = vec![test_ref("r1", "body-old")];
    let mut both = input_of(vec![replaced(), row("r2")], Vec::new());
    both.sources = vec![source(&["r1", "r2"]), left];
    let (_, caveats) = green_of(judge_milestone(&both));
    assert!(!caveats.contains("independent"));
}

#[test]
fn table_every_key_with_a_failing_row_is_red() {
    for key in TERMINAL_KEYS {
        let (state, _) = not_green(judge_milestone(&changed(|i| {
            i.integrity = Some(integrity(key));
            i.results = results(&[("r1", RowOutcome::Fail), ("r2", RowOutcome::Pass)]);
        })));
        assert_eq!(state, ReasonClass::Red);
    }
}

#[test]
fn scope_proven_overrides_task_stuck() {
    let stuck = integrity(TerminalKey::TaskStuck);
    let (_, caveats) = green_of(judge_milestone(&changed(|i| {
        i.integrity = Some(stuck.clone())
    })));
    assert!(caveats.contains("task_stuck") && caveats.contains("scope proven"));
    let (state, reasons) = not_green(judge_milestone(&changed(|i| {
        i.integrity = Some(stuck.clone());
        i.sources = vec![same_model(&["r1", "r2"])];
    })));
    assert_eq!(state, ReasonClass::Red);
    assert_eq!(codes(&reasons), ["terminal"]);
}

#[test]
fn scope_is_not_proven_when_any_one_owned_test_is_not_independent() {
    type Change = Box<dyn Fn(&mut GreenInput)>;
    let cases: Vec<Change> = vec![
        Box::new(|i| {
            let mut file = source(&["r1", "r2"]);
            file.tests = vec![test_ref("r1", "b"), test_ref("r2", "b")];
            file.tests[1].writer = Some(AcceptanceWriter {
                provider: "p".into(),
                model: "worker-model".into(),
                independence: WriterIndependence::SameModel,
            });
            i.sources = vec![file];
        }),
        Box::new(|i| {
            i.sources = vec![source_by(
                &["r1", "r2"],
                WriterIndependence::DifferentModel,
                "worker-model",
            )]
        }),
        Box::new(|i| {
            let mut held = integrity(TerminalKey::TaskStuck);
            held.worker_models = vec!["opencode/Writer-Model".into()];
            i.integrity = Some(held);
        }),
        Box::new(|i| {
            i.own = vec![
                row("r1"),
                with("r2", |r| {
                    r.checks = vec![AcceptanceCheckRef::Scenario {
                        requirement: s("the level starts"),
                    }]
                }),
            ];
            i.sources = vec![source(&["r1"])];
        }),
        Box::new(|i| i.run = Some(refused(AcceptanceRefusalKind::CountMismatch, "1 short"))),
        Box::new(|i| {
            i.results = results(&[("r1", RowOutcome::Pass), ("r2", RowOutcome::Fail)]);
        }),
    ];
    for change in cases {
        let given = changed(|i| {
            i.integrity = Some(integrity(TerminalKey::TaskStuck));
            change(i);
        });
        let (state, reasons) = not_green(judge_milestone(&given));
        assert_eq!(state, ReasonClass::Red);
        assert!(
            reasons.iter().any(|r| r.code == GreenReasonCode::Terminal
                && r.terminal == Some(TerminalKey::TaskStuck))
        );
    }
}

#[test]
fn the_judge_folds_every_key_the_run_carried() {
    let of = |held: GreenIntegrity| {
        changed(|i| {
            i.integrity = Some(held);
            i.sources = vec![same_model(&["r1", "r2"])];
        })
    };
    let lying = integrity_keys(
        TerminalKey::Done,
        &[TerminalKey::Done, TerminalKey::TaskStuck],
    );
    let (state, reasons) = not_green(judge_milestone(&of(lying)));
    assert_eq!(state, ReasonClass::Red);
    let terminal = reasons
        .iter()
        .find(|r| r.code == GreenReasonCode::Terminal)
        .unwrap();
    assert_eq!(terminal.terminal, Some(TerminalKey::TaskStuck));
    let mixed = integrity_keys(
        TerminalKey::ProviderQuota,
        &[TerminalKey::ProviderQuota, TerminalKey::TaskStuck],
    );
    assert_eq!(not_green(judge_milestone(&of(mixed))).0, ReasonClass::Red);
}

#[test]
fn a_run_whose_ending_was_not_recorded_is_not_a_clean_finish() {
    // A stored `worst` that is no key reads as none.
    assert_eq!(TerminalKey::parse("finished"), None);
    let unrecorded = GreenIntegrity {
        terminal_keys: Vec::new(),
        worst: None,
        source: Some(RunIntegritySource::Spine),
        worker_models: Vec::new(),
        infrastructure_errors: None,
    };
    let (state, reasons) = not_green(judge_milestone(&changed(|i| {
        i.integrity = Some(unrecorded.clone());
        i.sources = vec![same_model(&["r1", "r2"])];
    })));
    assert_eq!(state, ReasonClass::Unmeasurable);
    assert_eq!(codes(&reasons), ["terminal"]);
    assert!(is_green(&changed(
        |i| i.integrity = Some(unrecorded.clone())
    )));
    let (state, reasons) = not_green(judge_milestone(&changed(|i| {
        i.integrity = None;
        i.sources = vec![same_model(&["r1", "r2"])];
    })));
    assert_eq!(state, ReasonClass::Unmeasurable);
    assert_eq!(codes(&reasons), ["terminal"]);
}

// ---- outages ----------------------------------------------------------------------------------------

fn red_reasons(key: TerminalKey) -> Vec<GreenInput> {
    let held = integrity(key);
    let with_held = |change: &dyn Fn(&mut GreenInput)| {
        changed(|i| {
            i.integrity = Some(held.clone());
            change(i);
        })
    };
    let mut regression = input_of(vec![row("r1"), row("r2")], vec![row("g1")]);
    regression.integrity = Some(held.clone());
    slot(&mut regression.results, "g1").outcome = RowOutcome::Fail;
    vec![
        with_held(&|i| i.compile.ok = false),
        with_held(&|i| i.tamper = vec![FILE.into()]),
        with_held(&|i| {
            i.results = results(&[("r1", RowOutcome::Fail), ("r2", RowOutcome::Pass)]);
        }),
        regression,
        with_held(&|i| {
            i.integrity = Some(integrity_keys(key, &[key, TerminalKey::CutShort]));
            i.sources = vec![same_model(&["r1", "r2"])];
        }),
        vacuous(|i| {
            i.integrity = Some(held.clone());
            i.gates.visual_evidence = Some(GateOutcome::Fail);
        }),
        vacuous(|i| {
            i.integrity = Some(held.clone());
            i.prose_failure = true;
        }),
    ]
}

fn uncharged() -> Vec<TerminalKey> {
    OUTAGE_TERMINALS
        .into_iter()
        .chain([TerminalKey::Error, TerminalKey::Interrupted])
        .collect()
}

#[test]
fn every_outage_key_by_every_red_reason_is_red() {
    for key in uncharged() {
        for (n, given) in red_reasons(key).iter().enumerate() {
            assert_eq!(
                not_green(judge_milestone(given)).0,
                ReasonClass::Red,
                "{key:?} + {n}"
            );
        }
    }
}

#[test]
fn an_outage_key_with_nothing_red_is_unmeasurable() {
    for key in uncharged() {
        for given in [
            changed(|i| {
                i.integrity = Some(integrity(key));
                i.sources = vec![same_model(&["r1", "r2"])];
            }),
            changed(|i| {
                i.integrity = Some(integrity(key));
                i.run = None;
            }),
            vacuous(|i| i.integrity = Some(integrity(key))),
        ] {
            let (state, reasons) = not_green(judge_milestone(&given));
            assert_eq!(state, ReasonClass::Unmeasurable, "{key:?}");
            assert!(reasons.iter().all(|r| r.reason_class != ReasonClass::Red));
        }
    }
}

#[test]
fn error_is_judged_like_missing_infrastructure() {
    let crashed = integrity(TerminalKey::Error);
    let (state, reasons) = not_green(judge_milestone(&changed(|i| {
        i.integrity = Some(crashed.clone());
        i.sources = vec![same_model(&["r1", "r2"])];
    })));
    assert_eq!(state, ReasonClass::Unmeasurable);
    assert_eq!(reasons.len(), 1);
    assert_eq!(reasons[0].code, GreenReasonCode::Terminal);
    assert_eq!(reasons[0].terminal, Some(TerminalKey::Error));
    assert_eq!(reasons[0].reason_class, ReasonClass::Unmeasurable);
    let failing = changed(|i| {
        i.integrity = Some(crashed.clone());
        i.results = results(&[("r1", RowOutcome::Fail), ("r2", RowOutcome::Pass)]);
    });
    assert_eq!(not_green(judge_milestone(&failing)).0, ReasonClass::Red);
    let (_, caveats) = green_of(judge_milestone(&changed(|i| {
        i.integrity = Some(crashed.clone())
    })));
    assert!(caveats.contains("error"));
    let (state, reasons) = not_green(judge_milestone(&changed(|i| {
        i.integrity = Some(integrity_keys(
            TerminalKey::Error,
            &[TerminalKey::Error, TerminalKey::MaxStepsReached],
        ));
        i.sources = vec![same_model(&["r1", "r2"])];
    })));
    assert_eq!(state, ReasonClass::Red);
    let terminal = reasons
        .iter()
        .find(|r| r.code == GreenReasonCode::Terminal)
        .unwrap();
    assert_eq!(terminal.terminal, Some(TerminalKey::MaxStepsReached));
}

// ---- a milestone that owns no rows ------------------------------------------------------------------

#[test]
fn vacuous_is_green_only_on_done_compile_and_gates() {
    let (basis, caveats) = green_of(judge_milestone(&vacuous(|_| {})));
    assert_eq!(basis, GreenBasis::Vacuous);
    assert!(caveats.contains("owns no GDD rows"));
    assert!(is_green(&vacuous(
        |i| i.gates = gates(GateOutcome::NotArmed)
    )));
}

#[test]
fn a_spent_visual_bounce_is_not_green() {
    for gate in GATES {
        let (state, reasons) = not_green(judge_milestone(&vacuous(|i| {
            set_gate(&mut i.gates, gate, Some(GateOutcome::Fail))
        })));
        assert_eq!(state, ReasonClass::Red);
        assert_eq!(codes(&reasons), ["gate-failed"]);
        assert!(text_of(&reasons[0]).contains(gate.as_str()));
    }
}

#[test]
fn a_gate_with_no_recorded_outcome_did_not_pass() {
    let (state, reasons) = not_green(judge_milestone(&vacuous(|i| i.gates.pros_only = None)));
    assert_eq!(state, ReasonClass::Unmeasurable);
    assert!(text_of(&reasons[0]).contains("prosOnly"));
    let (state, reasons) = not_green(judge_milestone(&vacuous(|i| i.gates = Gates::default())));
    assert_eq!(state, ReasonClass::Unmeasurable);
    assert_eq!(codes(&reasons), ["gate-failed"; 4]);
}

#[test]
fn prose_reading_as_a_terminal_failure_is_red_only_when_vacuous() {
    let (_, reasons) = not_green(judge_milestone(&vacuous(|i| i.prose_failure = true)));
    assert_eq!(codes(&reasons), ["prose-failure"]);
    assert!(is_green(&changed(|i| i.prose_failure = true)));
}

#[test]
fn vacuous_needs_the_typed_key_done() {
    for key in TERMINAL_KEYS
        .into_iter()
        .filter(|k| *k != TerminalKey::Done)
    {
        let (state, _) = not_green(judge_milestone(&vacuous(|i| {
            i.integrity = Some(integrity(key))
        })));
        assert_eq!(Some(state), terminal_reason_class(key));
    }
}

#[test]
fn vacuous_needs_an_admitted_run_for_regression_rows() {
    let of = |run: Option<AcceptanceRunResult>| {
        vacuous(|i| {
            i.regression = vec![row("g1")];
            i.results = results(&[("g1", RowOutcome::Pass)]);
            i.sources = vec![source(&["g1"])];
            i.run = run;
        })
    };
    let (_, reasons) = not_green(judge_milestone(&of(None)));
    assert_eq!(codes(&reasons), ["run-not-admitted"]);
    assert!(is_green(&of(Some(run()))));
}

#[test]
fn rows_that_never_block_are_disclosed() {
    let disclosed = || {
        vec![
            with("j1", |r| r.kind = RequirementKind::Judgement),
            with("a1", |r| r.kind = RequirementKind::Aspiration),
            with("w1", |r| {
                r.status = RequirementStatus::Waived;
                r.waiver = Some(RowWaiver {
                    user_id: "u".into(),
                    at_ms: 1.0,
                    reason: s("deferred"),
                });
            }),
            with("x1", |r| {
                r.status = RequirementStatus::Excluded;
                r.excluded_because = Some(s("post-MVP"));
            }),
        ]
    };
    let (basis, caveats) = green_of(judge_milestone(&vacuous(|i| i.own = disclosed())));
    assert_eq!(basis, GreenBasis::Vacuous);
    assert!(caveats.contains("4 owned row(s)"));
    let mut own = vec![row("r1")];
    own.extend(disclosed());
    let mut beside = input_of(own, Vec::new());
    beside.results = results(&[("r1", RowOutcome::Pass)]);
    beside.sources = vec![source(&["r1"])];
    assert_eq!(green_of(judge_milestone(&beside)).0, GreenBasis::Proven);
}

#[test]
fn gates_do_not_decide_a_milestone_whose_rows_do() {
    let (basis, caveats) = green_of(judge_milestone(&changed(|i| {
        i.gates.visual_evidence = Some(GateOutcome::Fail)
    })));
    assert_eq!(basis, GreenBasis::Proven);
    assert!(caveats.contains("visualEvidence"));
}

// ---- purity -----------------------------------------------------------------------------------------

#[test]
fn reads_an_input_without_writing_to_it() {
    let given = changed(|i| {
        i.integrity = Some(integrity(TerminalKey::TaskStuck));
        i.results = results(&[("r1", RowOutcome::Fail), ("r2", RowOutcome::Pass)]);
        i.tamper = vec![FILE.into()];
    });
    let kept = given.clone();
    let first = judge_milestone(&given);
    assert_eq!(judge_milestone(&given), first);
    assert_eq!(judge_milestone(&kept), first);
    assert_eq!(given, kept);
}

#[test]
fn imports_only_contracts_and_reads_no_clock_file_process_or_randomness() {
    let source = include_str!("../src/campaign/scope_verdict.rs");
    let mut roots: Vec<&str> = source
        .lines()
        .filter_map(|l| l.strip_prefix("use "))
        .map(|l| l.split("::").take(2).collect::<Vec<_>>())
        .map(|parts| {
            if parts[0] == "std" {
                "std::collections"
            } else if parts[0] == "super" {
                "super::scope_types"
            } else {
                parts[0]
            }
        })
        .collect();
    roots.sort_unstable();
    roots.dedup();
    assert_eq!(
        roots,
        [
            "sb_js",
            "sb_values",
            "std::collections",
            "super::scope_types"
        ]
    );
    assert!(source.contains("use sb_values::agents::autonomy::terminal_key::"));
    for banned in [
        "date_now",
        "SystemTime",
        "Instant",
        "getrandom",
        "std::fs",
        "std::process",
        "std::env",
        ".await",
        "async ",
    ] {
        assert!(!source.contains(banned), "{banned}");
    }
}

// ---- attributeRun -----------------------------------------------------------------------------------

fn expected() -> Vec<ExpectedAcceptanceTest> {
    [("r1", FILE), ("r2", FILE), ("r3", OTHER_FILE)]
        .into_iter()
        .map(|(rid, path)| ExpectedAcceptanceTest {
            test_name: s(&name_of(rid)),
            path: s(path),
        })
        .collect()
}

fn none() -> HashSet<JsString> {
    HashSet::new()
}

fn before(rids: &[&str]) -> HashSet<JsString> {
    rids.iter().map(|r| s(&name_of(r))).collect()
}

fn outcome(a: &RunAttribution, rid: &str) -> RowOutcome {
    a.get(&name_of(rid)).unwrap().outcome
}

#[test]
fn an_admitted_run_with_no_failures_passes_every_expected_test() {
    let given = run_with(|r| {
        r.expected = expected().iter().map(|t| t.test_name.clone()).collect();
        r.total = Some(3.0);
    });
    let a = attribute_run(&given, &expected(), &none());
    assert_eq!(a.unattributed, 0.0);
    for rid in ["r1", "r2", "r3"] {
        assert_eq!(outcome(&a, rid), RowOutcome::Pass);
    }
}

#[test]
fn a_named_failure_fails_with_its_message_and_flaky_beats_fail() {
    let given = run_with(|r| {
        r.failed_names = vec![s(&name_of("r1")), s(&name_of("r2"))];
        r.flaky = vec![s(&name_of("r2"))];
        r.failures = vec![AcceptanceFailure {
            name: s(&name_of("r1")),
            message: s("Expected 57 but was 38"),
        }];
    });
    let a = attribute_run(&given, &expected(), &none());
    assert_eq!(outcome(&a, "r1"), RowOutcome::Fail);
    assert!(
        a.get(&name_of("r1"))
            .unwrap()
            .detail
            .to_string_lossy()
            .contains("Expected 57 but was 38")
    );
    assert_eq!(outcome(&a, "r2"), RowOutcome::Flaky);
    assert_eq!(outcome(&a, "r3"), RowOutcome::Pass);
}

#[test]
fn failures_nobody_named_leave_no_unnamed_pass() {
    let capped = attribute_run(
        &run_with(|r| {
            r.failed_names = vec![s(&name_of("r1"))];
            r.unattributed = 10.0;
        }),
        &expected(),
        &none(),
    );
    assert_eq!(capped.unattributed, 10.0);
    assert_eq!(outcome(&capped, "r1"), RowOutcome::Fail);
    assert_eq!(outcome(&capped, "r2"), RowOutcome::Unmeasured);
    assert_eq!(outcome(&capped, "r3"), RowOutcome::Unmeasured);
    let foreign = attribute_run(
        &run_with(|r| r.failed_names = vec![s("Some.Other.Test")]),
        &expected(),
        &none(),
    );
    assert_eq!(foreign.unattributed, 1.0);
    for rid in ["r1", "r2", "r3"] {
        assert_eq!(outcome(&foreign, rid), RowOutcome::Unmeasured);
    }
    // NaN stands for a count that was not there either.
    for bad in [f64::NAN, -1.0, 1.5] {
        let a = attribute_run(&run_with(|r| r.unattributed = bad), &expected(), &none());
        assert!(a.unattributed > 0.0);
        assert_eq!(outcome(&a, "r1"), RowOutcome::Unmeasured);
    }
}

fn compile_error(
    path: &str,
    line: Option<f64>,
    code: Option<&str>,
    message: &str,
) -> AcceptanceCompileError {
    AcceptanceCompileError {
        path: s(path),
        line,
        code: code.map(s),
        message: s(message),
    }
}

#[test]
fn a_file_that_no_longer_compiles_is_a_fail_when_it_compiled_before() {
    let mut broken = refused(AcceptanceRefusalKind::CountMismatch, "0 of 3 ran");
    broken.acceptance_compile_errors = vec![compile_error(
        FILE,
        Some(12.0),
        Some("CS0246"),
        "The type 'HiveLedger' could not be found",
    )];
    let a = attribute_run(&broken, &expected(), &before(&["r1"]));
    let first = a.get(&name_of("r1")).unwrap();
    assert_eq!(
        (first.outcome, first.compiled_before),
        (RowOutcome::Fail, Some(true))
    );
    assert!(first.detail.to_string_lossy().contains("CS0246"));
    let second = a.get(&name_of("r2")).unwrap();
    assert_eq!(
        (second.outcome, second.compiled_before),
        (RowOutcome::CheckFault, Some(false))
    );
    assert_eq!(outcome(&a, "r3"), RowOutcome::NotRun);
    let spelled = attribute_run(
        &run_with(|r| {
            let path = format!("C:\\proj\\{}", FILE.replace('/', "\\"));
            r.acceptance_compile_errors = vec![compile_error(&path, None, None, "x")];
        }),
        &expected(),
        &none(),
    );
    assert_eq!(outcome(&spelled, "r1"), RowOutcome::CheckFault);
    assert_eq!(outcome(&spelled, "r3"), RowOutcome::Pass);
}

#[test]
fn table_a_refused_record_never_passes_anything() {
    for kind in REFUSALS {
        let mut given = refused(kind, &format!("{} detail", kind.as_str()));
        given.failed_names = vec![s(&name_of("r1"))];
        let a = attribute_run(&given, &expected(), &before(&["r1", "r2", "r3"]));
        let outcomes: Vec<RowOutcome> = ["r1", "r2", "r3"].iter().map(|r| outcome(&a, r)).collect();
        assert!(!outcomes.contains(&RowOutcome::Pass));
        if matches!(
            kind,
            AcceptanceRefusalKind::CountMismatch | AcceptanceRefusalKind::Skipped
        ) {
            assert_eq!(
                outcomes,
                [
                    RowOutcome::Fail,
                    RowOutcome::Unmeasured,
                    RowOutcome::Unmeasured
                ]
            );
        } else {
            assert_eq!(outcomes, [RowOutcome::Unmeasured; 3]);
            assert!(
                a.get(&name_of("r2"))
                    .unwrap()
                    .detail
                    .to_string_lossy()
                    .contains(kind.as_str())
            );
        }
    }
    let mut moved = refused(AcceptanceRefusalKind::TreeMoved, "HEAD moved");
    moved.acceptance_compile_errors = vec![compile_error(FILE, None, None, "x")];
    let a = attribute_run(&moved, &expected(), &before(&["r1"]));
    assert_eq!(outcome(&a, "r1"), RowOutcome::Unmeasured);
}

#[test]
fn feeds_the_judge_a_check_that_no_longer_compiles_is_red() {
    let mut given = refused(AcceptanceRefusalKind::CountMismatch, "0 of 2 ran");
    given.acceptance_compile_errors = vec![compile_error(
        FILE,
        None,
        None,
        "error CS0117: 'Apiary' does not contain a definition for 'Combs'",
    )];
    let two: Vec<ExpectedAcceptanceTest> = expected().into_iter().take(2).collect();
    let a = attribute_run(&given, &two, &before(&["r1"]));
    let measured: Vec<(String, RowResult)> = ["r1", "r2"]
        .iter()
        .map(|rid| {
            let t = a.get(&name_of(rid)).unwrap();
            let mut r = result(t.outcome);
            r.detail = t.detail.clone();
            r.compiled_before = t.compiled_before;
            ((*rid).to_owned(), r)
        })
        .collect();
    let (state, reasons) = not_green(judge_milestone(&changed(|i| {
        i.results = measured;
        i.run = Some(refused(AcceptanceRefusalKind::CountMismatch, "0 of 2 ran"));
    })));
    assert_eq!(state, ReasonClass::Red);
    let rid_of = |code| {
        reasons
            .iter()
            .find(|r| r.code == code)
            .and_then(|r| r.rid.as_deref())
    };
    assert_eq!(rid_of(GreenReasonCode::RowFailing), Some("r1"));
    assert_eq!(rid_of(GreenReasonCode::RowCheckFault), Some("r2"));
}

// ---- closesByLedger ---------------------------------------------------------------------------------

#[test]
fn closes_on_a_pass_at_this_revision() {
    let r = with("r1", |r| {
        r.status = RequirementStatus::Passing;
        r.last = Some(result(RowOutcome::Pass));
    });
    assert!(closes_by_ledger(&r, REV));
}

#[test]
fn does_not_close_on_anything_else() {
    let passed = |change: &dyn Fn(&mut RequirementRow)| {
        with("r1", |r| {
            r.last = Some(result(RowOutcome::Pass));
            change(r);
        })
    };
    let mut cases = vec![
        (
            passed(&|r| r.last.as_mut().unwrap().revision = OTHER_REV.into()),
            REV,
        ),
        (passed(&|_| {}), " "),
        (row("r1"), REV),
        (passed(&|r| r.checks.clear()), REV),
        (
            passed(&|r| r.checks = vec![retired("t", "b", Some(5.0), None)]),
            REV,
        ),
        (
            passed(&|r| r.checks = vec![retired("t", "b", None, Some("asserts a literal"))]),
            REV,
        ),
        (passed(&|r| r.status = RequirementStatus::Waived), REV),
        (passed(&|r| r.status = RequirementStatus::Excluded), REV),
    ];
    for o in [
        RowOutcome::Fail,
        RowOutcome::Flaky,
        RowOutcome::NotRun,
        RowOutcome::CheckFault,
        RowOutcome::Unmeasured,
    ] {
        cases.push((with("r1", |r| r.last = Some(result(o))), REV));
    }
    for (n, (r, revision)) in cases.iter().enumerate() {
        assert!(!closes_by_ledger(r, revision), "{n}");
    }
}

#[test]
fn a_weak_check_that_was_regenerated_closes() {
    let r = with("r1", |r| {
        r.checks = vec![
            retired("old", "b0", Some(5.0), Some("asserts a literal")),
            check("new", FILE, "b1"),
        ];
        r.last = Some(result(RowOutcome::Pass));
    });
    assert!(closes_by_ledger(&r, REV));
}

// ---- legacyRunIntegrity -----------------------------------------------------------------------------

fn stamp(key: MessageKey, language: &str, params: Option<&Object>) -> String {
    get_resilience_message(key, language, params)
        .unwrap()
        .to_string_lossy()
}

/// The original's stand-in for `systemStampsIn`.
fn decode(text: &JsString) -> Vec<TerminalKey> {
    let text = text.to_string_lossy();
    let mut keys = Vec::new();
    for language in ["en", "tr", "de"] {
        let notice = stamp(MessageKey::TaskStuck, language, None);
        let piece: String = notice.chars().take(60).collect();
        keys.extend(text.matches(&piece).map(|_| TerminalKey::TaskStuck));
    }
    let quota = stamp(MessageKey::ProviderQuota, "en", None);
    if text.contains(quota.split("{provider}").next().unwrap()) {
        keys.push(TerminalKey::ProviderQuota);
    }
    keys
}

fn legacy(tip: &str) -> GreenIntegrity {
    legacy_run_integrity(Some(&s(tip)), decode).into()
}

#[test]
fn no_stamp_is_done() {
    for tip in [
        Some("Implemented the double jump; all 42 tests pass."),
        Some(""),
        None,
    ] {
        let tip = tip.map(s);
        let i = legacy_run_integrity(tip.as_ref(), decode);
        assert_eq!(i.terminal_keys, [TerminalKey::Done]);
        assert_eq!(i.worst, TerminalKey::Done);
        assert_eq!(i.source, RunIntegritySource::LegacyStamp);
        assert!(i.worker_models.is_empty());
        assert_eq!((i.nodes, i.unverified_nodes), (None, None));
    }
}

#[test]
fn reads_the_whole_tip() {
    let tip = format!(
        "{}\n{}",
        "Worked on the save system. ".repeat(40),
        stamp(MessageKey::TaskStuck, "en", None)
    );
    assert!(tip.find("I got stuck").unwrap() > 500);
    assert_eq!(legacy(&tip).worst, Some(TerminalKey::TaskStuck));
    // The product decoder reads the same stamp.
    assert_eq!(
        legacy_run_integrity(Some(&s(&tip)), |t| system_stamps_in(Some(t))).worst,
        TerminalKey::TaskStuck
    );
}

#[test]
fn red_outranks_the_quota_stamp_beside_it() {
    let mut params = Object::new();
    params.insert("provider", Value::from("opencode"));
    params.insert("detail", Value::from("limit reached."));
    let mut parts = vec![stamp(MessageKey::TaskStuck, "en", None); 23];
    parts.push(stamp(MessageKey::ProviderQuota, "en", Some(&params)));
    let i = legacy_run_integrity(Some(&s(&parts.join("\n\n"))), decode);
    assert_eq!(i.worst, TerminalKey::TaskStuck);
    assert_eq!(
        i.terminal_keys
            .iter()
            .filter(|k| **k == TerminalKey::TaskStuck)
            .count(),
        23
    );
    assert_eq!(i.source, RunIntegritySource::LegacyStamp);
    assert_eq!(
        legacy(&stamp(MessageKey::ProviderQuota, "en", Some(&params))).worst,
        Some(TerminalKey::ProviderQuota)
    );
    assert_eq!(
        legacy(&stamp(MessageKey::TaskStuck, "tr", None)).worst,
        Some(TerminalKey::TaskStuck)
    );
}

#[test]
fn drops_anything_the_decoder_returns_that_is_not_a_terminal_key() {
    let i = legacy_run_integrity(Some(&s("text")), |_| {
        vec![TerminalKey::parse("nonsense"), Some(TerminalKey::CutShort)]
    });
    assert_eq!(i.terminal_keys, [TerminalKey::CutShort]);
    assert_eq!(i.worst, TerminalKey::CutShort);
}

#[test]
fn feeds_the_judge_a_legacy_run() {
    let stuck = legacy(&stamp(MessageKey::TaskStuck, "en", None));
    let of = |held: &GreenIntegrity, change: &dyn Fn(&mut GreenInput)| {
        judge_milestone(&changed(|i| {
            i.integrity = Some(held.clone());
            change(i);
        }))
    };
    let unmeasured = |i: &mut GreenInput| {
        i.run = None;
        i.results.clear();
    };
    let (state, reasons) = not_green(of(&stuck, &unmeasured));
    assert_eq!(state, ReasonClass::Red);
    assert!(codes(&reasons).contains(&"terminal"));
    assert!(codes(&reasons).contains(&"run-not-admitted"));
    let clean = legacy("Done: all rows implemented.");
    assert_eq!(
        not_green(of(&clean, &unmeasured)).0,
        ReasonClass::Unmeasurable
    );
    let same = |i: &mut GreenInput| i.sources = vec![same_model(&["r1", "r2"])];
    green_of(of(&clean, &same));
    assert_eq!(codes(&not_green(of(&stuck, &same)).1), ["terminal"]);
    assert!(green_of(of(&stuck, &|_| {})).1.contains("scope proven"));
    assert!(green_of(of(&clean, &|_| {})).1.contains("stamps"));
}
