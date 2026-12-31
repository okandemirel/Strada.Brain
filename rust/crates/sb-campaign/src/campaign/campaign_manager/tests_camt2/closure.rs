//! Lines 5150-5830: repairs, the requirements they leave open, and the closures a delivery
//! may rest on.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use sb_acceptance::campaign::campaign_storage::CampaignStorage;
use sb_acceptance::campaign::model::{CampaignMilestone, CampaignState, MilestoneStatus};
use sb_orchestrate::supervisor::required_evidence::{
    TraceCall, missing_required_evidence, required_tools_in_prompt,
};

use super::support::*;
use crate::campaign::campaign_manager::CampaignCell;
use crate::campaign::campaign_planner::CoverageGaps;

/// The store and campaign an audit acts on while it is in flight, once the case names them.
type Target = Rc<RefCell<Option<(Rc<CampaignStorage>, String)>>>;

const RUNS: &str = "all 42 tests pass, frames captured";

/// A captured frame of the running game.
fn capture_frame(fx: &Fx) {
    mkdirs(&fx.path(&["Recordings", "playthrough"]));
    let mut bytes = vec![0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a];
    bytes.extend(std::iter::repeat_n(7u8, 4096));
    std::fs::write(
        fx.path(&["Recordings", "playthrough", "frame_00099.png"]),
        bytes,
    )
    .unwrap();
}

/// The fixture's design, two sprints and the final report.
async fn to_the_audit(fx: &Fx, gdd: &str) -> String {
    let id = fx.start_gdd(gdd, Some("docs/Game_GDD.md"));
    fx.wait_submitted(1).await;
    fx.settle("sprint A done");
    fx.wait_submitted(2).await;
    fx.settle("sprint B done");
    fx.wait_submitted(3).await;
    id
}

/// Every sprint reports success until the campaign leaves `executing` or `rounds` pass.
async fn drain(fx: &Fx, id: &str, rounds: usize) {
    for _ in 0..rounds {
        if fx.state(id) != CampaignState::Executing {
            break;
        }
        let before = fx.submitted();
        fx.settle(RUNS);
        wait!(fx.submitted() > before || fx.state(id) != CampaignState::Executing);
    }
}

#[test]
fn a_green_repair_does_not_erase_the_requirement_it_did_not_implement() {
    case(async |fx| {
        fx.fresh("campaigns-green-repair-0.db");
        let planner = Planner::new()
            .audits(&["Save progress across restarts: no milestone implemented it"])
            .all_open();
        fx.start(fx.gated_options(planner));

        let id = fx.start_gdd("# GDD text", Some("docs/Game_GDD.md"));
        fx.wait_submitted(1).await;
        fx.settle("sprint A done");
        fx.wait_submitted(2).await;
        fx.settle("sprint B done");
        fx.wait_submitted(3).await;
        capture_frame(&fx);
        fx.settle("final report"); // the audit finds Save missing: a repair sprint

        // Every repair reports success without the feature.
        drain(&fx, &id, 10).await;
        assert_ne!(fx.state(&id), CampaignState::Done);
        assert!(
            fx.messages_text("\n")
                .contains("Save progress across restarts")
        );
    });
}

#[test]
fn a_queued_repair_that_went_green_without_its_requirement_is_still_asked_at_closure() {
    case(async |fx| {
        fx.fresh("campaigns-queued-green-0.db");
        const QUEUED: &str = "Leaderboard: no milestone implemented the score table";
        let planner = Planner::new()
            .audits_once(&[
                "Save progress across restarts: no milestone implemented it",
                "Settings menu: no milestone implemented it",
                "Pause overlay: no milestone implemented it",
                "Tutorial prompts: no milestone implemented it",
                QUEUED,
            ])
            // Everything else closes; the queued one is still not delivered.
            .resolves(|reqs| {
                let closed: Vec<String> = reqs.iter().filter(|r| *r != QUEUED).cloned().collect();
                let open: Vec<String> = reqs.iter().filter(|r| *r == QUEUED).cloned().collect();
                gaps(&closed, &open, &[])
            });
        fx.start(fx.gated_options(planner));

        let id = fx.start_gdd("# GDD text", Some("docs/Game_GDD.md"));
        fx.wait_submitted(1).await;
        fx.settle("sprint A done");
        fx.wait_submitted(2).await;
        fx.settle("sprint B done");
        fx.wait_submitted(3).await;
        capture_frame(&fx);
        fx.settle("final report"); // five gaps: four sprints, one queued

        drain(&fx, &id, 14).await;
        // The queued gap got its own sprint, with no audit mark.
        let stored = fx.get(&id);
        let drained = stored
            .milestones
            .iter()
            .find(|m| m.spec.coverage_gap.as_ref().map(text).as_deref() == Some(QUEUED))
            .expect("the queued gap was scheduled");
        assert_ne!(drained.spec.from_audit, Some(true));
        assert_ne!(stored.state, CampaignState::Done);
        assert!(fx.messages_text("\n").contains("Leaderboard"));
    });
}

