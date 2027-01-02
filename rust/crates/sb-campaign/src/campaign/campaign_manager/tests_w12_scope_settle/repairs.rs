//! "the system repairs its own checks, never charged (W09)".

use std::cell::Cell;

use sb_acceptance::campaign::model::MilestoneStatus;
use sb_acceptance::campaign::scope_types::{
    AcceptanceCheckRef, ReasonClass, RequirementStatus, RowOutcome,
};

use super::*;

#[test]
fn a_check_bound_to_something_the_game_does_not_register_is_written_again_and_measured_again_in_the_same_settle()
 {
    sb_rt::run(async {
        let h = Build::on().unregistered_until_regenerated().harness();
        let id = h.start().await.id.clone();
        h.complete(Done::default());
        h.at_milestone(&id, 1.0).await;
        let now = h.get(&id);
        let m1 = &now.milestones[0];
        assert_eq!(h.author.regenerated.borrow().len(), 1);
        assert_eq!(h.author.regenerated.borrow()[0].0, "EF-1");
        assert_eq!(m1.status, MilestoneStatus::Green);
        assert_eq!(m1.budgets.attempts, 1.0);
        let repairs = m1.budgets.writer_repairs.as_ref().unwrap();
        assert_eq!(
            (repairs.compile, repairs.rebinds, repairs.disputes),
            (0.0, 1.0, 0.0)
        );
        // Two verdicts were not stored: the repaired one is the milestone's.
        assert_eq!(h.storage.list_judgements(&id, Some("m1")).unwrap().len(), 1);
        let file = h.file(&id, "m1");
        assert_eq!(file.revisions, 2.0);
        let ef1 = by_label(&now, "EF-1");
        let test = file.tests.iter().find(|t| t.rid == ef1.rid).unwrap();
        let body = test.check.as_ref().unwrap().body.as_ref().unwrap();
        assert!(body.to_string_lossy().contains("repaired"));
        let superseded = ef1.checks.iter().filter(|c| {
            matches!(
                c,
                AcceptanceCheckRef::Test {
                    superseded_at_ms: Some(_),
                    ..
                }
            )
        });
        assert_eq!(superseded.count(), 1);
        h.end().await;
    })
    .unwrap();
}

#[test]
fn a_worker_s_dispute_of_a_failing_check_goes_to_its_writer_and_the_revised_check_is_what_decides()
{
    sb_rt::run(async {
        let author = Author::new();
        let revised = author.clone();
        let h = Build::on()
            .author(author)
            .failing(move |label| label == "EF-2" && revised.revised.borrow().is_empty())
            .harness();
        let id = h.start().await.id.clone();
        // The first settle writes the checks; EF-2 fails and the worker is sent back.
        h.complete(Done::default());
        h.submitted(2).await;
        assert!(h.author.revised.borrow().is_empty());
        let test_name = test_name_of(&by_label(&h.get(&id), "EF-2"));
        h.complete(Done::said(format!(
            "Built the boarding rule.\nACCEPTANCE DISPUTE {test_name}: a rider may board from a pier being lit, the GDD says lit"
        )));
        h.at_milestone(&id, 1.0).await;
        assert_eq!(h.author.revised.borrow().len(), 1);
        let (label, reason) = h.author.revised.borrow()[0].clone();
        assert_eq!(label, "EF-2");
        assert!(reason.contains("a rider may board from a pier being lit"), "{reason}");
        let m1 = h.get(&id).milestones[0].clone();
        assert_eq!(m1.status, MilestoneStatus::Green);
        assert_eq!(m1.budgets.writer_repairs.map(|r| r.disputes), Some(1.0));
        h.end().await;
    })
    .unwrap();
}

