//! Lines 6744-7127: what a delivery may not be claimed without.

use std::cell::RefCell;
use std::rc::Rc;

use sb_acceptance::campaign::campaign_status::describe_build;
use sb_acceptance::campaign::model::CampaignState;
use sb_acceptance::campaign::requirement_identity::{RequirementIdentity, encode_requirement};
use sb_acceptance::campaign::types::PlayerBuildEvidence;
use sb_contracts::AppError;
use sb_contracts::tasks::types::TaskCancelReason;

use super::closure::{leaves_executing, run_to_spent_remediation};
use super::support::*;
use crate::campaign::campaign_manager::manager::{BuildPlayer, CampaignManagerOptions};
use crate::campaign::campaign_manager::scope_service::CompileVerdict;

const GREEN: &str =
    "PlayMode verification passed: 42 of 42 tests passed (unfiltered — the whole PlayMode suite)";

/// The design, two sprints green, the final sprint submitted.
async fn to_the_final(fx: &Fx, gdd: &str) -> String {
    let id = fx.start_gdd(gdd, Some("docs/Game_GDD.md"));
    fx.wait_submitted(1).await;
    fx.settle("sprint A done");
    fx.wait_submitted(2).await;
    fx.settle("sprint B done");
    fx.wait_submitted(3).await;
    id
}

fn complete(fx: &Fx, task: &str, detail: &str) {
    fx.tasks().set_verification(task, detail, true);
    fx.tasks().emit("task:completed", task, "green, shipping");
}

/// Rounds of `settle` until the campaign leaves `executing` or the limit is reached.
async fn rounds(fx: &Fx, id: &str, limit: usize, say: impl Fn(usize) -> String) {
    for i in 0..limit {
        if fx.state(id) != CampaignState::Executing {
            break;
        }
        let before = fx.submitted();
        fx.settle(&say(i));
        wait!(fx.submitted() > before || fx.state(id) != CampaignState::Executing);
    }
}

fn proofs_of(fx: &Fx, id: &str) -> String {
    let stored = fx.get(id);
    let proofs = stored.milestones[2]
        .evidence
        .delivery_proofs_missing
        .clone();
    proofs
        .unwrap()
        .iter()
        .map(text)
        .collect::<Vec<_>>()
        .join(" ")
}

fn said(fx: &Fx, part: &str) -> bool {
    fx.messages_text("\n").contains(part)
}

/// The timed manager with a 20 ms delivery resume.
fn resuming(fx: &Fx, planner: Rc<Planner>) -> CampaignManagerOptions {
    let mut options = fx.timed_options(planner);
    options.delivery_resume_delay_ms = Some(20.0);
    options
}

/// …with the suite and a green compile.
fn verifying(fx: &Fx, planner: Rc<Planner>) -> CampaignManagerOptions {
    let mut options = resuming(fx, planner);
    options.run_playmode_suite = Some(fx.suite_runner());
    *fx.compile_verdict.borrow_mut() = CompileVerdict {
        ok: true,
        ran: true,
        errors: Some(0.0),
        detail: None,
        receipt: None,
        refused: None,
    };
    options.verify_compile = Some(fx.compiler());
    options
}

/// Every gate, a 20 ms delivery resume and a 10 ms implementation revival.
fn gated(fx: &Fx, planner: Rc<Planner>) -> CampaignManagerOptions {
    let mut options = fx.gated_options(planner);
    options.delivery_resume_delay_ms = Some(20.0);
    options.implementation_revive_delay_ms = Some(10.0);
    options
}

fn stopped_for_good(fx: &Fx, id: &str) -> bool {
    let stored = fx.get(id);
    stored.state == CampaignState::Failed && stored.auto_revive_at.is_none_or(|at| at == 0.0)
}

/// The final sprint completes green until `rounds` pass or the campaign stops.
async fn complete_final_until(fx: &Fx, id: &str, done: impl Fn() -> bool) {
    for _ in 0..12 {
        if done() {
            break;
        }
        let task = fx.task_of(id, 2).unwrap();
        complete(fx, &task, GREEN);
        // The gate answered.
        wait!(done() || fx.task_of(id, 2).as_deref() != Some(task.as_str()));
    }
}

#[test]
fn an_audit_that_could_not_run_is_not_an_audit_that_passed() {
    case(async |fx| {
        fx.fresh("campaigns-audit-down.db");
        let planner = Planner::new().audit_fails("All providers are in cooldown");
        fx.start(verifying(&fx, planner));
        let id = to_the_final(&fx, "# GDD").await;
        complete_final_until(&fx, &id, || fx.state(&id) != CampaignState::Executing).await;
        assert_ne!(fx.state(&id), CampaignState::Done);
        wait!(said(&fx, "coverage audit did not run"));
    });
}

