//! Lines 7385-8049: the order of the ladder's sprints, and the budgets of delivery.

use std::rc::Rc;

use sb_acceptance::campaign::model::{CampaignMilestone, CampaignState, MilestoneStatus};

use super::closure::leaves_executing;
use super::support::*;
use crate::campaign::campaign_manager::manager::CampaignManagerOptions;

async fn to_the_final(fx: &Fx, gdd: &str) -> String {
    let id = fx.start_gdd(gdd, Some("docs/Game_GDD.md"));
    fx.wait_submitted(1).await;
    fx.settle("sprint A done");
    fx.wait_submitted(2).await;
    fx.settle("sprint B done");
    fx.wait_submitted(3).await;
    id
}

/// A row as these cases write one.
struct Row(
    &'static str,
    &'static str,
    &'static str,
    MilestoneStatus,
    f64,
    Option<&'static str>,
    Option<&'static str>,
);

fn built(row: &Row) -> CampaignMilestone {
    let Row(id, title, prompt, status, attempts, task, gap) = row;
    let mut m = milestone(id, title, prompt, *status, *attempts);
    m.evidence.task_id = task.map(str::to_owned);
    m.spec.coverage_gap = gap.map(js);
    m
}

use MilestoneStatus::{Failed, Green, Pending, Running};

const PROOFS: &str = "Final delivery proofs";

/// The ladder is replaced: the first `kept` rows stay (green), these follow.
fn stage(
    fx: &Fx,
    id: &str,
    kept: usize,
    rows: &[Row],
    current: usize,
    queue: Option<Option<&[&str]>>,
) {
    let mut staged = fx.get(id);
    let mut all: Vec<CampaignMilestone> = staged.milestones[..kept].to_vec();
    for m in &mut all {
        m.status = Green;
    }
    all.extend(rows.iter().map(built));
    staged.campaign.milestones = all;
    staged.campaign.current_milestone = current as f64;
    staged.campaign.state = CampaignState::Executing;
    if let Some(queue) = queue {
        staged.campaign.delivery.pending_coverage_gaps =
            queue.map(|q| q.iter().map(|t| js(t)).collect());
    }
    fx.save(&staged);
}

/// The sprint in flight gives up and the next one is submitted.
async fn gives_up(fx: &Fx, task: &str) {
    let before = fx.submitted();
    fx.fail(task, "gap sprint gave up");
    wait!(fx.submitted() > before);
}

fn ids_of(fx: &Fx, id: &str) -> Vec<String> {
    let stored = fx.get(id);
    stored
        .milestones
        .iter()
        .map(|m| m.spec.id.clone())
        .collect()
}

fn current_of(fx: &Fx, id: &str) -> CampaignMilestone {
    let stored = fx.get(id);
    stored.milestones[stored.current_milestone as usize].clone()
}

fn gated(fx: &Fx, planner: Rc<Planner>) -> CampaignManagerOptions {
    let mut options = fx.gated_options(planner);
    options.implementation_revive_delay_ms = Some(10.0);
    options
}

fn gap_rows(fx: &Fx, id: &str) -> Vec<CampaignMilestone> {
    let stored = fx.get(id);
    let gaps = stored.milestones.iter();
    gaps.filter(|m| m.spec.id.starts_with("mcov"))
        .cloned()
        .collect()
}

fn gap_of(m: &CampaignMilestone) -> String {
    m.spec.coverage_gap.as_ref().map(text).unwrap_or_default()
}

fn queue_len(fx: &Fx, id: &str) -> usize {
    let stored = fx.get(id);
    let queue = stored.delivery.pending_coverage_gaps.clone();
    queue.unwrap_or_default().len()
}

fn titles_holding(rows: &[CampaignMilestone], part: &str) -> usize {
    rows.iter()
        .filter(|m| text(&m.spec.title).contains(part))
        .count()
}

