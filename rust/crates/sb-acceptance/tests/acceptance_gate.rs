//! `campaign/acceptance-gate.test.ts`, one function for each `it` (an `it.each` is one).

#![allow(clippy::unwrap_used)]

use std::cell::{Cell, RefCell};
use std::collections::HashSet;
use std::future::ready;
use std::rc::Rc;

use sb_acceptance::campaign::acceptance_files::{AcceptanceMaterializeMode, AcceptanceSyncResult};
use sb_acceptance::campaign::acceptance_gate::*;
use sb_acceptance::campaign::playmode_run::PlaymodeRunEvidence;
use sb_acceptance::campaign::scope_types::*;
use sb_acceptance::campaign::scope_verdict::ExpectedAcceptanceTest;
use sb_contracts::{AppError, LocalFuture};
use sb_js::JsString;
use sb_js::json::Value;
use sb_replay::{TempDir, object};

const FILE: &str = "Assets/StradaAcceptance/Acceptance_M1.cs";

fn name_of(i: usize) -> String {
    format!("Strada.Acceptance.M1.Acceptance_M1.R{i:03}_abcdef")
}

fn names_up_to(n: usize) -> Vec<String> {
    (1..=n).map(name_of).collect()
}

fn js(list: &[String]) -> Vec<JsString> {
    list.iter().map(|n| n.as_str().into()).collect()
}

fn split(filter: &JsString) -> Vec<String> {
    filter
        .to_string_lossy()
        .split(';')
        .map(str::to_owned)
        .collect()
}

fn record(names: &[String], failed: &[String]) -> PlaymodeRunEvidence {
    PlaymodeRunEvidence {
        found: true,
        total: Some(names.len() as f64),
        passed: Some((names.len() - failed.len()) as f64),
        failed: Some(failed.len() as f64),
        skipped: Some(0.0),
        failed_names: Some(js(&failed[..failed.len().min(50)])),
        filter: Some(names.join(";").as_str().into()),
        run_id: Some("run-1".into()),
        ..PlaymodeRunEvidence::default()
    }
}

fn batch(record: PlaymodeRunEvidence) -> AcceptanceBatch {
    AcceptanceBatch {
        run_id: Some("run-1".to_owned()),
        record,
        content: None,
        refused: None,
    }
}

fn settled<T: 'static>(value: Result<T, AppError>) -> LocalFuture<'static, Result<T, AppError>> {
    Box::pin(ready(value))
}

/// The collaborators, and what was asked of them.
struct Fake {
    deps: AcceptanceGateDeps,
    runs: Rc<Cell<usize>>,
    restored: Rc<RefCell<Vec<(usize, AcceptanceMaterializeMode)>>>,
    removed: Rc<Cell<usize>>,
    tamper: Rc<RefCell<Vec<String>>>,
    _root: TempDir,
}

fn deps(run: impl Fn(&JsString) -> Result<AcceptanceBatch, AppError> + 'static) -> Fake {
    let root = TempDir::new().unwrap();
    let runs = Rc::new(Cell::new(0));
    let restored: Rc<RefCell<Vec<_>>> = Rc::default();
    let removed = Rc::new(Cell::new(0));
    let tamper: Rc<RefCell<Vec<String>>> = Rc::default();
    let (counted, noted, gone, found) = (
        runs.clone(),
        restored.clone(),
        removed.clone(),
        tamper.clone(),
    );
    Fake {
        deps: AcceptanceGateDeps {
            project_root: root.path(),
            run_batch: Some(Rc::new(move |filter| {
                counted.set(counted.get() + 1);
                settled(run(&filter))
            })),
            revision: Rc::new(|| settled(Ok("rev-1".to_owned()))),
            restore: Rc::new(move |sources, mode| {
                noted.borrow_mut().push((sources.len(), mode));
                Ok(AcceptanceSyncResult {
                    tamper: found.borrow().clone(),
                    ..AcceptanceSyncResult::default()
                })
            }),
            remove_ephemeral: Rc::new(move || {
                gone.set(gone.get() + 1);
                Ok(())
            }),
            assembly_refusal: None,
            lock: None,
            after_release: None,
        },
        runs,
        restored,
        removed,
        tamper,
        _root: root,
    }
}