#[test]
fn a_proof_this_machine_cannot_produce_stops_the_campaign_and_asks_a_person_instead_of_reviving_forever()
 {
    case(async |fx| {
        fx.fresh("campaigns-unmeasurable.db");
        // No compile verifier at all.
        fx.start(resuming(&fx, Planner::new()));
        let id = to_the_final(&fx, "# GDD").await;
        complete_final_until(&fx, &id, || stopped_for_good(&fx, &id)).await;
        let stopped = fx.get(&id);
        assert_eq!(stopped.state, CampaignState::Failed);
        // No appointment: retrying cannot change a missing tool.
        assert_eq!(stopped.auto_revive_at, None);
        wait!(said(&fx, "This machine cannot produce the missing proof"));
        // The report landed, so a restart does not send it again.
        wait!(
            !fx.storage()
                .list_unreported_deliveries()
                .unwrap()
                .iter()
                .any(|c| c.id == id)
        );
        // A stop short of delivery is recoverable: its cancels are supersessions.
        for task in fx.tasks().cancelled() {
            assert_eq!(
                fx.tasks().cancel_reason(&task),
                Some(TaskCancelReason::Superseded)
            );
        }
    });
}

#[test]
fn at_the_final_sprint_the_record_is_the_proof_green_prose_with_no_record_does_not_deliver() {
    case(async |fx| {
        const PASSED: &str = "PlayMode verification passed: 76 of 76 tests passed (unfiltered — the whole PlayMode suite)";
        // No record at all, but the sprint reports a green unfiltered suite.
        *fx.run_record_on_settle.borrow_mut() = None;
        let id = to_the_final(&fx, "# GDD").await;
        complete(&fx, "task_3", PASSED);
        fx.wait_submitted(4).await;
        let unrecorded = |fx: &Fx| {
            let stored = fx.get(&id);
            assert!(stored.milestones[2].evidence.test_verdict.is_none());
            assert_ne!(stored.state, CampaignState::Done);
        };
        unrecorded(&fx);
        // A stale file present changes nothing.
        mkdirs(&fx.path(&["Recordings", "tests"]));
        let record = fx.path(&["Recordings", "tests", "playmode-last.json"]);
        write(
            &record,
            r#"{"total":76,"passed":76,"failed":0,"skipped":0,"unfiltered":true}"#,
        );
        set_mtime(&record, now() - 6.0 * HOUR);
        complete(&fx, "task_4", PASSED);
        let settling = fx.manager().settle_chains.borrow().get(&id).cloned();
        sleep(400.0).await;
        if let Some(settling) = settling {
            settling.await;
        }
        unrecorded(&fx);
    });
}

#[test]
fn a_delivery_cannot_claim_the_document_was_implemented_when_the_document_is_gone() {
    case(async |fx| {
        let id = to_the_final(&fx, "# GDD").await;
        // The document disappears before the final sprint settles.
        remove_tree(&fx.path(&["docs", "Game_GDD.md"]));
        let mut stored = fx.get(&id);
        stored.campaign.gdd_text = None;
        fx.save(&stored);

        rounds(&fx, &id, 8, |i| format!("shipping it (round {i})")).await;
        assert_ne!(fx.state(&id), CampaignState::Done);
        assert!(proofs_of(&fx, &id).contains("the GDD could not be read at delivery"));
    });
}

fn queued(fx: &Fx, id: &str) -> Vec<String> {
    let stored = fx.get(id);
    let gaps = stored.delivery.pending_coverage_gaps.clone();
    gaps.unwrap_or_default().iter().map(text).collect()
}