#[test]
fn a_failed_gap_sprint_does_not_count_the_requirement_as_covered_and_identity_is_the_whole_text() {
    case(async |fx| {
        fx.fresh("campaigns-gap-identity.db");
        const LONG: &str =
            "The save system must preserve all unlocked levels and scores across sessions";
        const SHARES: &str =
            "The save system must preserve all unlocked levels and scores in the cloud too";
        let planner = Planner::new()
            .audits_once(&[LONG])
            .audits_once(&[LONG, SHARES]);
        fx.start(gated(&fx, planner));
        let id = to_the_final(&fx, "# GDD text").await;
        fx.settle("final report");
        fx.wait_submitted(4).await;

        let first = gap_rows(&fx, &id);
        assert_eq!(first.len(), 1);
        // The requirement is stored whole, not truncated into the title.
        assert_eq!(gap_of(&first[0]), LONG);

        let mut queued = fx.get(&id);
        queued.campaign.delivery.pending_coverage_gaps =
            Some(vec![js(SHARES), js(SHARES), js("Boss fight: absent")]);
        fx.save(&queued);
        for _ in 0..10 {
            if fx.state(&id) != CampaignState::Executing {
                break;
            }
            let before = fx.submitted();
            fx.fail(&format!("task_{before}"), "gap sprint gave up");
            wait!(fx.submitted() > before || fx.state(&id) != CampaignState::Executing);
            if queue_len(&fx, &id) == 0 {
                break;
            }
        }
        let rows = gap_rows(&fx, &id);
        let count = |wanted: &str| rows.iter().filter(|m| gap_of(m) == wanted).count();
        assert_eq!(count(SHARES), 1);
        assert_eq!(count(LONG), 1);
        assert_eq!(count("Boss fight: absent"), 1);
    });
}

#[test]
fn a_pending_final_proof_sprint_is_run_not_stepped_over() {
    case(async |fx| {
        let id = to_the_final(&fx, "# GDD").await;
        // A spent gap sprint, and a final proof sprint that has never run.
        stage(
            &fx,
            &id,
            2,
            &[
                Row(
                    "mcov1",
                    "Coverage completion 1.1 — Save",
                    "close the save gap",
                    Running,
                    2.0,
                    Some("task_3"),
                    Some("Save: absent"),
                ),
                Row("mfinal-4", PROOFS, "prove it", Pending, 0.0, None, None),
            ],
            2,
            None,
        );
        gives_up(&fx, "task_3").await;
        // It did not declare delivery from the structural check alone.
        assert_eq!(fx.state(&id), CampaignState::Executing);
        assert_eq!(current_of(&fx, &id).spec.id, "mfinal-4");
        assert!(fx.tasks().last_prompt().contains("prove it"));

        // With an older final already green, it is the unproven one that runs.
        stage(
            &fx,
            &id,
            1,
            &[
                Row("mfinal-2", PROOFS, "proved once", Green, 1.0, None, None),
                Row(
                    "mcov9",
                    "Coverage completion 9.1 — Audio",
                    "close the audio gap",
                    Running,
                    2.0,
                    Some("task_9"),
                    Some("Audio: absent"),
                ),
                Row(
                    "mfinal-9",
                    PROOFS,
                    "prove it again",
                    Pending,
                    0.0,
                    None,
                    None,
                ),
            ],
            2,
            Some(None),
        );
        gives_up(&fx, "task_9").await;
        assert!(fx.tasks().last_prompt().contains("prove it again"));
        assert!(!fx.tasks().last_prompt().contains("proved once"));
    });
}

#[test]
fn outstanding_sprints_come_before_the_final_proof_and_an_old_final_never_rewinds_the_ladder() {
    case(async |fx| {
        let id = to_the_final(&fx, "# GDD").await;
        // A pending sprint still sits ahead of the final.
        stage(
            &fx,
            &id,
            1,
            &[
                Row(
                    "mcov1",
                    "Coverage 1 — Save",
                    "close save",
                    Running,
                    2.0,
                    Some("task_s1"),
                    Some("Save: absent"),
                ),
                Row(
                    "mcov2",
                    "Coverage 2 — Audio",
                    "close audio",
                    Green,
                    1.0,
                    None,
                    Some("Audio: absent"),
                ),
                Row(
                    "mcov3",
                    "Coverage 3 — Weather",
                    "close weather",
                    Pending,
                    0.0,
                    None,
                    Some("Weather: absent"),
                ),
                Row("mfinal-1", PROOFS, "prove it", Pending, 0.0, None, None),
            ],
            1,
            Some(None),
        );
        gives_up(&fx, "task_s1").await;
        assert_eq!(current_of(&fx, &id).spec.id, "mcov3");
        assert!(fx.tasks().last_prompt().contains("close weather"));

        // With only finals left it is the last one, not an older failed one.
        stage(
            &fx,
            &id,
            1,
            &[
                Row("mfinal-old", PROOFS, "proved once", Failed, 0.0, None, None),
                Row(
                    "mcov9",
                    "Coverage 9 — spent",
                    "spent",
                    Running,
                    2.0,
                    Some("task_s9"),
                    Some("X: absent"),
                ),
                Row(
                    "mfinal-new",
                    PROOFS,
                    "prove it again",
                    Pending,
                    0.0,
                    None,
                    None,
                ),
            ],
            2,
            None,
        );
        gives_up(&fx, "task_s9").await;
        assert!(fx.tasks().last_prompt().contains("prove it again"));
    });
}

