//! "a milestone is green only by the judge (scope gate on, W09)".

use sb_acceptance::campaign::model::{CampaignState, MilestoneStatus};
use sb_acceptance::campaign::requirement_identity::decode_requirement;
use sb_acceptance::campaign::scope_types::{
    GreenBasis, GreenReasonCode, ReasonClass, RequirementStatus, RowOutcome,
};
use std::cell::Cell;

use super::super::tests_support::sleep;
use super::*;

const MARKER: &str = "[SCOPE GATE — latest measurement]";

/// `(c.pendingCoverageGaps ?? []).map((g) => decodeRequirement(g).identity?.id)`.
pub(super) fn queued_ids(campaign: &StoredCampaign) -> Vec<String> {
    let gaps = campaign.delivery.pending_coverage_gaps.as_deref();
    gaps.unwrap_or_default()
        .iter()
        .filter_map(|g| decode_requirement(g.clone()).unwrap().identity)
        .map(|i| i.id.to_string())
        .collect()
}

/// The record `writePlaymodeRunRecord` of Strada.MCP leaves for the worker's own red run.
struct Record<'a> {
    total: u32,
    passed: u32,
    failed: &'a [&'a str],
    exceptions: u32,
    filter: Option<&'a str>,
}

impl Default for Record<'_> {
    fn default() -> Self {
        Record {
            total: 9,
            passed: 8,
            failed: &[],
            exceptions: 0,
            filter: None,
        }
    }
}

const ACCEPTANCE: &str = "Strada.Acceptance.M1.Acceptance_M1.R001_aaaaaa";

fn worker_record(h: &Harness, record: &Record<'_>) {
    let quoted = |t: &str| sb_js::json::stringify(&Value::from(t)).unwrap();
    let names: Vec<String> = record.failed.iter().map(|n| quoted(n)).collect();
    write(
        format!("{}/Recordings/tests/playmode-last.json", h.root),
        format!(
            r#"{{"measuredAt":"{}","result":"Failed(Child)","skipped":0,"filter":{},"categories":null,"exceptions":{},"exitCode":2,"reason":"tests-failed","total":{},"passed":{},"failed":{},"failedNames":[{}],"unfiltered":{}}}"#,
            iso_now(),
            record.filter.map_or_else(|| "null".to_owned(), quoted),
            record.exceptions,
            record.total,
            record.passed,
            record.failed.len(),
            names.join(","),
            record.filter.is_none(),
        ),
    );
}

#[test]
fn a_typed_task_stuck_with_failing_owned_rows_a_free_bounce_a_charged_bounce_then_parked_with_its_rows_queued_and_the_next_sprint_submitted()
 {
    sb_rt::run(async {
        let h = Build::on().failing(|label| label == "EF-2").harness();
        let campaign = h.start().await;
        let id = campaign.id.clone();
        let owned = campaign.milestones[0].spec.requirement_ids.as_ref();
        assert!(!owned.unwrap().is_empty());

        h.complete(Done::key(TerminalKey::TaskStuck));
        h.submitted(2).await;
        let now = h.get(&id);
        let m1 = &now.milestones[0];
        let ef2 = by_label(&now, "EF-2").rid;
        assert_eq!(m1.status, MilestoneStatus::Running);
        assert_eq!(m1.budgets.scope_bounces, Some(1.0));
        assert_eq!(m1.budgets.attempts, 1.0); // the first bounce is free
        assert!(prompt(m1).contains(MARKER));
        assert!(prompt(m1).contains("EF-2"));
        assert!(!verdict(m1).green);
        assert!(
            reasons(m1)
                .iter()
                .any(|r| r.code == GreenReasonCode::Terminal
                    && r.terminal == Some(TerminalKey::TaskStuck))
        );
        assert!(has_reason(m1, GreenReasonCode::RowFailing, &ef2));
        // The row's result is bound to the committed revision, in the form closure reads.
        let ef2_last = by_label(&now, "EF-2").last.unwrap();
        assert_eq!(ef2_last.revision, h.head());
        let ef1_last = by_label(&now, "EF-1").last.unwrap();
        assert_eq!(ef1_last.outcome, RowOutcome::Pass);
        // The checks are the system's own commit.
        assert!(
            h.git_log()
                .contains("campaign: acceptance checks for m1 (system-owned)")
        );
        assert_eq!(h.storage.list_judgements(&id, Some("m1")).unwrap().len(), 1);

        h.complete(Done::key(TerminalKey::TaskStuck));
        h.submitted(3).await;
        let now = h.get(&id);
        let m1 = &now.milestones[0];
        assert_eq!(m1.budgets.scope_bounces, Some(2.0));
        assert_eq!(m1.budgets.attempts, 2.0); // charged
        // One block, the latest.
        assert_eq!(prompt(m1).split(MARKER).count(), 2);

        h.complete(Done::key(TerminalKey::TaskStuck));
        h.at_milestone(&id, 1.0).await;
        h.submitted(4).await;
        let now = h.get(&id);
        let m1 = &now.milestones[0];
        let ef2 = by_label(&now, "EF-2").rid;
        assert_eq!(m1.status, MilestoneStatus::Failed);
        assert!(m1.evidence.parked.as_ref().unwrap().queued.contains(&ef2));
        assert_eq!(m1.budgets.attempts, 2.0);
        assert!(queued_ids(&now).contains(&ef2));
        assert_eq!(now.state, CampaignState::Executing);
        assert!(h.told.borrow().iter().any(|m| m.contains("PARKED")));
        h.end().await;
    })
    .unwrap();
}