#[test]
fn a_queued_gdd_requirement_blocks_delivery_and_survives_the_final_proof_sprint() {
    case(async |fx| {
        fx.fresh("campaigns-queued-gaps.db");
        let gaps: Vec<String> = (1..=6)
            .map(|i| format!("Mechanic {i}: no milestone implemented it"))
            .collect();
        let named: Vec<&str> = gaps.iter().map(String::as_str).collect();
        fx.start(gated(&fx, Planner::new().audits_once(&named)));
        let id = to_the_final(&fx, "# GDD text").await;
        fx.settle("final report");
        fx.wait_submitted(4).await;
        assert_eq!(queued(&fx, &id).len(), 2);

        // Every gap sprint fails its attempts, which appends the final proof sprint.
        for _ in 0..30 {
            if fx.state(&id) != CampaignState::Executing {
                break;
            }
            let before = fx.submitted();
            fx.fail(&format!("task_{before}"), "gap sprint gave up");
            wait!(fx.submitted() > before || fx.state(&id) != CampaignState::Executing);
        }
        // The queue is drained: every named requirement has its own sprint.
        assert_eq!(queued(&fx, &id).len(), 0);
        let stored = fx.get(&id);
        let titles: Vec<String> = stored
            .milestones
            .iter()
            .filter(|m| m.spec.id.starts_with("mcov"))
            .map(|m| text(&m.spec.title))
            .collect();
        let titles = titles.join(" ");
        for i in 1..=6 {
            assert!(titles.contains(&format!("Mechanic {i}:")), "{titles}");
        }
    });
}

#[test]
fn a_still_queued_requirement_is_a_missing_delivery_proof() {
    case(async |fx| {
        fx.fresh("campaigns-queued-proof.db");
        fx.start(gated(&fx, Planner::new()));
        let id = fx.start_gdd("# GDD", Some("docs/Game_GDD.md"));
        fx.wait_submitted(1).await;
        fx.settle("sprint A done");
        fx.wait_submitted(2).await;
        // A requirement the audit named is waiting when the final sprint settles.
        let mut with_queue = fx.get(&id);
        with_queue.campaign.delivery.pending_coverage_gaps = Some(vec![
            encode_requirement(&RequirementIdentity {
                id: "req-001-fedcba987654".into(),
                lineage: "req-001-fedcba987654".into(),
                text: js("Save system: no milestone implemented it"),
                gdd_sha256: Some("b".repeat(64)),
                gdd_revision: Some(1.0),
                supersedes: None,
                evidence_carried: None,
                carried_at_revision: None,
                reopened: None,
            })
            .unwrap(),
        ]);
        fx.save(&with_queue);
        fx.settle("sprint B done");
        fx.wait_submitted(3).await;
        fx.settle("green, shipping");
        wait!(fx.submitted() > 3);

        assert_ne!(fx.state(&id), CampaignState::Done);
        let proofs = proofs_of(&fx, &id);
        assert!(proofs.contains("have no sprint yet"));
        assert!(proofs.contains("Save system: no milestone implemented it"));
        assert!(!proofs.contains("rid:"));
    });
}

#[test]
fn an_unreadable_requirement_queue_is_disclosed_never_delivered_over() {
    case(async |fx| {
        let fx_in = fx.clone();
        let id = run_to_spent_remediation(
            &fx,
            Box::new(|reqs| gaps(reqs, &[], &[])),
            // A half-written row, as a crash leaves it: the queue's JSON is truncated.
            move |id| {
                let path = join(&[&fx_in.dir.path(), "campaigns-partial-0.db"]);
                let handle = fx_in.db.open(&path).unwrap();
                let sql = format!(
                    r#"UPDATE campaigns SET pending_coverage_gaps = '["Save: absent"' WHERE id = '{id}'"#
                );
                fx_in
                    .db
                    .with(&handle, move |c| sb_sqlite::exec(c, &sql))
                    .unwrap();
            },
        )
        .await;
        wait!(fx.get(&id).milestones.iter().any(|m| {
            let proofs = m.evidence.delivery_proofs_missing.iter().flatten();
            proofs
                .map(text)
                .any(|p| p.contains("requirement queue could not be read"))
        }));
        assert_ne!(fx.state(&id), CampaignState::Done);
        leaves_settled(&fx, &id).await;
    });
}

/// Whatever settlement is in flight finishes before the case ends.
async fn leaves_settled(fx: &Fx, id: &str) {
    if fx.state(id) != CampaignState::Executing {
        leaves_executing(fx, id).await;
    }
}

const TWO_PLATFORMS: &str = "# GDD\n\nShips on Steam for Windows and later on iOS. Target 60 fps.";
const PLATFORMS: &str = "Ships on Steam for Windows and later on iOS.";

async fn measured_by(fx: &Fx, builder: Option<BuildPlayer>, gdd: &str) -> PlayerBuildEvidence {
    let mut options = fx.options(Planner::new());
    options.build_player = builder;
    let manager = fx.build(options);
    let mut row = campaign("c_platforms", "chat", &fx.root);
    row.gdd_text = Some(js(gdd));
    manager.measure_build(Some(&cell(row))).await.unwrap()
}