#[test]
fn an_exhausted_final_proof_is_not_a_delivery_and_the_final_runs_last() {
    case(async |fx| {
        let id = to_the_final(&fx, "# GDD").await;
        stage(
            &fx,
            &id,
            1,
            &[
                Row("mfinal-2", PROOFS, "prove it", Failed, 2.0, None, None),
                Row(
                    "mcov1",
                    "Coverage 1 — Save",
                    "close save",
                    Running,
                    2.0,
                    Some("task_x1"),
                    Some("Save: absent"),
                ),
            ],
            2,
            Some(None),
        );
        fx.fail("task_x1", "gap sprint gave up");
        leaves_executing(&fx, &id).await;
        assert_ne!(fx.state(&id), CampaignState::Done);
        let error = fx
            .get(&id)
            .last_error
            .as_ref()
            .map(text)
            .unwrap_or_default();
        assert!(error.contains("never passed the delivery gate"), "{error}");
    });
}

#[test]
fn a_final_proof_selected_for_a_rerun_is_moved_to_the_end_of_the_ladder() {
    case(async |fx| {
        let id = to_the_final(&fx, "# GDD").await;
        // The final sits before the exhausted gap.
        stage(
            &fx,
            &id,
            1,
            &[
                Row("mfinal-2", PROOFS, "prove it", Pending, 0.0, None, None),
                Row(
                    "mcov1",
                    "Coverage 1 — Save",
                    "close save",
                    Running,
                    2.0,
                    Some("task_x2"),
                    Some("Save: absent"),
                ),
            ],
            2,
            Some(None),
        );
        gives_up(&fx, "task_x2").await;
        let after = fx.get(&id);
        assert_eq!(after.milestones.last().unwrap().spec.id, "mfinal-2");
        assert_eq!(after.current_milestone, (after.milestones.len() - 1) as f64);
        assert!(fx.tasks().last_prompt().contains("prove it"));
    });
}

#[test]
fn work_scheduled_after_a_green_final_invalidates_its_proof_instead_of_riding_on_it() {
    case(async |fx| {
        let id = to_the_final(&fx, "# GDD").await;
        // A green final, a spent gap sprint, and a requirement still queued.
        stage(
            &fx,
            &id,
            1,
            &[
                Row("mfinal-2", PROOFS, "proved once", Green, 1.0, None, None),
                Row(
                    "mcov1",
                    "Coverage 1 — Save",
                    "close save",
                    Running,
                    2.0,
                    Some("task_g1"),
                    Some("Save: absent"),
                ),
            ],
            2,
            Some(Some(&["Weather: absent"])),
        );
        gives_up(&fx, "task_g1").await;
        let ids = ids_of(&fx, &id);
        let gap_at = ids
            .iter()
            .position(|i| i.starts_with("mcov") && i != "mcov1")
            .expect("a new sprint");
        let final_at = ids.iter().rposition(|i| i == "mfinal-2").unwrap();
        // The new sprint sits before the final proof…
        assert!(gap_at < final_at);
        let after = fx.get(&id);
        assert_eq!(after.current_milestone, gap_at as f64);
        // …and that final is no longer green.
        assert_ne!(after.milestones[final_at].status, Green);
        assert_eq!(after.state, CampaignState::Executing);
    });
}

#[test]
fn a_gap_sprint_that_ran_after_a_green_final_does_not_deliver_on_that_finals_proof() {
    case(async |fx| {
        let id = to_the_final(&fx, "# GDD").await;
        stage(
            &fx,
            &id,
            1,
            &[
                Row("mfinal-2", PROOFS, "prove it", Green, 1.0, None, None),
                Row(
                    "mcov1",
                    "Coverage 1 — Save",
                    "close save",
                    Running,
                    2.0,
                    Some("task_g2"),
                    Some("Save: absent"),
                ),
            ],
            2,
            Some(None),
        );
        gives_up(&fx, "task_g2").await;
        assert_eq!(fx.state(&id), CampaignState::Executing);
        assert_eq!(current_of(&fx, &id).spec.id, "mfinal-2");
        assert!(fx.tasks().last_prompt().contains("prove it"));
    });
}

/// Where the last gap sprint sits.
fn last_gap(ids: &[String]) -> usize {
    ids.iter().rposition(|i| i.starts_with("mcov")).unwrap()
}