/// Every test asked for passes.
fn all_pass() -> Fake {
    deps(|filter| Ok(batch(record(&split(filter), &[]))))
}

fn not_there() -> Fake {
    deps(|_| {
        Ok(batch(PlaymodeRunEvidence {
            found: false,
            ..PlaymodeRunEvidence::default()
        }))
    })
}

fn measure_with(
    deps: &AcceptanceGateDeps,
    n: usize,
    mode: AcceptanceMaterializeMode,
    compiled_before: &[String],
) -> AcceptanceMeasurement {
    let deps = deps.clone();
    let expected: Vec<ExpectedAcceptanceTest> = names_up_to(n)
        .iter()
        .map(|test| ExpectedAcceptanceTest {
            test_name: test.as_str().into(),
            path: FILE.into(),
        })
        .collect();
    let compiled_before: HashSet<JsString> = js(compiled_before).into_iter().collect();
    sb_rt::run(async move {
        let request = AcceptanceMeasureRequest {
            sources: &[],
            expected: &expected,
            mode,
            compiled_before: &compiled_before,
        };
        measure_acceptance(deps, &request).await.unwrap()
    })
    .unwrap()
}

fn measure(deps: &AcceptanceGateDeps, n: usize) -> AcceptanceMeasurement {
    measure_with(deps, n, AcceptanceMaterializeMode::Committed, &[])
}

fn outcomes(m: &AcceptanceMeasurement) -> Vec<&'static str> {
    m.tests.iter().map(|(_, t)| t.outcome.as_str()).collect()
}

fn outcome_of(m: &AcceptanceMeasurement, name: &str) -> &'static str {
    let name = JsString::from(name);
    m.tests
        .iter()
        .find(|(n, _)| *n == name)
        .unwrap()
        .1
        .outcome
        .as_str()
}

fn kind(m: &AcceptanceMeasurement) -> Option<&'static str> {
    m.run.refusal.as_ref().map(|r| r.kind.as_str())
}

#[test]
fn admits_this_runs_record_of_exactly_the_tests_asked_for() {
    let m = measure(&all_pass().deps, 3);
    assert!(m.run.admitted);
    assert_eq!(m.run.revision, "rev-1");
    assert_eq!(outcomes(&m), ["pass", "pass", "pass"]);
}

#[test]
fn refuses_a_record_that_is_not_the_run_asked_for_and_reads_no_pass_from_it() {
    type Make = fn(&[String]) -> PlaymodeRunEvidence;
    let cases: [(&str, Make, &str); 5] = [
        (
            "a different filter",
            |names| PlaymodeRunEvidence {
                filter: Some(names[1..].join(";").as_str().into()),
                ..record(names, &[])
            },
            "foreign-record",
        ),
        (
            "another run's id",
            |names| PlaymodeRunEvidence {
                run_id: Some("run-0".into()),
                ..record(names, &[])
            },
            "foreign-record",
        ),
        (
            "a skipped test",
            |names| PlaymodeRunEvidence {
                skipped: Some(1.0),
                passed: Some(names.len() as f64 - 1.0),
                ..record(names, &[])
            },
            "skipped",
        ),
        (
            "one test short",
            |names| PlaymodeRunEvidence {
                total: Some(names.len() as f64 - 1.0),
                passed: Some(names.len() as f64 - 1.0),
                ..record(names, &[])
            },
            "count-mismatch",
        ),
        (
            "counts that do not add up",
            |names| PlaymodeRunEvidence {
                passed: Some(names.len() as f64 - 1.0),
                ..record(names, &[])
            },
            "count-mismatch",
        ),
    ];
    for (what, make, refused) in cases {
        let fake = deps(move |filter| Ok(batch(make(&split(filter)))));
        let m = measure(&fake.deps, 3);
        assert!(!m.run.admitted, "{what}");
        assert_eq!(kind(&m), Some(refused), "{what}");
        assert!(!outcomes(&m).contains(&"pass"), "{what}");
    }
}