fn named(list: &Option<Vec<sb_js::JsString>>) -> Option<Vec<String>> {
    list.as_ref().map(|l| l.iter().map(text).collect())
}

fn describes_ios(build: &PlayerBuildEvidence) -> bool {
    text(&describe_build(build)).contains("ios")
}

#[test]
fn a_two_platform_gdd_builds_both_and_a_build_of_another_platform_proves_neither() {
    case(async |fx| {
        write(&fx.path(&["docs", "Game_GDD.md"]), TWO_PLATFORMS);
        let id = to_the_final(&fx, TWO_PLATFORMS).await;
        fx.settle("green, shipping");
        wait!(fx.get(&id).milestones[2].evidence.build_verdict.is_some());

        // Every named platform is built.
        let asked_of = |target: &str| {
            let asked = fx.build_targets_asked.borrow();
            asked.contains(&Some(target.to_owned()))
        };
        assert!(asked_of("windows"));
        assert!(asked_of("ios"));
        // The stub answers a macOS artifact whatever it is asked for, so neither
        // requested platform was built.
        let stored = fx.get(&id).milestones[2]
            .evidence
            .build_verdict
            .clone()
            .unwrap();
        let both_names = Some(vec!["windows".to_owned(), "ios".to_owned()]);
        assert_eq!(named(&stored.unbuilt_targets), both_names);
        assert_eq!(stored.ok, Some(false));
        assert!(describes_ios(&stored));
        let mut broken = stored.clone();
        broken.ok = Some(false);
        broken.reasons = Some(vec![js("compiler failed"), js("SDK missing")]);
        assert!(describes_ios(&broken));
        let mut unran = stored.clone();
        unran.ran = false;
        assert!(describes_ios(&unran));

        // A builder that throws keeps them too.
        let throwing: BuildPlayer =
            Rc::new(|_, _, _| Box::pin(async { Err(AppError::new("SDK missing")) }));
        let threw = measured_by(&fx, Some(throwing), PLATFORMS).await;
        assert!(!threw.ran);
        assert_eq!(
            threw.requested_target.as_ref().map(text).as_deref(),
            Some("windows")
        );
        assert_eq!(named(&threw.unbuilt_targets), both_names);

        // With no builder at all the requested platforms are still named.
        let none = measured_by(&fx, None, PLATFORMS).await;
        assert_eq!(
            none.requested_target.as_ref().map(text).as_deref(),
            Some("windows")
        );
        assert_eq!(named(&none.unbuilt_targets), Some(vec!["ios".to_owned()]));

        // A verdict persisted before the field existed still shows it.
        assert!(describes_ios(&PlayerBuildEvidence {
            ran: true,
            ok: Some(true),
            target: Some(js("windows")),
            artifact_path: Some(js("/p/Game.exe")),
            size_bytes: Some(1.0),
            reasons: Some(vec![js(
                "the GDD also asks for ios; this build is windows only"
            )]),
            ..PlayerBuildEvidence::default()
        }));

        // A builder that honours the ask leaves nothing unbuilt.
        let asked: Rc<RefCell<Vec<String>>> = Rc::default();
        let honest = || -> BuildPlayer {
            let asked = asked.clone();
            Rc::new(move |_, target, _| {
                let target = target.unwrap_or_else(|| "undefined".into());
                asked.borrow_mut().push(target.clone());
                let built = PlayerBuildEvidence {
                    ran: true,
                    ok: Some(true),
                    target: Some(js(&target)),
                    artifact_path: Some(js(&format!("/p/Game.{target}"))),
                    size_bytes: Some(1.0),
                    ..PlayerBuildEvidence::default()
                };
                Box::pin(async move { Ok(built) })
            })
        };
        let both = measured_by(&fx, Some(honest()), PLATFORMS).await;
        assert_eq!(*asked.borrow(), ["windows", "ios"]);
        // Three platforms are three builds.
        asked.borrow_mut().clear();
        let three = measured_by(
            &fx,
            Some(honest()),
            "Ships on Windows, on Android, and on iOS.",
        )
        .await;
        assert_eq!(*asked.borrow(), ["windows", "android", "ios"]);
        assert_eq!(three.unbuilt_targets, None);
        assert_eq!(both.unbuilt_targets, None);
        assert_eq!(both.ok, Some(true));
        // A platform nobody built is missing work.
        wait!(
            fx.get(&id).milestones[2]
                .evidence
                .delivery_proofs_missing
                .is_some()
        );
        assert!(proofs_of(&fx, &id).contains("no build of them exists"));
        assert_ne!(fx.state(&id), CampaignState::Done);
    });
}