#[test]
fn an_old_green_final_sprint_does_not_rewind_the_ladder_or_satisfy_the_proofs() {
    case(async |fx| {
        let id = to_the_final(&fx, "# GDD").await;
        let mut staged = fx.get(&id);
        let mut rows = vec![staged.milestones[0].clone()];
        rows[0].status = Green;
        rows.extend(
            [
                Row("mfinal-old", PROOFS, "proved once", Green, 1.0, None, None),
                Row(
                    "mcov1",
                    "Coverage completion 1.1 — Save",
                    "close the save gap",
                    Green,
                    1.0,
                    None,
                    Some("Save: absent"),
                ),
                Row(
                    "mcov2",
                    "Coverage completion 1.2 — Audio",
                    "close the audio gap",
                    Running,
                    2.0,
                    Some("task_3"),
                    Some("Audio: absent"),
                ),
                Row(
                    "mfinal-new",
                    PROOFS,
                    "prove it again",
                    Pending,
                    0.0,
                    None,
                    None,
                ),
            ]
            .iter()
            .map(built),
        );
        staged.campaign.milestones = rows;
        staged.campaign.current_milestone = 3.0;
        staged.campaign.delivery.pending_coverage_gaps = Some(vec![js("Weather: absent")]);
        fx.save(&staged);

        gives_up(&fx, "task_3").await;
        let ids = ids_of(&fx, &id);
        let at = |wanted: &str| ids.iter().position(|i| i == wanted).unwrap();
        // The queued gap went in before the sprint that still has to prove the game.
        assert!(at("mfinal-old") < ids.iter().position(|i| i.starts_with("mcov")).unwrap());
        assert!(last_gap(&ids) < at("mfinal-new"));
        assert!(!fx.tasks().last_prompt().contains("proved once"));
    });
}

#[test]
fn a_drained_gap_is_inserted_before_the_final_proof_sprint() {
    case(async |fx| {
        let id = to_the_final(&fx, "# GDD").await;
        stage(
            &fx,
            &id,
            2,
            &[
                Row(
                    "mcov1",
                    "Coverage completion 1.1 — Save",
                    "close the save gap",
                    Running,
                    2.0,
                    Some("task_3"),
                    Some("Save: absent"),
                ),
                Row("mfinal-4", PROOFS, "prove it", Pending, 0.0, None, None),
            ],
            2,
            Some(Some(&["Audio: absent"])),
        );
        fx.fail("task_3", "gap sprint gave up");
        wait!(queue_len(&fx, &id) == 0);
        let ids = ids_of(&fx, &id);
        let final_at = ids.iter().position(|i| i.starts_with("mfinal")).unwrap();
        assert!(final_at > 0);
        assert!(last_gap(&ids) < final_at);
        // The campaign is working the new sprint.
        let running = current_of(&fx, &id);
        assert_ne!(running.spec.id, "mcov1");
        assert_eq!(gap_of(&running), "Audio: absent");
        assert!(running.budgets.attempts <= 1.0);
        fx.wait_submitted(4).await;
    });
}

