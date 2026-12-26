//! `campaign/acceptance-author.test.ts`, one function for each `it`.

#![allow(clippy::unwrap_used)]

#[path = "author/fakes.rs"]
mod fakes;

use std::fs;
use std::path::Path;
use std::rc::Rc;

use fakes::*;
use sb_acceptance::campaign::acceptance_author::*;
use sb_acceptance::campaign::acceptance_files::{
    AcceptanceTestInput, harness_api_doc, lint_acceptance_body, render_acceptance_file,
};
use sb_acceptance::campaign::scope_types::*;
use sb_js::JsString;
use sb_replay::TempDir;

fn write(
    source: &Rc<Providers>,
    rows: &[RequirementRow],
    ctx: AcceptanceWriteContext,
) -> AcceptanceWriteResult {
    let (author, rows) = (author(source), rows.to_vec());
    run(async move { author.write(&rows, &ctx).await.unwrap() })
}

fn rids(rows: &[RequirementRow]) -> Vec<String> {
    rows.iter().map(|r| r.rid.clone()).collect()
}

fn checked(result: &AcceptanceWriteResult) -> Vec<String> {
    result.checks.iter().map(|c| c.rid.clone()).collect()
}

fn causes(result: &AcceptanceWriteResult) -> Vec<(String, &'static str)> {
    result
        .faulted
        .iter()
        .map(|f| (f.rid.clone(), f.cause.as_str()))
        .collect()
}

fn disclosure(result: &AcceptanceWriteResult) -> String {
    result
        .disclosure
        .as_ref()
        .map(JsString::to_string_lossy)
        .unwrap_or_default()
}

fn writer(provider: &str, model: &str, independence: WriterIndependence) -> AcceptanceWriter {
    AcceptanceWriter {
        provider: provider.to_owned(),
        model: model.to_owned(),
        independence,
    }
}

fn source(models: &[Model], answer: Answer) -> Rc<Providers> {
    Rc::new(Providers::new(models, answer))
}

fn says(text: String) -> Answer {
    Rc::new(move |_, _| text.clone())
}

fn render(
    pairs: &[(&RequirementRow, AcceptanceCheckBody)],
) -> sb_acceptance::campaign::acceptance_files::RenderedAcceptanceFile {
    let tests: Vec<_> = pairs
        .iter()
        .map(|(row, check)| AcceptanceTestInput { row, check })
        .collect();
    render_acceptance_file("m2", &tests).unwrap()
}

#[test]
fn carries_each_rows_own_words_and_nothing_a_worker_wrote() {
    // Everything a worker could have put on a row is planted: the last run's words, a check's
    // name, an ownership note. The context's struct has no place for a worker's report or code.
    let mut measured = range_row();
    measured.last = Some(RowResult {
        revision: "abc".to_owned(),
        run_id: None,
        at_ms: 1.0,
        outcome: RowOutcome::Fail,
        detail: "WORKER-REPORT-MARKER: I made glide faster".into(),
        compiled_before: None,
        check_sha: None,
        passed_with: None,
    });
    let mut named = rule_row();
    named.label = Some("HZ-1".into());
    named.checks = vec![AcceptanceCheckRef::Test {
        test_name: "Strada.Acceptance.M2.Acceptance_M2.TEST-BODY-MARKER".to_owned(),
        path: "Assets/StradaAcceptance/Acceptance_M2.cs".to_owned(),
        body_sha: "0".to_owned(),
        constructs: None,
        superseded_at_ms: None,
        weak: None,
    }];
    named.ownership = vec![RowOwnership {
        milestone_id: "m2".to_owned(),
        reason: OwnershipReason::CoveredSection,
        detail: Some("WORKER-REPORT-MARKER".into()),
        at_ms: 1.0,
    }];
    let rows = [measured, named];
    let source = source(&[WRITER], honest(&rows));

    let result = write(&source, &rows, ctx());

    let calls = source.calls.borrow();
    assert_eq!(calls.len(), 1);
    let (system, user) = (&calls[0].system, &calls[0].user);
    for row in &rows {
        assert!(user.contains(&row.text.to_string_lossy()));
    }
    for part in [
        "§2.1 Flight",
        "line: 12",
        "kind: range",
        "2 m/s ≤ value ≤ 4 m/s",
        "label: HZ-1",
        SURFACE,
    ] {
        assert!(user.contains(part), "{part}");
    }
    assert!(user.contains(&harness_api_doc(None)));
    for marker in [
        "WORKER-REPORT-MARKER",
        "TEST-BODY-MARKER",
        "WORKER-CODE-MARKER",
    ] {
        assert!(
            !system.contains(marker) && !user.contains(marker),
            "{marker}"
        );
    }
    assert_eq!(checked(&result), rids(&rows));
    assert!(result.faulted.is_empty());
    assert_eq!(
        result.writer,
        Some(writer(
            "writer-co",
            "writer-model",
            WriterIndependence::DifferentModel
        ))
    );
}