#[test]
fn stuck_but_every_owned_row_passed_checks_written_by_a_different_model_green_with_the_scope_proven_caveat()
 {
    sb_rt::run(async {
        let h = Build::on().harness();
        let id = h.start().await.id.clone();
        h.complete(Done::key(TerminalKey::TaskStuck));
        h.at_milestone(&id, 1.0).await;
        let now = h.get(&id);
        let m1 = &now.milestones[0];
        assert_eq!(m1.status, MilestoneStatus::Green);
        assert!(verdict(m1).green);
        assert_eq!(verdict(m1).basis, Some(GreenBasis::Proven));
        let caveats = verdict(m1).caveats.as_deref().unwrap_or_default();
        let caveats: Vec<String> = caveats.iter().map(JsString::to_string_lossy).collect();
        assert!(caveats.join(" ").contains("scope proven"), "{caveats:?}");
        h.end().await;
    })
    .unwrap();
}

fn own_model() -> Rc<Author> {
    Author::scripted(Script {
        writer: Some(worker_writer()),
        ..Script::default()
    })
}

#[test]
fn the_same_rows_written_by_a_worker_s_own_model_do_not_prove_scope_a_stuck_run_is_not_green() {
    sb_rt::run(async {
        let h = Build::on().author(own_model()).harness();
        let id = h.start().await.id.clone();
        h.complete(Done::key(TerminalKey::TaskStuck));
        h.submitted(2).await;
        let now = h.get(&id);
        let m1 = &now.milestones[0];
        assert_eq!(m1.status, MilestoneStatus::Running);
        assert!(!verdict(m1).green);
        h.end().await;
    })
    .unwrap();
}

#[test]
fn a_milestone_that_owns_no_rows_green_on_done_and_passing_gates_vacuous_a_spent_gate_is_not_green()
{
    sb_rt::run(async {
        let h = Build::on().harness();
        let id = h.start().await.id.clone();
        h.complete(Done::default());
        h.at_milestone(&id, 1.0).await;
        h.submitted(2).await;
        // m2 owns no row: done, compiles, gates passed.
        h.complete(Done::default());
        h.at_milestone(&id, 2.0).await;
        let now = h.get(&id);
        let m2 = &now.milestones[1];
        let owned = m2.spec.requirement_ids.as_deref().unwrap_or_default();
        assert!(owned.is_empty());
        assert_eq!(m2.status, MilestoneStatus::Green);
        assert_eq!(verdict(m2).basis, Some(GreenBasis::Vacuous));
        h.end().await;
    })
    .unwrap();
}