#[test]
fn schedules_one_gap_sprint_per_audit_finding_art_first_and_moves_past_a_spent_one() {
    case(async |fx| {
        fx.fresh("campaigns-gap-sprints.db");
        let planner = Planner::new().audits_once(&[
            "Frost warning: the overnight alert is not covered",
            "Blossom sprites: the flowering stage has no sprite sheet",
            "Harvest ledger: the season's weight tally is not covered",
        ]);
        fx.start(fx.gated_options(planner));

        let id = to_the_audit(&fx, "# GDD text").await;
        fx.settle("final report");
        fx.wait_submitted(4).await;

        let stored = fx.get(&id);
        let ids: Vec<&str> = stored
            .milestones
            .iter()
            .map(|m| m.spec.id.as_str())
            .collect();
        assert_eq!(ids, ["m1", "m2", "m3", "mcov1", "mcov1-2", "mcov1-3"]);
        let first = &stored.milestones[3].spec;
        assert!(text(&first.title).contains("Blossom sprites"));
        assert!(text(&first.prompt).contains("- Blossom sprites"));
        assert!(!text(&first.prompt).contains("Frost warning"));

        // The art sprint spends both attempts: the campaign moves to the next gap.
        fx.fail("task_4", "no art was made");
        fx.wait_submitted(5).await;
        fx.fail("task_5", "no art was made");
        fx.wait_submitted(6).await;
        let after = fx.get(&id);
        assert_eq!(after.state, CampaignState::Executing);
        assert_eq!(after.milestones[3].status, MilestoneStatus::Failed);
        assert_eq!(after.current_milestone, 4.0);
        assert!(fx.tasks().prompt_at(5).contains("Frost warning"));
        assert!(fx.last_message().contains("Moving on to"));
    });
}

type Resolve = Box<dyn Fn(&[String]) -> CoverageGaps>;

fn all_open_answer() -> Resolve {
    Box::new(|reqs| gaps(&[], reqs, &[]))
}

fn all_closed(reqs: &[String]) -> CoverageGaps {
    gaps(reqs, &[], &[])
}

/// `runToSpentRemediation`: the repair sprint for "Frost night" spends both attempts and the
/// final proof sprint reports green.
pub(super) async fn run_to_spent_remediation(
    fx: &Fx,
    resolve: Resolve,
    before_final_settle: impl FnOnce(&str),
) -> String {
    fx.fresh("campaigns-partial-0.db");
    let planner = Planner::new()
        .audits(&["Frost night: no milestone implemented it"])
        .resolves(move |reqs| resolve(reqs));
    fx.start(fx.gated_options(planner));

    let id = to_the_audit(fx, "# GDD text").await;
    fx.settle("final report"); // the audit finds the gap: mcov1 appended
    fx.wait_submitted(4).await;

    // The remediation sprint burns both its attempts without landing green.
    fx.fail("task_4", "the frost scene will not compile");
    fx.wait_submitted(5).await;
    fx.fail("task_5", "the frost scene will not compile");

    // A final proof sprint is the ladder's last milestone now.
    fx.wait_submitted(6).await;
    assert_eq!(fx.state(&id), CampaignState::Executing);
    let prompt = fx.tasks().prompt_at(5);
    assert!(prompt.contains("FINAL DELIVERY PROOFS"));
    assert!(prompt.contains("Frost night"));
    let last = fx.get(&id).milestones.last().unwrap().spec.id.clone();
    assert!(last.starts_with("mfinal-"), "{last}");
    capture_frame(fx);
    before_final_settle(&id);
    fx.settle("final proofs green");
    id
}