fn put(root: &TempDir, rel: &str, text: &str) {
    let path = root.join(rel);
    fs::create_dir_all(Path::new(&path).parent().unwrap()).unwrap();
    fs::write(path, text).unwrap();
}

#[test]
fn reads_a_project_on_disk_through_its_public_signatures_only() {
    let root = TempDir::new().unwrap();
    put(
        &root,
        "Packages/manifest.json",
        r#"{"dependencies":{"com.strada.core":"file:Submodules/Strada.Core"}}"#,
    );
    put(
        &root,
        "Assets/Glow/Glow.asmdef",
        r#"{"name":"Glow","references":["Strada.Core"]}"#,
    );
    put(
        &root,
        "Assets/Glow/Flight.cs",
        "namespace Glow {\n  public interface IFlight { float GlideSpeed { get; } }\n  public sealed class Flight : IFlight {\n    public float GlideSpeed { get { return 3f; /* WORKER-CODE-MARKER */ } }\n    private void Tune() { var x = \"WORKER-CODE-MARKER\"; }\n  }\n}\n",
    );
    put(
        &root,
        "Assets/Glow/Tests/Glow.Tests.asmdef",
        r#"{"name":"Glow.Tests","references":["Glow","UnityEngine.TestRunner"],"defineConstraints":["UNITY_INCLUDE_TESTS"]}"#,
    );
    put(
        &root,
        "Assets/Glow/Tests/FlightTests.cs",
        "namespace Glow.Tests { public class FlightTests { public void WORKER_TEST_MARKER() {} } }\n",
    );
    let rows = [range_row()];
    let source = source(&[WRITER], honest(&rows));

    let context =
        acceptance_write_context(&root.path(), "m2", &rows, &["worker-model".to_owned()]).unwrap();
    write(&source, &rows, context);

    let user = &source.calls.borrow()[0].user;
    assert!(user.contains("public interface global::Glow.IFlight"));
    assert!(user.contains("float GlideSpeed { get; }"));
    for absent in ["WORKER-CODE-MARKER", "WORKER_TEST_MARKER", "return 3f"] {
        assert!(!user.contains(absent), "{absent}");
    }
}

#[test]
fn asks_about_at_most_fifteen_rows_per_call() {
    let rows = many_rows(31);
    let source = source(&[WRITER], honest(&rows));

    let result = write(&source, &rows, ctx());

    let calls = source.calls.borrow();
    let sizes: Vec<usize> = calls.iter().map(|c| asked_rids(&c.user).len()).collect();
    assert_eq!(sizes, [WRITER_BATCH_ROWS, 15, 1]);
    let asked: Vec<String> = calls.iter().flat_map(|c| asked_rids(&c.user)).collect();
    assert_eq!(asked, rids(&rows));
    assert_eq!(result.checks.len(), 31);
    assert_eq!(result.calls, 3.0);
}

fn parsed(text: &str, asked: &[String]) -> WriterReply {
    parse_writer_reply(&text.into(), asked).unwrap()
}