#[test]
fn a_vacuous_milestone_whose_no_work_bounce_was_spent_is_not_green_the_second_completion_no_longer_stands_either_way()
 {
    sb_rt::run(async {
        let h = Build::on().harness();
        let id = h.start().await.id.clone();
        h.complete(Done::default());
        h.submitted(2).await;
        // m2 completes having changed nothing: the no-work gate bounces once…
        sleep(1100.0).await;
        let settle_untouched = || {
            let done = Done {
                result: "done (allegedly)".into(),
                ..Done::default()
            };
            h.settle(&h.current_task(), done);
        };
        settle_untouched();
        h.submitted(3).await;
        assert_eq!(h.get(&id).milestones[1].budgets.no_work_bounced, Some(true));
        // …and the second untouched completion is judged: the spent gate fails it.
        settle_untouched();
        h.submitted(4).await;
        let now = h.get(&id);
        let m2 = &now.milestones[1];
        assert_ne!(m2.status, MilestoneStatus::Green);
        assert!(
            reasons(m2)
                .iter()
                .any(|r| r.code == GreenReasonCode::GateFailed
                    && r.detail.to_string_lossy().contains("noWork"))
        );
        h.end().await;
    })
    .unwrap();
}

/// A filtered run's red line names its tests, as the producer's reader derives it.
fn filtered(names: &[&str]) -> TaskTestVerdict {
    let n = names.len();
    verdict_of(
        "unity_playmode_verify",
        &format!(
            "PlayMode verification FAILED: {n} of {n} tests failed (filter: {})",
            names.join(";")
        ),
    )
}

#[test]
fn a_red_record_naming_only_acceptance_tests_is_the_gate_s_to_judge_a_mixed_list_fails_the_sprint_as_before()
 {
    sb_rt::run(async {
        let h = Build::on().harness();
        let id = h.start().await.id.clone();
        h.complete(Done::verified(&filtered(&[ACCEPTANCE])));
        h.at_milestone(&id, 1.0).await;
        h.submitted(2).await;
        assert_eq!(h.get(&id).milestones[0].status, MilestoneStatus::Green);

        h.complete(Done::verified(&filtered(&[
            "Strada.Acceptance.M2.Acceptance_M2.R001_bbbbbb",
            "Ferry.Tests.DockTests.Opens",
        ])));
        h.submitted(3).await;
        let now = h.get(&id);
        let m2 = &now.milestones[1];
        assert_eq!(m2.status, MilestoneStatus::Running);
        assert_eq!(m2.budgets.attempts, 2.0); // the failure path charged it
        assert!(prompt(m2).contains("Tests were RED at completion"));
        h.end().await;
    })
    .unwrap();
}

#[test]
fn an_unfiltered_run_s_red_line_names_no_test_as_production_derives_it_this_attempt_s_fresh_record_red_only_on_acceptance_checks_leaves_the_sprint_to_the_gate()
 {
    sb_rt::run(async {
        let h = Build::on().harness();
        let id = h.start().await.id.clone();
        // What the verification tool prints for a whole-suite run, read by the producer's own
        // reader.
        let content = [
            "PlayMode verification FAILED: 1 of 9 tests failed (unfiltered — the whole PlayMode suite).",
            "",
            "Failed:",
            &format!("  {ACCEPTANCE}"),
            "      Expected: True  But was: False",
        ]
        .join("\n");
        let said = verdict_of("unity_playmode_verify", &content);
        assert_eq!(said.tests_green, Some(false));
        assert_eq!(said.failed_tests, None);
        worker_record(
            &h,
            &Record {
                failed: &[ACCEPTANCE],
                ..Record::default()
            },
        );
        h.complete(Done::verified(&said));
        h.submitted(2).await;
        let now = h.get(&id);
        let m1 = &now.milestones[0];
        assert!(!prompt(m1).contains("Tests were RED at completion"));
        assert_eq!(m1.budgets.attempts, 1.0);
        assert_eq!(now.current_milestone, 1.0);
        assert!(verdict(m1).green);
        assert_eq!(m1.status, MilestoneStatus::Green);
        h.end().await;
    })
    .unwrap();
}