#[test]
fn refuses_a_run_not_bound_to_its_ticket_and_a_record_that_is_not_there() {
    let refused = deps(|_| {
        Ok(AcceptanceBatch {
            refused: Some(AcceptanceRefusal {
                kind: AcceptanceRefusalKind::ForeignRecord,
                detail: "the receipt was refused".into(),
            }),
            ..batch(record(&[name_of(1)], &[]))
        })
    });
    assert_eq!(kind(&measure(&refused.deps, 1)), Some("foreign-record"));
    assert_eq!(kind(&measure(&not_there().deps, 1)), Some("no-record"));
}

#[test]
fn no_runner_no_assembly_an_unbound_tree_never_a_pass_and_nothing_is_run() {
    let mut none = not_there();
    none.deps.run_batch = None;
    assert_eq!(kind(&measure(&none.deps, 1)), Some("no-runner"));

    let mut no_assembly = not_there();
    no_assembly.deps.assembly_refusal = Some(Rc::new(|| {
        Ok(Some(AcceptanceRefusal {
            kind: AcceptanceRefusalKind::NoAssembly,
            detail: "no runtime assembly".into(),
        }))
    }));
    assert_eq!(kind(&measure(&no_assembly.deps, 1)), Some("no-assembly"));
    assert_eq!(no_assembly.runs.get(), 0);

    let mut dirty = not_there();
    dirty.deps.revision = Rc::new(|| settled(Ok(String::new())));
    assert_eq!(kind(&measure(&dirty.deps, 1)), Some("tree-moved"));
    assert_eq!(dirty.runs.get(), 0);
}

#[test]
fn a_revision_that_moved_while_the_run_ran_measured_nothing() {
    let mut fake = all_pass();
    let calls = Cell::new(0);
    fake.deps.revision = Rc::new(move || {
        let revision = if calls.replace(calls.get() + 1) == 0 {
            "rev-1"
        } else {
            "rev-2"
        };
        settled(Ok(revision.to_owned()))
    });
    let m = measure(&fake.deps, 2);
    assert!(!m.run.admitted);
    assert_eq!(kind(&m), Some("tree-moved"));
    assert_eq!(outcomes(&m), ["unmeasured", "unmeasured"]);
}

#[test]
fn attributes_sixty_failures_past_the_name_cap_by_running_the_rest_in_chunks() {
    let failing: HashSet<String> = names_up_to(60).into_iter().collect();
    let fake = deps(move |filter| {
        let names = split(filter);
        let failed: Vec<String> = names
            .iter()
            .filter(|n| failing.contains(*n))
            .cloned()
            .collect();
        Ok(batch(record(&names, &failed)))
    });
    let m = measure(&fake.deps, 70);
    assert!(m.run.admitted);
    assert_eq!(m.run.unattributed, 0.0);
    assert_eq!(m.run.failed_names.len(), 60);
    let count = |outcome| outcomes(&m).iter().filter(|o| **o == outcome).count();
    assert_eq!((count("fail"), count("pass")), (60, 10));
    // the first run, one chunk of the twenty it did not name, and the re-run of the sixty
    assert_eq!(fake.runs.get(), 3);
}

#[test]
fn a_failure_past_the_cap_that_no_chunk_names_is_never_read_as_a_pass() {
    let fake = deps(|filter| {
        let names = split(filter);
        // the chunk run fails without naming anything
        Ok(batch(if names.len() == 70 {
            record(&names, &names_up_to(55))
        } else {
            PlaymodeRunEvidence {
                failed: Some(1.0),
                passed: Some(names.len() as f64 - 1.0),
                ..record(&names, &[])
            }
        }))
    });
    let m = measure(&fake.deps, 70);
    assert!(m.run.unattributed > 0.0);
    assert!(!outcomes(&m).contains(&"pass"));
}