#[test]
fn a_file_the_system_rewrote_that_no_longer_compiles_is_the_system_s_fault_never_charged_and_its_good_siblings_are_not_rebound()
 {
    sb_rt::run(async {
        let author = Author::scripted(Script {
            repaired: Some(Box::new(|row| {
                Some(format!(
                    "global::NUnit.Framework.Assert.That({DOES_NOT_COMPILE} != null, \"{}\");",
                    label_of(row)
                ))
            })),
            ..Script::default()
        });
        let revised = author.clone();
        let h = Build::on()
            .author(author)
            .failing(move |label| label == "EF-2" && revised.revised.borrow().is_empty())
            .harness();
        let id = h.start().await.id.clone();
        // EF-2 fails on checks that compiled, EF-1 and EF-3 pass: one free bounce.
        h.complete(Done::default());
        h.submitted(2).await;
        let now = h.get(&id);
        assert_eq!(
            by_label(&now, "EF-1").last.unwrap().outcome,
            RowOutcome::Pass
        );
        assert_eq!(now.milestones[0].budgets.scope_bounces, Some(1.0));
        // The worker disputes EF-2; the writer's revision of it does not compile,
        // and every check in the file it shares is left out of the next run.
        let test_name = test_name_of(&by_label(&now, "EF-2"));
        h.complete(Done::said(format!(
            "Built the boarding rule.\nACCEPTANCE DISPUTE {test_name}: a rider may board from a pier being lit"
        )));
        h.submitted(3).await;
        let now = h.get(&id);
        let m1 = &now.milestones[0];
        assert_eq!(h.author.revised.borrow().len(), 1);
        assert!(!verdict(m1).green);
        // Nothing the worker did broke these bytes: no row is red, and nothing is charged.
        assert!(!reasons(m1).iter().any(|r| r.reason_class == ReasonClass::Red));
        for label in ["EF-1", "EF-2", "EF-3"] {
            let last = by_label(&now, label).last.unwrap();
            assert_eq!(last.outcome, RowOutcome::CheckFault, "{label}");
            assert_eq!(last.compiled_before, Some(false), "{label}");
        }
        // A fault that survived its one repair parks the milestone for a person; the worker is
        // not sent back for it.
        assert_eq!(m1.status, MilestoneStatus::Failed);
        let parked = m1.evidence.parked.as_ref().unwrap();
        assert!(!parked.reasons.iter().any(|r| r.reason_class == ReasonClass::Red));
        assert!(parked.queued.is_empty());
        assert_eq!(by_label(&now, "EF-1").status, RequirementStatus::CheckFault);
        assert!(!h.tasks.prompt(2).contains("THE MILESTONE IS NOT GREEN"));
        // The checks that passed were not rebound to a surface that never changed.
        assert_eq!(h.author.rebinds.get(), 0);
        h.end().await;
    })
    .unwrap();
}

#[test]
fn the_other_direction_bytes_that_compiled_and_that_the_worker_s_change_broke_are_rebound_and_the_rebound_check_decides()
 {
    sb_rt::run(async {
        let refactored = Rc::new(Cell::new(false));
        let author = Author::new();
        let mut build = Build::on().author(author.clone());
        let flag = refactored.clone();
        build = build.failing(move |label| label == "EF-2" && !flag.get());
        let flag = refactored.clone();
        build.worker_broke = Rc::new(move || flag.get() && author.rebinds.get() == 0);
        let h = build.harness();
        let id = h.start().await.id.clone();
        h.complete(Done::default());
        h.submitted(2).await;
        let bytes = h.storage.list_acceptance(&id, None).unwrap()[0]
            .file
            .sha256
            .clone();
        // The worker's refactor removes what the unchanged checks name.
        refactored.set(true);
        h.complete(Done::default());
        h.at_milestone(&id, 1.0).await;
        let m1 = h.get(&id).milestones[0].clone();
        assert!(h.author.rebinds.get() > 0);
        assert_eq!(h.author.repair_compiles.get(), 0);
        assert_ne!(
            h.storage.list_acceptance(&id, None).unwrap()[0].file.sha256,
            bytes
        );
        assert_eq!(m1.status, MilestoneStatus::Green);
        assert_eq!(m1.budgets.attempts, 1.0);
        h.end().await;
    })
    .unwrap();
}