#[test]
fn a_repeated_audit_entry_gets_one_sprint() {
    case(async |fx| {
        fx.fresh("campaigns-dupe-gaps.db");
        let planner = Planner::new().audits_once(&[
            "Save: absent",
            "Save: absent",
            "Boss fight: absent",
            "Save: absent",
        ]);
        fx.start(gated(&fx, planner));
        let id = to_the_final(&fx, "# GDD text").await;
        fx.settle("final report");
        fx.wait_submitted(4).await;

        let rows = gap_rows(&fx, &id);
        assert_eq!(titles_holding(&rows, "Save: absent"), 1);
        assert_eq!(titles_holding(&rows, "Boss fight: absent"), 1);
        assert_eq!(queue_len(&fx, &id), 0);
    });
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

#[test]
fn with_no_player_runner_configured_the_game_is_not_delivered() {
    case(async |fx| {
        fx.fresh("campaigns-no-runner.db");
        let mut options = gated(&fx, Planner::new());
        options.delivery_resume_delay_ms = Some(20.0);
        // This deployment configured none.
        options.run_player = None;
        fx.start(options);
        let id = to_the_final(&fx, "# GDD").await;
        // Every bounce completes green, and none of them plays the game.
        for i in 0..12 {
            if fx.state(&id) != CampaignState::Executing {
                break;
            }
            let before = fx.submitted();
            fx.settle(&format!("green, shipping (round {i})"));
            wait!(fx.submitted() > before || fx.state(&id) != CampaignState::Executing);
        }
        assert_ne!(fx.state(&id), CampaignState::Done);
        assert!(proofs_of(&fx, &id).contains("no player runner is configured"));
    });
}

fn stopped_for_good(fx: &Fx, id: &str) -> bool {
    let stored = fx.get(id);
    stored.state == CampaignState::Failed && stored.auto_revive_at.is_none_or(|at| at == 0.0)
}

#[test]
fn delivery_rounds_that_keep_ending_with_the_same_proofs_missing_stop_and_progress_starts_the_budget_again()
 {
    case(async |fx| {
        // Every sprint completes without running the suite.
        *fx.run_record_on_settle.borrow_mut() = None;
        fx.fresh("campaigns-delivery-budget.db");
        let mut options = gated(&fx, Planner::new());
        options.delivery_resume_delay_ms = Some(20.0);
        fx.start(options);
        let id = to_the_final(&fx, "# GDD").await;

        for i in 0..30 {
            if stopped_for_good(&fx, &id) {
                break;
            }
            let before = fx.submitted();
            // The measurements move every round while the missing proof does not.
            let reason = if i % 2 == 0 {
                format!(
                    "session 1 never ended after {} actions (phases seen: Playing)",
                    60 + i
                )
            } else {
                format!(
                    "every frame is flat after {} actions (no motion at all)",
                    60 + i
                )
            };
            let moved = extra(&format!(
                r#"{{"reasons":["{reason}"],"record":{{"scene":"Entry","session":1,"autoStarted":false,"actions":{},"outcome":"None","reachedOutcome":false}},"frames":{{"count":{},"flat":0,"maxMotionShare":0.4}}}}"#,
                60 + i,
                100 + i
            ));
            let moved: Vec<(&str, sb_js::json::Value)> =
                moved.iter().map(|(k, v)| (k.as_str(), v.clone())).collect();
            fx.write_playthrough_verdict(false, &moved);
            fx.settle(&format!("shipping it (round {i})"));
            wait!(fx.submitted() > before || stopped_for_good(&fx, &id));
        }
        let stopped = fx.get(&id);
        assert_eq!(stopped.state, CampaignState::Failed);
        assert_eq!(stopped.auto_revive_at, None);
        let error = stopped.last_error.as_ref().map(text).unwrap_or_default();
        assert!(error.contains("NOT DELIVERED"));
        // Three rounds allowed, the fourth stops.
        assert_eq!(stopped.delivery.delivery_revives, Some(4.0));
        wait!(
            fx.last_message()
                .contains("ended with exactly the same proofs missing")
        );
        wait!(
            !fx.storage()
                .list_unreported_deliveries()
                .unwrap()
                .iter()
                .any(|c| c.id == id)
        );
        // Nowhere near a submission per completion.
        assert!(fx.submitted() < 20);
    });
}

#[test]
fn an_absent_and_a_stale_play_through_are_the_same_unmet_proof_and_the_budget_charges_for_both() {
    case(async |fx| {
        *fx.run_record_on_settle.borrow_mut() = None;
        fx.fresh("campaigns-stale-budget.db");
        let mut options = gated(&fx, Planner::new());
        options.delivery_resume_delay_ms = Some(20.0);
        options.run_player = None;
        fx.start(options);
        let id = to_the_final(&fx, "# GDD").await;

        let folder = fx.path(&["Recordings", "playthrough"]);
        let verdict = fx.playthrough_path();
        for i in 0..12 {
            if stopped_for_good(&fx, &id) {
                break;
            }
            let before = fx.submitted();
            // No record at all, then a record that predates the attempt.
            if i % 2 == 0 {
                remove_tree(&folder);
            } else {
                let then = iso(now() - 3.0 * HOUR);
                let stamped = sb_js::json::Value::from(js(&then));
                fx.write_playthrough_verdict(true, &[("measuredAt", stamped)]);
            }
            fx.settle(&format!("shipping it (round {i})"));
            // The settle handler touches the file's time; the stamp inside stays old.
            if i % 2 == 1 && exists(&verdict) {
                set_mtime(&verdict, now() - 3.0 * HOUR);
            }
            wait!(fx.submitted() > before || stopped_for_good(&fx, &id));
        }
        let stopped = fx.get(&id);
        assert_eq!(stopped.state, CampaignState::Failed);
        assert_eq!(stopped.auto_revive_at, None);
        assert_eq!(stopped.delivery.delivery_revives, Some(4.0));
    });
}