#[test]
fn no_prose_verdict_and_the_producer_s_record_red_only_on_acceptance_checks_exit_2_failed_child_the_sprint_is_the_gate_s_to_judge()
 {
    sb_rt::run(async {
        let h = Build::on().harness();
        let id = h.start().await.id.clone();
        worker_record(
            &h,
            &Record {
                failed: &[ACCEPTANCE],
                ..Record::default()
            },
        );
        h.complete(Done::default());
        // The next sprint, or this one again when it was charged: either way a second submit.
        h.submitted(2).await;
        let now = h.get(&id);
        let m1 = &now.milestones[0];
        assert!(!prompt(m1).contains("Tests were RED at completion"));
        assert_eq!(m1.budgets.attempts, 1.0);
        assert_eq!(now.current_milestone, 1.0);
        assert!(verdict(m1).green);
        assert_eq!(m1.status, MilestoneStatus::Green);
        h.end().await;
    })
    .unwrap();
}

#[test]
fn a_red_line_that_states_no_counts_is_not_the_record_s_run_an_acceptance_only_record_from_earlier_in_the_attempt_does_not_waive_the_game_threw()
 {
    sb_rt::run(async {
        let h = Build::on().harness();
        let id = h.start().await.id.clone();
        // The worker's PlayMode run failed only on an acceptance check; its last observation was
        // an EditMode run that threw.
        worker_record(
            &h,
            &Record {
                failed: &[ACCEPTANCE],
                ..Record::default()
            },
        );
        let said = verdict_of(
            "unity_editmode_test",
            "EditMode tests all passed, but the game threw while running. A passing assertion does not mean nothing broke.",
        );
        assert_eq!(said.tests_green, Some(false));
        h.complete(Done::verified(&said));
        h.submitted(2).await;
        let now = h.get(&id);
        let m1 = &now.milestones[0];
        assert!(prompt(m1).contains(
            "Tests were RED at completion: EditMode tests all passed, but the game threw"
        ));
        assert_eq!(m1.budgets.attempts, 2.0);
        assert!(m1.evidence.scope_verdict.is_none());
        h.end().await;
    })
    .unwrap();
}

#[test]
fn a_record_red_only_on_acceptance_names_fails_the_sprint_as_before_when_it_is_red_for_another_reason_too_or_is_another_run()
 {
    sb_rt::run(async {
        let h = Build::on().harness_with(|options, _| options.max_milestone_attempts = Some(3.0));
        let id = h.start().await.id.clone();
        // No prose verdict; the record names only an acceptance check — and counts two runtime
        // exceptions.
        worker_record(
            &h,
            &Record {
                failed: &[ACCEPTANCE],
                exceptions: 2,
                ..Record::default()
            },
        );
        h.complete(Done::default());
        h.submitted(2).await;
        let now = h.get(&id);
        let m1 = &now.milestones[0];
        assert_eq!(m1.budgets.attempts, 2.0);
        assert!(prompt(m1).contains("Tests were RED at completion (NUnit record)"));
        assert!(m1.evidence.scope_verdict.is_none());

        // A red line naming nothing, beside a record of ANOTHER run (its counts are not the
        // line's).
        let said = verdict_of(
            "unity_playmode_verify",
            "PlayMode verification FAILED: 3 of 9 tests failed (unfiltered — the whole PlayMode suite).",
        );
        worker_record(
            &h,
            &Record {
                total: 2,
                passed: 1,
                failed: &[ACCEPTANCE],
                filter: Some(ACCEPTANCE),
                ..Record::default()
            },
        );
        h.complete(Done::verified(&said));
        h.until("the red line in the prompt", || {
            prompt(&h.get(&id).milestones[0])
                .contains("Tests were RED at completion: PlayMode verification FAILED: 3 of 9")
        })
        .await;
        assert!(h.get(&id).milestones[0].evidence.scope_verdict.is_none());
        h.end().await;
    })
    .unwrap();
}

#[test]
fn an_outage_key_takes_the_existing_outage_path_with_the_attempt_uncharged() {
    sb_rt::run(async {
        let h = Build::on().harness();
        let id = h.start().await.id.clone();
        h.complete(Done::key(TerminalKey::ProviderQuota));
        h.submitted(2).await;
        let now = h.get(&id);
        let m1 = &now.milestones[0];
        assert_eq!(m1.budgets.attempts, 1.0);
        assert_eq!(m1.status, MilestoneStatus::Running);
        assert!(m1.evidence.scope_verdict.is_none()); // it never reached the judge
        h.end().await;
    })
    .unwrap();
}