#[test]
fn asks_its_final_proof_sprint_only_for_proofs_a_leased_run_can_produce() {
    case(async |fx| {
        run_to_spent_remediation(&fx, all_open_answer(), |_| {}).await;
        let prompt = js(&fx.tasks().prompt_at(5));
        // All headless: none of them goes through the Editor.
        let mut required = required_tools_in_prompt(&prompt);
        required.sort();
        assert_eq!(
            required,
            [
                "unity_build_player",
                "unity_playmode_verify",
                "unity_playthrough",
                "unity_run_player",
                "unity_verify_change"
            ]
        );
        let missing = |suite: &str| -> Vec<String> {
            let suite = js(suite);
            let sessions = js(r#"{"sessions":"all"}"#);
            let empty = js("{}");
            let ran = |tool_name, args| TraceCall {
                tool_name,
                success: true,
                args: Some(args),
            };
            let trace = [
                ran("unity_verify_change", &empty),
                ran("unity_playmode_verify", &suite),
                ran("unity_playthrough", &sessions),
                ran("unity_build_player", &empty),
                ran("unity_run_player", &empty),
            ];
            let found = missing_required_evidence(&prompt, &trace);
            found.into_iter().map(|s| s.tool).collect()
        };
        assert_eq!(missing("{}"), Vec::<String>::new());
        // A narrowed suite is still not the whole one.
        assert_eq!(
            missing(r#"{"testFilter":"Smoke"}"#),
            ["unity_playmode_verify"]
        );
    });
}

#[test]
fn a_spent_coverage_remediation_sprint_does_not_deliver_by_itself() {
    case(async |fx| {
        let id = run_to_spent_remediation(&fx, all_open_answer(), |_| {}).await;
        leaves_executing(&fx, &id).await;
        assert_eq!(fx.state(&id), CampaignState::Failed);
        let stopped = fx.get(&id);
        // Everything the ladder did prove is still green and still reported.
        let green = stopped
            .milestones
            .iter()
            .filter(|m| m.status == MilestoneStatus::Green)
            .count();
        assert_eq!(green, 4);
        let n = stopped.milestones.len();
        assert_eq!(stopped.milestones[n - 1].status, MilestoneStatus::Green);
        assert_eq!(stopped.milestones[n - 2].status, MilestoneStatus::Failed);
        assert!(last_error(&fx, &id).contains("Frost night"));
        let kinds = stopped.milestones[n - 1]
            .evidence
            .delivery_failure_kinds
            .clone();
        assert!(kinds.unwrap().contains(&"unclosedGaps".to_owned()));

        wait!(fx.last_message().contains("NOT DELIVERED"));
        let report = fx.last_message();
        assert!(report.contains("Sprint A — Foundations"));
        assert!(report.contains("Frost night: no milestone implemented it"));
        assert!(!report.contains("Campaign stopped"));
        // No reviewer wired here: the report says so.
        assert!(report.contains("Independent review"));
        assert!(report.contains("UNAVAILABLE"));
        // The structure block is measured on the tree delivered, which has no Assets/.
        assert!(report.contains("NOT measured: no Assets/ directory"));
    });
}

fn last_error(fx: &Fx, id: &str) -> String {
    fx.get(id).last_error.as_ref().map(text).unwrap_or_default()
}

#[test]
fn and_delivers_when_the_evidence_audit_finds_the_unclosed_requirement_delivered_after_all() {
    case(async |fx| {
        let id = run_to_spent_remediation(&fx, Box::new(all_closed), |_| {}).await;
        leaves_executing(&fx, &id).await;
        assert_eq!(fx.state(&id), CampaignState::Done);
        let delivered = fx.get(&id);
        let n = delivered.milestones.len();
        let repair = &delivered.milestones[n - 2].evidence;
        assert_eq!(repair.coverage_closed, Some(true));
        // With the revision it was read on beside it: empty, without git.
        assert!(repair.coverage_closed_revision.is_some());
        let report = fx.last_message();
        assert!(report.contains("Campaign delivery"));
        assert!(report.contains("requirement found delivered by the evidence audit"));
        // The report does not also call that requirement undelivered.
        assert!(report.contains("the evidence audit then found its requirement delivered"));
        assert!(!report.contains("are NOT delivered: Frost night"));
    });
}

fn is_repair_of_frost(m: &CampaignMilestone) -> bool {
    let gap = m.spec.coverage_gap.as_ref().map(text);
    gap.is_some_and(|g| g.contains("Frost night"))
}

#[test]
fn a_stored_closure_from_another_revision_is_judged_again() {
    case(async |fx| {
        let asked: Rc<RefCell<Vec<Vec<String>>>> = Rc::default();
        let into = asked.clone();
        let id = run_to_spent_remediation(
            &fx,
            Box::new(move |reqs| {
                into.borrow_mut().push(reqs.to_vec());
                gaps(&[], reqs, &[])
            }),
            // A closure recorded on a revision this delivery is not.
            |id| {
                let mut live = fx.get(id);
                let repair = live
                    .campaign
                    .milestones
                    .iter_mut()
                    .find(|m| is_repair_of_frost(m))
                    .unwrap();
                repair.evidence.coverage_closed = Some(true);
                repair.evidence.coverage_closed_revision = Some("0".repeat(40));
                fx.save(&live);
            },
        )
        .await;

        wait!(!asked.borrow().is_empty());
        assert!(asked.borrow()[0][0].contains("Frost night"));
        leaves_executing(&fx, &id).await;
        wait!(fx.last_message().contains("NOT DELIVERED"));
        let after = fx.get(&id);
        assert_ne!(after.state, CampaignState::Done);
        assert!(last_error(&fx, &id).contains("Frost night"));
        // The closure the audit has just withdrawn is gone.
        let repair = after
            .milestones
            .iter()
            .find(|m| is_repair_of_frost(m))
            .unwrap();
        assert_eq!(repair.evidence.coverage_closed, None);
        assert_eq!(repair.evidence.coverage_closed_revision, None);
        assert!(
            !fx.last_message()
                .contains("found delivered by the evidence audit")
        );
    });
}

/// A repair row as the cases write it.
fn row(
    id: &str,
    title: &str,
    gap: Option<&str>,
    prompt: &str,
    status: MilestoneStatus,
    task: Option<&str>,
) -> CampaignMilestone {
    let mut m = milestone(id, title, prompt, status, 2.0);
    m.spec.coverage_gap = gap.map(js);
    m.evidence.task_id = task.map(str::to_owned);
    m
}

/// The first sprint green, these repairs, a green final proof, `current` in flight.
fn restore(fx: &Fx, id: &str, repairs: Vec<CampaignMilestone>, current: usize) {
    let mut restored = fx.get(id);
    let mut first = restored.milestones[0].clone();
    first.status = MilestoneStatus::Green;
    first.evidence.task_id = None;
    let mut rows = vec![first];
    rows.extend(repairs);
    rows.push(milestone(
        "mfinal1",
        "Final delivery proofs",
        "Prove it.",
        MilestoneStatus::Green,
        1.0,
    ));
    restored.campaign.milestones = rows;
    restored.campaign.current_milestone = current as f64;
    restored.campaign.state = CampaignState::Executing;
    fx.save(&restored);
}

const BOSS_PROMPT: &str = "Implement the boss.\n- Boss: absent\n";

fn boss_row(
    id: &str,
    round: &str,
    status: MilestoneStatus,
    task: Option<&str>,
) -> CampaignMilestone {
    let title = format!("Coverage completion {round} — Boss");
    row(id, &title, Some("Boss: absent"), BOSS_PROMPT, status, task)
}

/// The settlement is over: the state has left `executing` and the settlement that stored it
/// has finished. The port's git probes yield where the original's block, so a state stored on
/// the way is visible before the settlement's last write.
pub(super) async fn leaves_executing(fx: &Fx, id: &str) {
    wait!(fx.state(id) != CampaignState::Executing);
    let settling = fx.manager().settle_chains.borrow().get(id).cloned();
    if let Some(settling) = settling {
        settling.await;
    }
}

#[test]
fn the_partial_delivery_path_answers_for_the_requirements_nobody_closed() {
    case(async |fx| {
        let id = fx.start_gdd("# GDD", Some("docs/Game_GDD.md"));
        fx.wait_submitted(1).await;
        restore(
            &fx,
            &id,
            vec![boss_row(
                "mcov1",
                "1.1",
                MilestoneStatus::Running,
                Some("task_1"),
            )],
            1,
        );
        fx.fail("task_1", "the boss scene will not compile");
        leaves_executing(&fx, &id).await;
        wait!(fx.last_message().contains("NOT DELIVERED"));
        assert_eq!(fx.state(&id), CampaignState::Failed);
        assert!(last_error(&fx, &id).contains("Boss: absent"));
    });
}

fn closed_rows(fx: &Fx, id: &str) -> usize {
    fx.get(id)
        .milestones
        .iter()
        .filter(|m| m.evidence.coverage_closed == Some(true))
        .count()
}

#[test]
fn two_failed_repairs_for_one_requirement_are_asked_about_once() {
    case(async |fx| {
        let asked: Rc<RefCell<Vec<Vec<String>>>> = Rc::default();
        let id = fx.start_gdd("# GDD", Some("docs/Game_GDD.md"));
        fx.wait_submitted(1).await;
        restore(
            &fx,
            &id,
            vec![
                boss_row("mcov1", "1.1", MilestoneStatus::Failed, None),
                boss_row("mcov2", "2.1", MilestoneStatus::Running, Some("task_1")),
            ],
            2,
        );
        let into = asked.clone();
        fx.planner.set_resolve(move |reqs| {
            into.borrow_mut().push(reqs.to_vec());
            gaps(&[], reqs, &[])
        });
        fx.fail("task_1", "the boss scene will not compile");
        leaves_executing(&fx, &id).await;
        // One question for one requirement, however many sprints tried it.
        assert_eq!(*asked.borrow(), [["Boss: absent"]]);
        assert_eq!(fx.state(&id), CampaignState::Failed);
        assert_eq!(closed_rows(&fx, &id), 0);
    });
}

/// `onACleanCheckout`: a campaign on a real clean checkout, so a recorded closure can hold
/// for the revision it names.
async fn on_a_clean_checkout(
    fx: &Fx,
    rows: Vec<CampaignMilestone>,
    resolve: impl Fn(&[String]) -> CoverageGaps + 'static,
    asked: Rc<RefCell<Vec<Vec<String>>>>,
) -> (String, String, String) {
    let repo = join(&[&fx.dir.path(), "campaign-clean-repo"]);
    mkdirs(&join(&[&repo, "docs"]));
    write(
        &join(&[&repo, "docs", "Game_GDD.md"]),
        "# GDD\n\nThe game ships a boss.",
    );
    let head = commit_all(&repo, "the tree the closure was read on");

    fx.fresh("campaigns-clean-1.db");
    let planner = Planner::new().resolves(move |reqs| {
        asked.borrow_mut().push(reqs.to_vec());
        resolve(reqs)
    });
    let mut options = fx.timed_options(planner);
    options.project_root = repo.clone();
    options.run_playmode_suite = Some(fx.suite_runner());
    options.verify_compile = Some(fx.compiler());
    fx.start(options);
    let id = fx.start_gdd("# GDD\n\nThe game ships a boss.", Some("docs/Game_GDD.md"));
    fx.wait_submitted(1).await;
    restore(fx, &id, rows, 1);
    (id, head, repo)
}

#[test]
fn a_sibling_rows_stale_closure_is_withdrawn_with_its_requirement() {
    case(async |fx| {
        let asked: Rc<RefCell<Vec<Vec<String>>>> = Rc::default();
        let running = row(
            "mcov1",
            "c",
            Some("Boss: absent"),
            "p",
            MilestoneStatus::Running,
            Some("task_1"),
        );
        let mut cached = row(
            "mcov2",
            "c",
            Some("Boss: absent"),
            "p",
            MilestoneStatus::Failed,
            None,
        );
        cached.evidence.coverage_closed = Some(true);
        let (id, head, _) = on_a_clean_checkout(
            &fx,
            vec![running, cached],
            |reqs| gaps(&[], reqs, &[]),
            asked.clone(),
        )
        .await;
        // The cached row's closure names this revision, so it would hold.
        let mut seeded = fx.get(&id);
        seeded.campaign.milestones[2]
            .evidence
            .coverage_closed_revision = Some(head);
        fx.save(&seeded);

        fx.fail("task_1", "the boss scene will not compile");
        leaves_executing(&fx, &id).await;
        assert_eq!(*asked.borrow(), [["Boss: absent"]]);
        assert_eq!(closed_rows(&fx, &id), 0);
        assert_ne!(fx.state(&id), CampaignState::Done);
        assert!(
            !fx.messages_text("\n")
                .contains("found delivered by the evidence audit")
        );
    });
}

fn closed_of(fx: &Fx, id: &str, row: &str) -> Option<bool> {
    let stored = fx.get(id);
    let found = stored.milestones.iter().find(|m| m.spec.id == row).unwrap();
    found.evidence.coverage_closed
}

#[test]
fn a_tree_edited_during_the_audit_closes_nothing() {
    case(async |fx| {
        let asked: Rc<RefCell<Vec<Vec<String>>>> = Rc::default();
        let edit_in: Rc<RefCell<Option<String>>> = Rc::default();
        let editing = edit_in.clone();
        let running = row(
            "mcov1",
            "c",
            Some("Boss: absent"),
            "p",
            MilestoneStatus::Running,
            Some("task_1"),
        );
        let (id, _, repo) = on_a_clean_checkout(
            &fx,
            vec![running],
            move |reqs| {
                if let Some(repo) = editing.borrow().as_ref() {
                    mkdirs(&join(&[repo, "Assets"]));
                    write(
                        &join(&[repo, "Assets", "Boss.cs"]),
                        "// the boss, uncommitted",
                    );
                }
                all_closed(reqs)
            },
            asked.clone(),
        )
        .await;
        *edit_in.borrow_mut() = Some(repo);

        fx.fail("task_1", "the boss scene will not compile");
        leaves_executing(&fx, &id).await;
        assert_eq!(asked.borrow().len(), 1);
        // The tree the audit judged is not the tree in front of us.
        assert_eq!(closed_of(&fx, &id, "mcov1"), None);
        assert_ne!(fx.state(&id), CampaignState::Done);
        assert!(last_error(&fx, &id).contains("Boss: absent"));
    });
}

#[test]
fn a_requirement_that_differs_only_in_case_is_its_own_requirement() {
    case(async |fx| {
        let asked: Rc<RefCell<Vec<Vec<String>>>> = Rc::default();
        let rows = vec![
            row(
                "mcov1",
                "c",
                Some("Boss: absent"),
                "p",
                MilestoneStatus::Running,
                Some("task_1"),
            ),
            row(
                "mcov2",
                "c",
                Some("boss: ABSENT"),
                "p",
                MilestoneStatus::Failed,
                None,
            ),
            // A requirement that survives only as a truncated title.
            row(
                "mcov3",
                "Coverage completion 1.1 — Boss",
                None,
                "no bullet here",
                MilestoneStatus::Failed,
                None,
            ),
        ];
        let (id, _, _) = on_a_clean_checkout(
            &fx,
            rows,
            |reqs| {
                let closed: Vec<String> = reqs
                    .iter()
                    .filter(|r| *r != "boss: ABSENT")
                    .cloned()
                    .collect();
                let open: Vec<String> = reqs
                    .iter()
                    .filter(|r| *r == "boss: ABSENT")
                    .cloned()
                    .collect();
                gaps(&closed, &open, &[])
            },
            asked.clone(),
        )
        .await;

        fx.fail("task_1", "the boss scene will not compile");
        leaves_executing(&fx, &id).await;
        let mut first = asked.borrow()[0].clone();
        first.sort();
        assert_eq!(first, ["Boss", "Boss: absent", "boss: ABSENT"]);
        // Only the row whose own text the audit closed is closed.
        assert_eq!(closed_of(&fx, &id, "mcov1"), Some(true));
        assert_eq!(closed_of(&fx, &id, "mcov2"), None);
        assert_eq!(closed_of(&fx, &id, "mcov3"), None);
        let error = last_error(&fx, &id);
        assert!(error.contains("Boss"));
        assert_ne!(fx.state(&id), CampaignState::Done);
        assert!(error.contains("boss: ABSENT"));
    });
}

#[test]
fn an_obsolete_writer_submits_no_work_either() {
    case(async |fx| {
        let id = fx.start_gdd("# GDD", Some("docs/Game_GDD.md"));
        fx.wait_submitted(1).await;
        let stale = CampaignCell::new(fx.get(&id));

        // A person revives: a new generation on the stored row.
        let mut revived = fx.get(&id);
        revived.campaign.stop_generation = Some(revived.stop_generation.unwrap_or(0.0) + 1.0);
        fx.save(&revived);

        let before = fx.submitted();
        fx.manager().submit_current_milestone(&stale, None).unwrap();
        assert_eq!(fx.submitted(), before);

        // The current generation still submits.
        let current = CampaignCell::new(fx.get(&id));
        fx.manager()
            .submit_current_milestone(&current, None)
            .unwrap();
        assert_eq!(fx.submitted(), before + 1);
    });
}

/// What a person's revival does to the stored row while something is in flight.
fn revive_by_hand(storage: &CampaignStorage, id: &str) {
    let mut live = storage.get(id).unwrap().unwrap();
    live.campaign.stop_generation = Some(live.stop_generation.unwrap_or(0.0) + 1.0);
    live.campaign.stop_requested_at = None;
    live.campaign.state = CampaignState::Planning;
    live.campaign.last_error = Some(js("revived by a person"));
    storage.save(&live).unwrap();
}

fn request_stop(storage: &CampaignStorage, id: &str) {
    let mut live = storage.get(id).unwrap().unwrap();
    live.campaign.stop_requested_at = Some(now());
    storage.save(&live).unwrap();
}

#[test]
fn a_save_from_an_earlier_generation_is_refused() {
    case(async |fx| {
        let revived = Rc::new(Cell::new(false));
        let target: Target = Rc::default();
        let (during, marked) = (target.clone(), revived.clone());
        let arm = target.clone();
        run_to_spent_remediation(
            &fx,
            // The revival happens while the audit is in flight.
            Box::new(move |reqs| {
                if let Some((storage, id)) = during.borrow().as_ref() {
                    revive_by_hand(storage, id);
                    marked.set(true);
                }
                all_closed(reqs)
            }),
            |id| *arm.borrow_mut() = Some((fx.storage(), id.to_owned())),
        )
        .await;
        let id = arm.borrow().as_ref().unwrap().1.clone();

        // The settlement's own writes are dropped: the revived row stands.
        let submitted_at_revival = fx.submitted();
        wait!(revived.get());
        sleep(500.0).await;
        let after = fx.get(&id);
        assert_eq!(after.stop_generation, Some(1.0));
        assert_eq!(after.state, CampaignState::Planning);
        assert_eq!(last_error(&fx, &id), "revived by a person");
        assert_ne!(after.delivery.delivery_reported, Some(true));
        // It announces nothing and submits no work.
        assert!(!fx.messages_text("\n").contains("game build complete"));
        assert_eq!(fx.submitted(), submitted_at_revival);
    });
}

#[test]
fn a_stop_recorded_during_the_coverage_audit_is_not_lost_on_either_terminal_path() {
    case(async |fx| {
        let target: Target = Rc::default();
        let (during, arm) = (target.clone(), target.clone());
        let id = run_to_spent_remediation(
            &fx,
            // Everything is closed, so nothing but the stop can block delivery.
            Box::new(move |reqs| {
                if let Some((storage, id)) = during.borrow().as_ref() {
                    request_stop(storage, id);
                }
                all_closed(reqs)
            }),
            |id| *arm.borrow_mut() = Some((fx.storage(), id.to_owned())),
        )
        .await;
        leaves_executing(&fx, &id).await;
        let after = fx.get(&id);
        assert!(after.stop_requested_at.is_some());
        assert_ne!(after.state, CampaignState::Done);
        assert!(last_error(&fx, &id).contains("stopped"));

        // The partial-delivery path.
        fx.fresh("campaigns-stop-partial.db");
        let target: Target = Rc::default();
        let during = target.clone();
        let planner = Planner::new().resolves(move |reqs| {
            if let Some((storage, id)) = during.borrow().as_ref() {
                request_stop(storage, id);
            }
            all_closed(reqs)
        });
        let mut options = fx.timed_options(planner);
        options.run_playmode_suite = Some(fx.suite_runner());
        options.verify_compile = Some(fx.compiler());
        fx.start(options);
        let partial = fx.start_gdd("# GDD", Some("docs/Game_GDD.md"));
        *target.borrow_mut() = Some((fx.storage(), partial.clone()));
        fx.wait_submitted(1).await;
        restore(
            &fx,
            &partial,
            vec![boss_row(
                "mcov1",
                "1.1",
                MilestoneStatus::Running,
                Some("task_1"),
            )],
            1,
        );
        fx.fail("task_1", "the boss scene will not compile");
        leaves_executing(&fx, &partial).await;
        let after = fx.get(&partial);
        assert!(after.stop_requested_at.is_some());
        assert_ne!(after.state, CampaignState::Done);
        assert!(last_error(&fx, &partial).contains("stopped"));
    });
}