#[test]
fn a_failure_that_passes_on_its_one_rerun_is_flaky() {
    let first = Cell::new(true);
    let fake = deps(move |filter| {
        let failed = if first.replace(false) {
            vec![name_of(2)]
        } else {
            Vec::new()
        };
        Ok(batch(record(&split(filter), &failed)))
    });
    let m = measure(&fake.deps, 3);
    assert_eq!(m.run.flaky, js(&[name_of(2)]));
    assert_eq!(outcome_of(&m, &name_of(2)), "flaky");
    assert_eq!(outcome_of(&m, &name_of(1)), "pass");
}

#[test]
fn a_file_that_does_not_compile_is_a_check_fault_unless_it_compiled_before() {
    let fake = deps(|filter| {
        Ok(AcceptanceBatch {
            content: Some(format!("{FILE}(14,9): error CS0103: The name 'Dock' does not exist in the current context").as_str().into()),
            ..batch(PlaymodeRunEvidence {
                total: Some(0.0),
                passed: Some(0.0),
                ..record(&split(filter), &[])
            })
        })
    });
    let m = measure_with(
        &fake.deps,
        2,
        AcceptanceMaterializeMode::Committed,
        &[name_of(1)],
    );
    assert!(!m.run.admitted);
    assert_eq!(m.run.acceptance_compile_errors.len(), 1);
    let found: Vec<_> = m
        .tests
        .iter()
        .map(|(_, t)| (t.outcome.as_str(), t.compiled_before))
        .collect();
    assert_eq!(found, [("fail", Some(true)), ("check-fault", Some(false))]);
}

#[test]
fn restores_before_the_run_and_takes_ephemeral_checks_back_out() {
    let fake = all_pass();
    *fake.tamper.borrow_mut() = vec![FILE.to_owned()];
    let m = measure_with(&fake.deps, 1, AcceptanceMaterializeMode::Ephemeral, &[]);
    assert_eq!(
        *fake.restored.borrow(),
        [(0, AcceptanceMaterializeMode::Ephemeral)]
    );
    assert_eq!(m.run.tamper, [FILE]);
    assert_eq!(fake.removed.get(), 1);
}

#[test]
fn committed_checks_stay_and_a_runner_that_throws_is_a_refusal() {
    let committed = all_pass();
    measure(&committed.deps, 1);
    assert_eq!(committed.removed.get(), 0);
    let throwing = deps(|_| Err(AppError::new("the editor is busy")));
    let m = measure_with(&throwing.deps, 1, AcceptanceMaterializeMode::Ephemeral, &[]);
    assert_eq!(kind(&m), Some("runner-error"));
    assert_eq!(throwing.removed.get(), 1);
}

#[test]
fn what_the_run_wrote_is_handed_on_after_the_lock_is_let_go() {
    let mut fake = not_there();
    let order: Rc<RefCell<Vec<&str>>> = Rc::default();
    let (removing, locking, after) = (order.clone(), order.clone(), order.clone());
    fake.deps.remove_ephemeral = Rc::new(move || {
        removing.borrow_mut().push("removeEphemeral");
        Ok(())
    });
    fake.deps.lock = Some(Rc::new(move || {
        let releasing = locking.clone();
        settled(Ok(AcceptanceLock {
            acquired: true,
            release: Rc::new(move || {
                releasing.borrow_mut().push("release");
                Ok(())
            }),
        }))
    }));
    fake.deps.after_release = Some(Rc::new(move || {
        after.borrow_mut().push("afterRelease");
        settled(Ok(()))
    }));
    measure_with(&fake.deps, 1, AcceptanceMaterializeMode::Ephemeral, &[]);
    assert_eq!(
        *order.borrow(),
        ["removeEphemeral", "release", "afterRelease"]
    );
}

#[test]
fn a_lock_nobody_could_take_runs_nothing() {
    let mut fake = not_there();
    fake.deps.lock = Some(Rc::new(|| {
        settled(Ok(AcceptanceLock {
            acquired: false,
            release: Rc::new(|| Ok(())),
        }))
    }));
    assert_eq!(kind(&measure(&fake.deps, 1)), Some("lock"));
    assert_eq!(fake.runs.get(), 0);
}