const LOST: &str = "PUBLICATION FAILED: the workspace commit threw before the work reached the project (disk full). The workspace is kept for salvage.";

#[test]
fn a_lost_publication_is_the_machinery_s_not_the_sprint_s_one_uncharged_resubmit_then_the_budget_applies()
 {
    sb_rt::run(async {
        let h = Build::on().harness();
        let id = h.start().await.id.clone();
        h.complete(Done::failed(LOST, TerminalKey::Error));
        h.submitted(2).await;
        let m1 = h.get(&id).milestones[0].clone();
        assert_eq!(m1.budgets.attempts, 1.0);
        assert_eq!(m1.budgets.scope_resubmits, Some(1.0));
        h.complete(Done::failed(LOST, TerminalKey::Error));
        h.submitted(3).await;
        assert_eq!(h.get(&id).milestones[0].budgets.attempts, 2.0);
        h.end().await;
    })
    .unwrap();
}

#[test]
fn the_uncharged_resubmit_is_spent_only_when_a_resubmit_follows_a_lost_publication_at_the_attempt_limit_leaves_it_for_the_next_budget()
 {
    sb_rt::run(async {
        let h = Build::on().harness();
        let id = h.start().await.id.clone();
        h.complete(Done::failed(
            "ran out of steps",
            TerminalKey::MaxStepsReached,
        ));
        h.submitted(2).await;
        assert_eq!(h.get(&id).milestones[0].budgets.attempts, 2.0);
        h.complete(Done::failed(LOST, TerminalKey::Error));
        // No attempt is left, so nothing is resubmitted: the milestone goes down the exhausted
        // path.
        h.in_state(&id, CampaignState::Failed).await;
        let m1 = h.get(&id).milestones[0].clone();
        assert_eq!(h.tasks.submitted(), 2);
        assert_eq!(m1.budgets.scope_resubmits.unwrap_or(0.0), 0.0);
        h.end().await;
    })
    .unwrap();
}

#[test]
fn w01_s_rule_on_a_completed_run_an_outage_under_the_machinery_s_own_error_takes_the_outage_path() {
    sb_rt::run(async {
        let h = Build::on().harness();
        let id = h.start().await.id.clone();
        // One node's bridge threw (the machinery's), another stopped on the provider's quota.
        h.complete(Done {
            integrity: integrity(&[TerminalKey::Error, TerminalKey::ProviderQuota], Some(1.0)),
            ..Done::default()
        });
        h.submitted(2).await;
        let m1 = h.get(&id).milestones[0].clone();
        assert!(m1.evidence.scope_verdict.is_none()); // the outage path, never the judge
        assert_eq!(m1.budgets.scope_resubmits.unwrap_or(0.0), 0.0);
        assert_eq!(m1.budgets.attempts, 1.0);
        h.end().await;
    })
    .unwrap();
}

#[test]
fn w01_s_rule_on_a_completed_run_an_error_the_worker_s_own_run_raised_is_red_not_an_uncharged_resubmit()
 {
    sb_rt::run(async {
        // Rows the worker's own model wrote, so no independent check proves the scope past the
        // error.
        let h = Build::on().author(own_model()).harness();
        let id = h.start().await.id.clone();
        // A node of the worker's run failed with no reason recorded: no infrastructure error is
        // counted.
        h.complete(Done {
            integrity: integrity(&[TerminalKey::Error, TerminalKey::Done], None),
            ..Done::default()
        });
        h.submitted(2).await;
        let m1 = h.get(&id).milestones[0].clone();
        let terminal = reasons(&m1)
            .iter()
            .find(|r| r.code == GreenReasonCode::Terminal);
        assert_eq!(terminal.map(|r| r.reason_class), Some(ReasonClass::Red));
        assert_eq!(m1.budgets.scope_bounces, Some(1.0));
        assert_eq!(m1.budgets.scope_resubmits.unwrap_or(0.0), 0.0);
        h.end().await;
    })
    .unwrap();
}