#[test]
fn reads_the_object_alone_or_in_one_json_fence() {
    let asked = vec![rule_row().rid];
    let good = good_check(&asked[0], RequirementKind::Rule, false);
    let read = WriterReply::Read {
        checks: vec![good.clone()],
        unbound: Vec::new(),
    };

    assert_eq!(
        parsed(&reply(std::slice::from_ref(&good), &[]), &asked),
        read
    );
    let whole = reply(std::slice::from_ref(&good), &[]);
    let without_unbound = whole.strip_suffix(r#","unbound":[]}"#).unwrap();
    let fenced = format!("```json\n{without_unbound}}}\n```");
    assert_eq!(parsed(&fenced, &asked), read);
}

#[test]
fn rejects_prose_and_every_key_the_contract_does_not_name() {
    let asked = vec![rule_row().rid];
    let good = good_check(&asked[0], RequirementKind::Rule, false);
    let whole = reply(std::slice::from_ref(&good), &[]);
    let check = whole.strip_prefix(r#"{"checks":["#).unwrap();
    let check = check.split_once(r#"],"unbound""#).unwrap().0;
    let open = check.strip_suffix('}').unwrap();
    let rid = &asked[0];
    let rejected = |text: String| matches!(parsed(&text, &asked), WriterReply::Refused(_));

    assert!(rejected("Here are the checks you asked for.".to_owned()));
    assert!(rejected(format!("Sure! {whole}")));
    assert!(rejected(format!(
        r#"{{"checks":[{check}],"unbound":[],"notes":"x"}}"#
    )));
    assert!(rejected(format!(
        r#"{{"checks":[{open},"assert":"Is.True"}}],"unbound":[]}}"#
    )));
    assert!(rejected(format!(
        r#"{{"checks":[],"unbound":[{{"rid":"{rid}","missingObservable":"x","hint":"y"}}]}}"#
    )));
    // A row nobody asked about, a row answered twice, a part that is not text.
    let mut other = good.clone();
    other.rid = "req-999-ffffffffffff".to_owned();
    assert!(rejected(reply(&[other], &[])));
    assert!(rejected(reply(&[good], &[(rid, "x")])));
    assert!(rejected(format!(
        r#"{{"checks":[{{"rid":"{rid}","body":["a"]}}]}}"#
    )));
}

#[test]
fn asks_once_more_after_a_reply_it_cannot_read_and_never_a_third_time() {
    let rows = [rule_row(), range_row()];
    let source = source(
        &[WRITER],
        says("I wrote the tests in FlightTests.cs, they all pass.".to_owned()),
    );

    let result = write(&source, &rows, ctx());

    let calls = source.calls.borrow();
    assert_eq!(calls.len(), 2);
    assert!(calls[1].user.contains("not the JSON object asked for"));
    assert!(result.checks.is_empty());
    assert_eq!(
        causes(&result),
        rows.iter()
            .map(|r| (r.rid.clone(), "unparseable"))
            .collect::<Vec<_>>()
    );
    assert_eq!(result.calls, 2.0);
}

#[test]
fn an_extra_key_costs_a_regeneration_and_the_corrected_reply_is_taken() {
    let rows = [rule_row()];
    let fair = honest(&rows);
    let first = reply(&[honest_check(&rows[0])], &[]).replacen(
        r#""body""#,
        r#""explanation":"reads lives","body""#,
        1,
    );
    let source = source(
        &[WRITER],
        Rc::new(move |user, call| {
            if call == 1 {
                first.clone()
            } else {
                fair(user, call)
            }
        }),
    );

    let result = write(&source, &rows, ctx());

    let calls = source.calls.borrow();
    assert_eq!(calls.len(), 2);
    assert!(calls[1].user.contains("explanation"));
    assert_eq!(checked(&result), rids(&rows));
    assert!(result.faulted.is_empty());
}

#[test]
fn a_refused_check_is_regenerated_once_with_its_problems() {
    let rows = [rule_row(), range_row()];
    let fair = honest(&rows);
    // The guardrail shape: an assertion on reflection, which cannot fail on behaviour.
    let mut reflection = honest_check(&rows[0]);
    reflection.body = Some(format!("{NUNIT}.Assert.That(typeof(global::Glow.ILives).GetInterfaces().Length, {NUNIT}.Is.GreaterThanOrEqualTo(2));").as_str().into());
    let first = reply(&[reflection, honest_check(&rows[1])], &[]);
    let source = source(
        &[WRITER],
        Rc::new(move |user, call| {
            if call == 1 {
                first.clone()
            } else {
                fair(user, call)
            }
        }),
    );

    let result = write(&source, &rows, ctx());

    let calls = source.calls.borrow();
    assert_eq!(calls.len(), 2);
    // Only the refused row is asked again, with what was wrong and what it returned.
    assert_eq!(
        asked_rids(&calls[1].user),
        std::slice::from_ref(&rows[0].rid)
    );
    assert!(calls[1].user.contains("reflection only"));
    assert!(calls[1].user.contains("GetInterfaces().Length"));
    let mut got = checked(&result);
    got.sort();
    assert_eq!(got, rids(&rows));
    for check in &result.checks {
        let row = rows.iter().find(|r| r.rid == check.rid).unwrap();
        assert!(lint_acceptance_body(row, check).unwrap().ok);
    }
    assert!(result.faulted.is_empty());
}

#[test]
fn a_check_still_refused_after_its_regeneration_is_a_fault_not_a_third_call() {
    let rows = [range_row()];
    // A numeric row whose writer insists on asserting the GDD's numbers itself.
    let mut check = good_check(&rows[0].rid, RequirementKind::Rule, false);
    check.body = Some(format!("{NUNIT}.Assert.That(Service<global::Glow.IFlight>().GlideSpeed, {NUNIT}.Is.InRange(2, 4));").as_str().into());
    let source = source(&[WRITER], says(reply(&[check], &[])));

    let result = write(&source, &rows, ctx());

    assert_eq!(source.calls.borrow().len(), 2);
    assert!(result.checks.is_empty());
    assert_eq!(result.faulted.len(), 1);
    assert_eq!(result.faulted[0].cause, AcceptanceWriteFaultCause::Lint);
    let problems: Vec<String> = result.faulted[0]
        .problems
        .iter()
        .map(JsString::to_string_lossy)
        .collect();
    assert!(problems.join(" ").contains("observe"));
}

#[test]
fn a_row_the_reply_leaves_out_is_asked_again_then_reported_missing() {
    let rows = [rule_row(), input_row()];
    let first = rows[0].clone();
    // A writer that only ever answers for the first row, whatever it is asked.
    let source = source(
        &[WRITER],
        Rc::new(move |user, _| {
            let checks: Vec<_> = asked_rids(user)
                .iter()
                .filter(|r| **r == first.rid)
                .map(|_| honest_check(&first))
                .collect();
            reply(&checks, &[])
        }),
    );

    let result = write(&source, &rows, ctx());

    let calls = source.calls.borrow();
    assert_eq!(calls.len(), 2);
    assert_eq!(
        asked_rids(&calls[1].user),
        std::slice::from_ref(&rows[1].rid)
    );
    assert_eq!(checked(&result), std::slice::from_ref(&rows[0].rid));
    assert_eq!(causes(&result), [(rows[1].rid.clone(), "missing")]);
}

#[test]
fn the_checks_it_returns_render_into_the_systems_file() {
    let rows = [rule_row(), range_row(), input_row()];
    let source = source(&[WRITER], honest(&rows));

    let result = write(&source, &rows, ctx());

    let pairs: Vec<_> = result
        .checks
        .iter()
        .map(|check| {
            (
                rows.iter().find(|r| r.rid == check.rid).unwrap(),
                check.clone(),
            )
        })
        .collect();
    let rendered = render(&pairs);
    assert_eq!(rendered.tests.len(), 3);
    // The GDD's numbers are the system's: the range row's assertion is built from the bounds.
    assert!(
        rendered
            .source
            .to_string_lossy()
            .contains(&format!("{NUNIT}.Is.InRange(2d, 4d)"))
    );
}

#[test]
fn unbound_rows_pass_through_and_cost_no_regeneration() {
    let rows = [rule_row(), input_row()];
    let missing = "a public flap counter on global::Glow.IFlight";
    let source = source(
        &[WRITER],
        says(reply(&[honest_check(&rows[0])], &[(&rows[1].rid, missing)])),
    );

    let result = write(&source, &rows, ctx());

    assert_eq!(source.calls.borrow().len(), 1);
    assert_eq!(
        result.unbound,
        [AcceptanceUnbound {
            rid: rows[1].rid.clone(),
            missing_observable: missing.into()
        }]
    );
    assert_eq!(checked(&result), std::slice::from_ref(&rows[0].rid));
    assert!(result.faulted.is_empty());
}

fn workers(names: &[&str]) -> Vec<String> {
    names.iter().map(|n| (*n).to_owned()).collect()
}

const THIRD: Model = Model {
    name: "third-co",
    model: "third-model",
    served_by: None,
};

#[test]
fn takes_the_configured_writer_when_its_model_did_not_work_on_the_milestone() {
    let source = source(&[WORKER, WRITER, THIRD], says(String::new()));
    let picked = author_with(&source, Some(("third-co", "third-model")), &[])
        .pick_writer(&workers(&["worker-model"]))
        .unwrap()
        .unwrap();
    assert_eq!(
        picked.writer,
        writer(
            "third-co",
            "third-model",
            WriterIndependence::DifferentModel
        )
    );
    assert_eq!(picked.disclosure, None);
    // A bare provider, never a chain: a chain could fall over to the worker's model.
    assert_eq!(*source.built.borrow(), ["bare:third-co:third-model"]);
}

#[test]
fn passes_over_a_configured_writer_whose_model_is_the_workers() {
    let source = source(&[WORKER, WRITER], says(String::new()));
    // The same model under another spelling is still the worker's.
    let picked = author_with(&source, Some(("worker-co", "worker-model")), &[])
        .pick_writer(&workers(&["opencode/Worker-Model"]))
        .unwrap()
        .unwrap();
    assert_eq!(
        picked.writer,
        writer(
            "writer-co",
            "writer-model",
            WriterIndependence::DifferentModel
        )
    );
}

#[test]
fn skips_a_candidate_that_is_cooling_down_or_outside_the_operators_chain() {
    let chain = Rc::new(
        Providers::new(&[WORKER, WRITER, THIRD], says(String::new())).allowing_all_but("writer-co"),
    );
    let picked = author(&chain)
        .pick_writer(&workers(&["worker-model"]))
        .unwrap()
        .unwrap();
    assert_eq!(picked.writer.provider, "third-co");

    let cooling = source(&[WORKER, WRITER, THIRD], says(String::new()));
    let picked = author_with(&cooling, None, &["third-co", "writer-co"])
        .pick_writer(&workers(&["worker-model"]))
        .unwrap()
        .unwrap();
    assert_eq!(
        picked.writer,
        writer("worker-co", "worker-model", WriterIndependence::SameModel)
    );
}

#[test]
fn with_only_the_workers_model_healthy_writes_with_it_as_same_model_and_says_so() {
    let rows = [rule_row()];
    let source = source(&[WORKER], honest(&rows));

    let result = write(&source, &rows, ctx());

    assert_eq!(source.calls.borrow().len(), 1);
    assert_eq!(
        result.writer,
        Some(writer(
            "worker-co",
            "worker-model",
            WriterIndependence::SameModel
        ))
    );
    assert!(disclosure(&result).contains("worker-model"));
    assert!(disclosure(&result).contains("cannot prove"));
}

#[test]
fn when_the_milestones_models_were_not_recorded_no_writer_can_be_shown_independent() {
    let source = source(&[WRITER], says(String::new()));
    let picked = author(&source).pick_writer(&[]).unwrap().unwrap();
    assert_eq!(picked.writer.independence, WriterIndependence::SameModel);
    assert!(picked.disclosure.unwrap().contains("not recorded"));
}

#[test]
fn with_no_healthy_model_calls_nothing_and_faults_every_row_as_no_writer() {
    let rows = [rule_row(), range_row()];
    let source = source(&[WORKER, WRITER], honest(&rows));
    let author = author_with(&source, None, &["worker-co", "writer-co"]);

    let asked = rows.to_vec();
    let result = run(async move { author.write(&asked, &ctx()).await.unwrap() });

    assert!(source.calls.borrow().is_empty());
    assert_eq!(result.calls, 0.0);
    assert_eq!(result.writer, None);
    assert!(result.checks.is_empty());
    assert_eq!(
        causes(&result),
        rows.iter()
            .map(|r| (r.rid.clone(), "no-writer"))
            .collect::<Vec<_>>()
    );
    assert!(disclosure(&result).contains("no healthy model"));
}

#[test]
fn a_reply_served_by_a_workers_model_is_recorded_as_same_model() {
    let rows = [rule_row()];
    let fell_over = Model {
        served_by: Some(("worker-co", "worker-model")),
        ..WRITER
    };
    let source = Rc::new(Providers::new(&[fell_over], honest(&rows)).without_bare());

    let result = write(&source, &rows, ctx());

    assert_eq!(
        result.writer,
        Some(writer(
            "worker-co",
            "worker-model",
            WriterIndependence::SameModel
        ))
    );
    assert!(disclosure(&result).contains("worker-model"));
}

#[test]
fn describe_names_the_configured_writer_or_auto() {
    let source = source(&[WRITER], says(String::new()));
    assert!(
        author_with(&source, Some(("writer-co", "writer-model")), &[])
            .describe()
            .starts_with("writer-co:writer-model (configured)")
    );
    assert!(author(&source).describe().starts_with("auto"));
}

#[test]
fn never_spends_more_calls_than_the_callers_budget() {
    let rows = many_rows(31);
    let source = source(&[WRITER], honest(&rows));

    let result = write(
        &source,
        &rows,
        AcceptanceWriteContext {
            max_calls: Some(2.0),
            ..ctx()
        },
    );

    assert_eq!(source.calls.borrow().len(), 2);
    assert_eq!(result.calls, 2.0);
    assert_eq!(result.checks.len(), 30);
    assert_eq!(
        causes(&result).iter().map(|c| c.1).collect::<Vec<_>>(),
        ["budget"]
    );
}

#[test]
fn an_unreadable_budget_spends_nothing() {
    let rows = [rule_row()];
    let source = source(&[WRITER], honest(&rows));

    let result = write(
        &source,
        &rows,
        AcceptanceWriteContext {
            max_calls: Some(f64::NAN),
            ..ctx()
        },
    );

    assert!(source.calls.borrow().is_empty());
    assert_eq!(
        causes(&result).iter().map(|c| c.1).collect::<Vec<_>>(),
        ["budget"]
    );
}

#[test]
fn never_spends_more_than_ten_calls_in_one_request_and_caps_every_calls_output() {
    let rows = many_rows(WRITER_BATCH_ROWS * MAX_WRITER_CALLS + 5);
    let source = source(&[WRITER], honest(&rows));

    let result = write(
        &source,
        &rows,
        AcceptanceWriteContext {
            max_calls: Some(50.0),
            ..ctx()
        },
    );

    let calls = source.calls.borrow();
    assert_eq!(calls.len(), MAX_WRITER_CALLS);
    assert_eq!(
        result
            .faulted
            .iter()
            .filter(|f| f.cause == AcceptanceWriteFaultCause::Budget)
            .count(),
        5
    );
    for call in calls.iter() {
        let cap = call.max_tokens.unwrap();
        assert!(cap > 0.0 && cap <= 16_000.0);
    }
}

#[test]
fn regenerate_asks_once_for_one_row_with_the_problems_it_was_given() {
    let rows = [rule_row()];
    let source = source(&[WRITER], honest(&rows));
    let problem = "the review found the check reads a constant the game never changes";
    let (author, row) = (author(&source), rows[0].clone());

    let result = run(async move {
        author
            .regenerate(&row, &[problem.into()], &ctx())
            .await
            .unwrap()
    });

    let calls = source.calls.borrow();
    assert_eq!(calls.len(), 1);
    assert_eq!(asked_rids(&calls[0].user), rids(&rows));
    assert!(calls[0].user.contains(problem));
    assert_eq!(checked(&result), rids(&rows));
}

#[test]
fn rebind_writes_against_the_new_surface_it_is_given_from_the_old_check() {
    let rows = [range_row()];
    let source = source(&[WRITER], honest(&rows));
    let new_surface = "public interface global::Glow.Motion.IGlide\n  float Speed { get; }";
    let (author, row) = (author(&source), rows[0].clone());

    run(async move {
        author
            .rebind(
                &row,
                &"Service<global::Glow.IFlight>().GlideSpeed".into(),
                &new_surface.into(),
                &ctx(),
            )
            .await
            .unwrap()
    });

    let calls = source.calls.borrow();
    assert_eq!(calls.len(), 1);
    assert!(calls[0].user.contains(new_surface));
    assert!(!calls[0].user.contains(SURFACE));
    assert!(
        calls[0]
            .user
            .contains("Service<global::Glow.IFlight>().GlideSpeed")
    );
}

#[test]
fn revise_shows_the_dispute_as_the_workers_claim_clipped_beside_the_runs_failure() {
    let rows = [rule_row()];
    let source = source(&[WRITER], honest(&rows));
    let reason: JsString = format!("thorns only cost a life on hard mode {}", "x".repeat(5000))
        .as_str()
        .into();
    let (author, row) = (author(&source), rows[0].clone());

    run(async move {
        let body = honest_check(&row).body.unwrap();
        author
            .revise(
                &row,
                &body,
                &reason,
                &"Expected: 2 But was: 3".into(),
                &ctx(),
            )
            .await
            .unwrap()
    });

    let calls = source.calls.borrow();
    let user = &calls[0].user;
    assert_eq!(calls.len(), 1);
    assert!(user.to_lowercase().contains("worker's claim"));
    assert!(user.contains("thorns only cost a life on hard mode"));
    assert!(!user.contains(&"x".repeat(5000)));
    assert!(user.contains("Expected: 2 But was: 3"));
}

#[test]
fn repair_compile_asks_only_about_the_check_an_error_sits_in_and_faults_a_test_without_a_row() {
    let rule = rule_row();
    let range = range_row();
    let mut misspelt = honest_check(&range);
    misspelt.observe = Some("Service<global::Glow.IFlight>().GlideSpeedd".into());
    let rendered = render(&[(&rule, honest_check(&rule)), (&range, misspelt)]);
    let file = AcceptanceSource {
        milestone_id: "m2".to_owned(),
        path: rendered.path.clone(),
        sha256: rendered.sha256.clone(),
        source: rendered.source.clone(),
        writer: writer(
            "writer-co",
            "writer-model",
            WriterIndependence::DifferentModel,
        ),
        revisions: 1.0,
        tests: rendered.tests.clone(),
    };
    let text = rendered.source.to_string_lossy();
    let line = text
        .split('\n')
        .position(|l| l.contains("GlideSpeedd"))
        .unwrap()
        + 1;
    let errors = [AcceptanceCompileError {
        path: rendered.path.as_str().into(),
        line: Some(line as f64),
        code: Some("CS1061".into()),
        message: "'IFlight' does not contain a definition for 'GlideSpeedd'".into(),
    }];
    let both = [rule.clone(), range.clone()];
    let first = source(&[WRITER], honest(&both));
    let (writer_one, file_one, ctx_one) = (
        author(&first),
        file.clone(),
        AcceptanceWriteContext {
            rows: Some(both.to_vec()),
            ..ctx()
        },
    );

    let result = run(async move {
        writer_one
            .repair_compile(&file_one, &errors, &ctx_one)
            .await
            .unwrap()
    });

    let calls = first.calls.borrow();
    assert_eq!(calls.len(), 1);
    assert_eq!(asked_rids(&calls[0].user), std::slice::from_ref(&range.rid));
    assert!(
        calls[0]
            .user
            .contains("does not contain a definition for 'GlideSpeedd'")
    );
    assert!(calls[0].user.contains("GlideSpeedd"));
    assert_eq!(checked(&result), std::slice::from_ref(&range.rid));

    // An error no single check holds is shown to every check; a test with no row passed is
    // faulted, not guessed at.
    let second = source(&[WRITER], honest(&both));
    let (writer_two, ctx_two) = (
        author(&second),
        AcceptanceWriteContext {
            rows: Some(vec![range.clone()]),
            ..ctx()
        },
    );
    let whole = [AcceptanceCompileError {
        path: rendered.path.as_str().into(),
        line: None,
        code: None,
        message: "the assembly failed".into(),
    }];
    let unplaced = run(async move {
        writer_two
            .repair_compile(&file, &whole, &ctx_two)
            .await
            .unwrap()
    });
    assert_eq!(
        asked_rids(&second.calls.borrow()[0].user),
        std::slice::from_ref(&range.rid)
    );
    assert_eq!(causes(&unplaced), [(rule.rid.clone(), "no-row")]);
}