#[test]
fn reads_failure_messages_and_compile_errors_naming_the_acceptance_folder() {
    let content = [
        "PlayMode verification FAILED: 2 of 3 tests failed (filter: …).",
        "total=3 passed=1 failed=2",
        "",
        "Failed:",
        &format!("  {}", name_of(1)),
        "      Expected: lit But was: dark",
        &format!("  {}", name_of(2)),
        "      [strada-acceptance:no-service] IDock is not registered",
        "      --- output ---",
        "      boot ok",
        "",
        "Exceptions logged during play:",
        "  NullReferenceException",
    ]
    .join("\n");
    let failures: Vec<(String, String)> = failure_messages_in(Some(&content.as_str().into()))
        .unwrap()
        .iter()
        .map(|f| (f.name.to_string_lossy(), f.message.to_string_lossy()))
        .collect();
    assert_eq!(
        failures,
        [
            (name_of(1), "Expected: lit But was: dark".to_owned()),
            (
                name_of(2),
                "[strada-acceptance:no-service] IDock is not registered boot ok".to_owned()
            ),
        ]
    );
    let output = [
        "/abs/project/Assets/StradaAcceptance/Acceptance_M1.cs(14,9): error CS0103: The name 'Dock' does not exist",
        "Assets/Game/Ferry.cs(3,1): error CS1002: ; expected",
    ]
    .join("\n");
    assert_eq!(
        acceptance_compile_errors_in(Some(&output.as_str().into())).unwrap(),
        [AcceptanceCompileError {
            path: FILE.into(),
            line: Some(14.0),
            code: Some("CS0103".into()),
            message: "The name 'Dock' does not exist".into(),
        }]
    );
}

#[test]
fn an_admitted_receipt_binds_the_record_only_with_the_counts_and_the_very_filter() {
    let names = [name_of(1), name_of(2)];
    let held = record(&names, &names[1..]);
    let filter: JsString = names.join(";").as_str().into();
    let ask = |counts: Option<[f64; 3]>, scope: &JsString| {
        let number = |i: usize| counts.map_or(Value::Undefined, |c| Value::Number(c[i]));
        let payload = object([
            ("total", number(0)),
            ("passed", number(1)),
            ("failed", number(2)),
            ("filter", Value::String(scope.clone())),
        ]);
        acceptance_disagrees_with_receipt(payload.as_object(), &held, &filter)
    };
    assert_eq!(ask(Some([2.0, 1.0, 1.0]), &filter), None);
    assert!(
        ask(Some([2.0, 2.0, 0.0]), &filter)
            .unwrap()
            .contains("not the run its receipt describes")
    );
    assert!(
        ask(Some([2.0, 1.0, 1.0]), &name_of(1).as_str().into())
            .unwrap()
            .contains("another test filter")
    );
    assert!(ask(None, &filter).unwrap().contains("states no counts"));
}

/// `rmSync` words a refusal in its own way. Root is refused nothing, so there is nothing to see.
#[cfg(unix)]
#[test]
fn a_previous_record_the_system_will_not_let_go_is_worded_as_rm_words_it() {
    use std::os::unix::fs::PermissionsExt as _;
    let fake = all_pass();
    let folder = format!("{}/Recordings/tests", fake.deps.project_root);
    std::fs::create_dir_all(&folder).unwrap();
    let record = format!("{folder}/playmode-last.json");
    std::fs::write(&record, "{}").unwrap();
    let mode = |bits| {
        std::fs::set_permissions(&folder, std::fs::Permissions::from_mode(bits)).unwrap();
    };
    mode(0o500);
    if std::fs::write(format!("{folder}/probe"), "").is_ok() {
        return;
    }
    let measured = measure(&fake.deps, 1);
    mode(0o700);
    assert_eq!(fake.runs.get(), 0);
    let said = format!("{measured:?}");
    let want = format!(
        "the previous run record could not be removed (EACCES, Permission denied: '{record}')"
    );
    assert!(said.contains(&want), "{said}");
}