#[test]
fn a_tampered_check_is_red_and_the_stored_bytes_are_put_back() {
    sb_rt::run(async {
        let h = Build::on().failing(|label| label == "EF-2").harness();
        let id = h.start().await.id.clone();
        h.complete(Done::default()); // EF-2 fails: a free bounce, and the checks are now committed
        h.submitted(2).await;
        let file = h.storage.list_acceptance(&id, None).unwrap()[0]
            .file
            .clone();
        let source = file.source.to_string_lossy();
        let abs = format!("{}/{}", h.root, file.path);
        assert_eq!(std::fs::read_to_string(&abs).unwrap(), source);
        write(
            &abs,
            source.replacen("Assert.That(", "Assert.That(true || ", 1),
        );

        h.complete(Done::default());
        h.submitted(3).await;
        let m1 = h.get(&id).milestones[0].clone();
        let tamper = reasons(&m1)
            .iter()
            .find(|r| r.code == GreenReasonCode::Tamper)
            .unwrap();
        assert_eq!(tamper.reason_class, ReasonClass::Red);
        assert!(
            tamper
                .detail
                .to_string_lossy()
                .contains("restored to the system's bytes")
        );
        assert_eq!(std::fs::read_to_string(&abs).unwrap(), source);
        h.end().await;
    })
    .unwrap();
}

#[test]
fn a_worker_file_outside_the_folder_that_answers_for_a_check_is_named_as_the_worker_s_not_as_a_restored_system_file()
 {
    sb_rt::run(async {
        let h = Build::on().harness();
        let id = h.start().await.id.clone();
        write(
            format!("{}/Assets/Game/Spoof.cs", h.root),
            "namespace Strada.Acceptance.M1 { public class Spoof {} }\n",
        );
        h.complete(Done::default());
        h.submitted(2).await;
        let m1 = h.get(&id).milestones[0].clone();
        let tamper: Vec<String> = reasons(&m1)
            .iter()
            .filter(|r| r.code == GreenReasonCode::Tamper)
            .map(|r| r.detail.to_string_lossy())
            .collect();
        assert_eq!(tamper.len(), 1);
        assert!(tamper[0].contains("outside Assets/StradaAcceptance"));
        assert!(tamper[0].contains("Assets/Game/Spoof.cs"));
        assert!(!tamper[0].contains("restored to the system's bytes"));
        h.end().await;
    })
    .unwrap();
}

#[test]
fn a_check_fault_calls_the_writer_without_charging_past_its_budget_the_milestone_parks_and_the_row_is_a_check_fault()
 {
    sb_rt::run(async {
        let author = Author::scripted(Script {
            faulted: Some(Box::new(|row| {
                (label_of(row) == "EF-3").then(|| "the check asserts on a literal only".to_owned())
            })),
            ..Script::default()
        });
        let h = Build::on().author(author).harness();
        let id = h.start().await.id.clone();
        h.complete(Done::default());
        h.at_milestone(&id, 1.0).await;
        h.submitted(2).await;
        let now = h.get(&id);
        let m1 = &now.milestones[0];
        let ef3 = by_label(&now, "EF-3").rid;
        assert!(h.author.writes.get() > 0);
        // Never bounced or charged for the system's own check: the one settle parked it,
        // and a park spends the attempt budget so the ladder's walk skips it.
        assert_eq!(h.tasks.submitted(), 2);
        assert_eq!(m1.budgets.scope_bounces.unwrap_or(0.0), 0.0);
        assert_eq!(m1.status, MilestoneStatus::Failed);
        assert_eq!(m1.budgets.attempts, 2.0);
        let parked = m1.evidence.parked.as_ref().unwrap();
        assert!(
            parked.reasons.iter().any(
                |r| r.reason_class == ReasonClass::CheckFault && r.rid.as_deref() == Some(&ef3)
            )
        );
        assert!(!parked.queued.contains(&ef3));
        assert_eq!(by_label(&now, "EF-3").status, RequirementStatus::CheckFault);
        assert!(now.check_faults.clone().unwrap_or_default().contains(&ef3));
        h.end().await;
    })
    .unwrap();
}

