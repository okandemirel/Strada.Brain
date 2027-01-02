//! "a check the independent review called weak (scope gate on, W09 + W13)".

use std::cell::{Cell, RefCell};

use sb_acceptance::campaign::model::CampaignState;
use sb_acceptance::campaign::review_findings::{
    ApplyOptions, ReviewFindings, ReviewWeakCheck, apply_review_findings,
};
use sb_acceptance::campaign::scope_types::{AcceptanceCheckRef, GreenReasonCode, RowOutcome};
use sb_acceptance::campaign::types::PlayerBuildEvidence;
use sb_providers::agents::review::codex_second_opinion::SecondOpinion;

use super::super::manager::RunAnswer;
use super::super::tests_support::{
    object_of, write_player_verdict, write_playthrough_verdict, write_run_record,
};
use super::gate::queued_ids;
use super::*;

const REOPENED: &str =
    "the independent review reopened 1 GDD row(s) whose check it found weak (EF-2 (§2))";

fn review_text(weak: &[(&str, &str)]) -> String {
    let quoted = |t: &str| sb_js::json::stringify(&Value::from(t)).unwrap();
    let weak: Vec<String> = weak
        .iter()
        .map(|(rid, why)| format!(r#"{{"rid":{},"why":{}}}"#, quoted(rid), quoted(why)))
        .collect();
    format!(
        "VERDICT: NOT DELIVERABLE\nBLOCKERS: 1. a weak check\n{{\"weakChecks\":[{}],\"missing\":[]}}",
        weak.join(",")
    )
}

/// A reviewer that counts its prompts and answers what `weak` gives for each round.
fn reviewer(
    options: &mut CampaignManagerOptions,
    prompts: &Rc<Cell<usize>>,
    weak: impl Fn(usize) -> Vec<(String, String)> + 'static,
) {
    let prompts = prompts.clone();
    options.independent_reviewer = Some(Rc::new(move |_, _| {
        prompts.set(prompts.get() + 1);
        let found = weak(prompts.get());
        let found: Vec<(&str, &str)> = found.iter().map(|(a, b)| (&**a, &**b)).collect();
        let text = review_text(&found);
        Box::pin(async move {
            Ok(SecondOpinion {
                ok: true,
                model: "reviewer-model".into(),
                text: js(&text),
                ms: 1.0,
                error: None,
            })
        })
    }));
}

/// Every delivery proof but the scope gate's own stands: the suite, the build, the player, and
/// (with [`complete_proven`]) the play-through. The original stubs the manager's measurements;
/// here the manager measures collaborators that answer well. The GDD is on disk already.
fn delivery_proofs_stand(options: &mut CampaignManagerOptions, root: &str) {
    options.run_playmode_suite = Some(Rc::new(|root, run_id| {
        Box::pin(async move {
            write_run_record(
                &root,
                &object_of(
                    r#"{"result":"Passed","total":4,"passed":4,"failed":0,"skipped":0,"failedNames":[],"unfiltered":true}"#,
                ),
                Some(&run_id),
            );
            Ok(Some(RunAnswer {
                receipt: None,
                detail: Some(js(
                    "PlayMode verification passed: 4 of 4 tests passed (unfiltered — the whole PlayMode suite)",
                )),
            }))
        })
    }));
    // A build is not part of the project's tree.
    write(format!("{root}/.git/info/exclude"), "Builds/\n");
    let artifact = format!("{root}/Builds/Ferry.app");
    options.build_player = Some(Rc::new(move |_, _, _| {
        write(&artifact, "player bytes");
        let evidence = PlayerBuildEvidence {
            ran: true,
            ok: Some(true),
            target: Some("StandaloneOSX".into()),
            artifact_path: Some(js(&artifact)),
            size_bytes: Some(1_000_000.0),
            duration_ms: Some(1_000.0),
            scenes: Some(1.0),
            ..PlayerBuildEvidence::default()
        };
        Box::pin(async move { Ok(evidence) })
    }));
    options.run_player = Some(Rc::new(|root, _, _, _| {
        Box::pin(async move {
            write_player_verdict(&root, true, &[]);
            Ok(None)
        })
    }));
}

/// A structural check that finds nothing.
fn no_structure_findings(h: &Harness) {
    *h.manager.hooks.structure.borrow_mut() = Some(Rc::new(|_| (None, Vec::new())));
}

/// `completeSprint` with this attempt's play-through on disk.
fn complete_proven(h: &Harness) {
    write_playthrough_verdict(&h.root, true, &[]);
    h.complete(Done::default());
}

/// The delivery decision was taken this round: delivered, or held with the final sprint's
/// resumption armed.
fn settled_round(h: &Harness, id: &str) -> bool {
    let c = h.get(id);
    c.state == CampaignState::Done
        || (c.state == CampaignState::Failed && c.auto_revive_at.is_some())
}

fn retired_as_weak(check: &AcceptanceCheckRef) -> bool {
    matches!(check, AcceptanceCheckRef::Test { weak: Some(_), .. })
}

#[test]
fn holds_delivery_naming_the_row_is_asked_once_a_round_and_the_next_settle_replaces_the_check_once_its_writer_told_why_and_delivers()
 {
    sb_rt::run(async {
        let why = "it asserts that a view exists, not that a rider boards only from a lit pier";
        let prompts: Rc<Cell<usize>> = Rc::default();
        let weak_rid: Rc<RefCell<String>> = Rc::default();
        let (asked, rid) = (prompts.clone(), weak_rid.clone());
        let h = Build::on().one_rung().harness_with(move |options, root| {
            options.delivery_resume_delay_ms = Some(50.0);
            reviewer(options, &asked, move |round| {
                if round == 1 {
                    vec![(rid.borrow().clone(), why.to_owned())]
                } else {
                    Vec::new()
                }
            });
            delivery_proofs_stand(options, root);
        });
        no_structure_findings(&h);
        let id = h.start().await.id.clone();
        *weak_rid.borrow_mut() = by_label(&h.get(&id), "EF-2").rid;
        complete_proven(&h);
        // Round one: every other proof stands, the review reopens EF-2, and delivery is held on
        // it.
        h.until("the first round's decision", || settled_round(&h, &id))
            .await;
        let c = h.get(&id);
        let m1 = &c.milestones[0];
        assert_eq!(c.state, CampaignState::Failed);
        assert_eq!(prompts.get(), 1);
        let proofs = proofs(m1);
        assert!(proofs.contains(REOPENED), "{proofs}");
        let kinds = m1
            .evidence
            .delivery_failure_kinds
            .clone()
            .unwrap_or_default();
        assert!(kinds.iter().any(|k| k == "reviewReopened"));
        assert!(last_error(&c).contains("EF-2"));
        let ef2 = by_label(&c, "EF-2");
        let retired = ef2.checks.iter().find(|x| retired_as_weak(x));
        assert!(matches!(
            retired,
            Some(AcceptanceCheckRef::Test {
                superseded_at_ms: Some(_),
                ..
            })
        ));
        // The final milestone carries the row, so no coverage sprint is queued for it.
        let pending = c.delivery.pending_coverage_gaps.clone();
        assert!(pending.unwrap_or_default().is_empty());

        // Round two: the campaign resumes the final sprint by itself; its settle writes the one
        // replacement.
        h.submitted(2).await;
        complete_proven(&h);
        h.in_state(&id, CampaignState::Done).await;
        let c = h.get(&id);
        let m1 = &c.milestones[0];
        {
            let regenerated = h.author.regenerated.borrow();
            assert_eq!(regenerated.len(), 1);
            assert_eq!(regenerated[0].0, "EF-2");
            assert_eq!(regenerated[0].1, [why]);
        }
        assert_eq!(h.author.writes.get(), 1);
        let file = h.file(&id, "m1");
        let tests: Vec<_> = file
            .tests
            .iter()
            .filter(|t| t.rid == *weak_rid.borrow())
            .collect();
        assert_eq!(tests.len(), 1);
        let body = tests[0].check.as_ref().unwrap().body.as_ref().unwrap();
        assert!(body.to_string_lossy().contains("repaired"));
        assert_eq!(by_label(&c, "EF-2").last.unwrap().outcome, RowOutcome::Pass);
        assert!(verdict(m1).green);
        assert_eq!(prompts.get(), 2);
        h.end().await;
    })
    .unwrap();
}

#[test]
fn a_weak_check_on_a_row_an_earlier_milestone_owns_is_queued_for_a_coverage_sprint() {
    sb_rt::run(async {
        let prompts: Rc<Cell<usize>> = Rc::default();
        let weak_rid: Rc<RefCell<String>> = Rc::default();
        let (asked, rid) = (prompts.clone(), weak_rid.clone());
        let h = Build::on().harness_with(move |options, root| {
            reviewer(options, &asked, move |_| {
                vec![(rid.borrow().clone(), "it asserts a literal".to_owned())]
            });
            delivery_proofs_stand(options, root);
        });
        no_structure_findings(&h);
        let id = h.start().await.id.clone();
        *weak_rid.borrow_mut() = by_label(&h.get(&id), "EF-2").rid;
        for sprint in 0..3 {
            complete_proven(&h);
            if sprint < 2 {
                h.submitted(sprint + 2).await;
            }
        }
        h.until("the delivery decision", || settled_round(&h, &id))
            .await;
        let c = h.get(&id);
        assert_eq!(c.state, CampaignState::Failed);
        assert_eq!(prompts.get(), 1);
        let proofs = proofs(c.milestones.last().unwrap());
        assert!(
            proofs.contains("reopened 1 GDD row(s) whose check it found weak (EF-2"),
            "{proofs}"
        );
        assert_eq!(queued_ids(&c), [weak_rid.borrow().clone()]);
        h.end().await;
    })
    .unwrap();
}

#[test]
fn the_settle_writes_the_replacement_with_the_reviewer_s_reason_and_a_retired_test_leaves_its_file_even_when_no_replacement_is_written_yet()
 {
    sb_rt::run(async {
        let author = Author::scripted(Script {
            regenerate: Some(Box::new(|row, _| {
                let label = label_of(row);
                let mut result = AcceptanceWriteResult {
                    checks: Vec::new(),
                    unbound: Vec::new(),
                    faulted: Vec::new(),
                    writer: Some(checker()),
                    calls: 1.0,
                    disclosure: None,
                };
                if label == "EF-2" {
                    result.unbound.push(AcceptanceUnbound {
                        rid: row.rid.clone(),
                        missing_observable: js("the pier a rider boards from"),
                    });
                } else {
                    result.checks.push(check_body(
                        &row.rid,
                        &format!(
                            "global::NUnit.Framework.Assert.That(PlaythroughView != null, \"{label} replaced\");"
                        ),
                    ));
                }
                result
            })),
            ..Script::default()
        });
        let settles = Rc::new(Cell::new(0));
        let round = settles.clone();
        let h = Build::on()
            .author(author)
            .failing(move |label| label == "EF-1" && round.get() == 1)
            .harness();
        let id = h.start().await.id.clone();
        settles.set(1);
        h.complete(Done::default());
        h.submitted(2).await;
        // The review's shape, applied by its own function: EF-2 and EF-3 retired as weak.
        let stored = h.get(&id);
        let ef2 = by_label(&stored, "EF-2");
        let ef3 = by_label(&stored, "EF-3");
        let short = |name: &str| name.rsplit('.').next().unwrap().to_owned();
        let weak = |row: &RequirementRow, why: &str| ReviewWeakCheck {
            rid: row.rid.clone().into(),
            why: js(why),
        };
        let findings = ReviewFindings {
            found: true,
            weak_checks: vec![
                weak(&ef2, "EF-2 asserts a literal"),
                weak(&ef3, "EF-3 asserts a literal"),
            ],
            missing: Vec::new(),
            unreadable: Vec::new(),
        };
        h.change(&id, |c| {
            let applied = apply_review_findings(
                c.requirements.as_ref().unwrap(),
                &findings,
                ApplyOptions {
                    gdd_text: c.gdd_text.as_ref(),
                    at_ms: sb_rt::date_now(),
                },
            )
            .unwrap();
            c.requirements = Some(applied.ledger);
        });
        let source = h.storage.list_acceptance(&id, None).unwrap()[0]
            .file
            .source
            .to_string_lossy();
        assert!(source.contains(&short(&test_name_of(&ef2))));

        settles.set(2);
        h.complete(Done::default());
        h.submitted(3).await;
        let expected = |label: &str| (label.to_owned(), vec![format!("{label} asserts a literal")]);
        assert_eq!(
            *h.author.regenerated.borrow(),
            [expected("EF-2"), expected("EF-3")]
        );
        assert_eq!(h.author.writes.get(), 1);
        let file = h.file(&id, "m1");
        let now = h.get(&id);
        let mut in_file: Vec<String> = file.tests.iter().map(|t| t.rid.clone()).collect();
        in_file.sort();
        let mut left = vec![by_label(&now, "EF-1").rid, ef3.rid.clone()];
        left.sort();
        assert_eq!(in_file, left);
        let source = file.source.to_string_lossy();
        assert!(!source.contains(&short(&test_name_of(&ef2))));
        assert!(source.contains("EF-3 replaced"));
        // EF-2 has no check now, and the worker is asked once to expose what its writer could
        // not observe.
        let ef2_reason = reasons(&now.milestones[0])
            .iter()
            .find(|r| r.rid.as_deref() == Some(&ef2.rid));
        assert_eq!(
            ef2_reason.map(|r| r.code),
            Some(GreenReasonCode::RowUnbound)
        );
        h.end().await;
    })
    .unwrap();
}