#[test]
fn a_row_the_writer_cannot_observe_gets_one_uncharged_round_naming_what_to_expose_and_is_red_after_it()
 {
    sb_rt::run(async {
        let author = Author::scripted(Script {
            unbound: Some(Box::new(|row| {
                (label_of(row) == "EF-1").then(|| "the pier the ferry is docked at".to_owned())
            })),
            ..Script::default()
        });
        let h = Build::on().author(author).harness();
        let id = h.start().await.id.clone();
        h.complete(Done::default());
        h.submitted(2).await;
        let m1 = h.get(&id).milestones[0].clone();
        let unbound = reasons(&m1)
            .iter()
            .find(|r| r.code == GreenReasonCode::RowUnbound)
            .unwrap();
        assert_eq!(unbound.reason_class, ReasonClass::Unmeasurable);
        assert_eq!(unbound.detail, js("the pier the ferry is docked at"));
        assert_eq!(m1.budgets.attempts, 1.0);
        assert_eq!(m1.budgets.scope_bounces.unwrap_or(0.0), 0.0);
        assert!(
            h.tasks
                .prompt(1)
                .contains("expose: the pier the ferry is docked at")
        );

        h.complete(Done::default());
        h.submitted(3).await;
        let m1 = h.get(&id).milestones[0].clone();
        let unbound = reasons(&m1)
            .iter()
            .find(|r| r.code == GreenReasonCode::RowUnbound);
        assert_eq!(unbound.map(|r| r.reason_class), Some(ReasonClass::Red));
        assert_eq!(m1.budgets.scope_bounces, Some(1.0));
        h.end().await;
    })
    .unwrap();
}

#[test]
fn a_campaign_from_before_the_gate_gets_its_rows_at_its_next_settle_and_the_chat_is_told_what_was_read()
 {
    sb_rt::run(async {
        let h = Build::on().harness();
        let id = h.start().await.id.clone();
        // In flight before the gate: no rows, no owners.
        h.change(&id, |c| {
            c.requirements = None;
            c.scope_gate_since = None;
            for m in &mut c.milestones {
                m.spec.requirement_ids = None;
            }
        });
        assert!(h.get(&id).requirements.is_none());
        let told = h.told.borrow().len();
        h.complete(Done::default());
        h.at_milestone(&id, 1.0).await;
        assert!(!h.get(&id).requirements.as_ref().unwrap().rows.is_empty());
        assert!(
            h.told.borrow()[told..]
                .iter()
                .any(|m| m.starts_with("📋 GDD rows:"))
        );
        h.end().await;
    })
    .unwrap();
}

#[test]
fn a_regression_stays_a_regression_after_the_run_that_found_it_also_on_a_row_a_parked_milestone_owns()
 {
    sb_rt::run(async {
        let broke_ef1 = Rc::new(Cell::new(false));
        let flag = broke_ef1.clone();
        let h = Build::on()
            .failing(move |label| label == "EF-2" || (flag.get() && label == "EF-1"))
            .harness();
        let id = h.start().await.id.clone();
        // m1 parks on EF-2; EF-1 and EF-3 passed, and m1 is not a proven green.
        for settle in 0..3 {
            h.complete(Done::default());
            h.submitted(settle + 2).await;
        }
        let now = h.get(&id);
        assert!(now.milestones[0].evidence.parked.is_some());
        assert_eq!(now.current_milestone, 1.0);
        // m2's work breaks EF-1, which had passed.
        broke_ef1.set(true);
        h.complete(Done::default());
        h.submitted(5).await;
        let now = h.get(&id);
        let m2 = &now.milestones[1];
        let regressed = by_label(&now, "EF-1").rid;
        assert!(has_reason(m2, GreenReasonCode::Regression, &regressed));
        // The queued row that never passed is not m2's to answer for.
        let ef2 = by_label(&now, "EF-2").rid;
        assert!(!reasons(m2).iter().any(|r| r.rid.as_deref() == Some(&ef2)));
        // Still broken on the next settle: still a regression, not a green that forgot it.
        h.complete(Done::default());
        h.submitted(6).await;
        let now = h.get(&id);
        let m2 = &now.milestones[1];
        assert_eq!(now.current_milestone, 1.0);
        assert_ne!(m2.status, MilestoneStatus::Green);
        assert!(has_reason(m2, GreenReasonCode::Regression, &regressed));
        assert_eq!(m2.budgets.scope_bounces, Some(2.0));
        h.end().await;
    })
    .unwrap();
}
