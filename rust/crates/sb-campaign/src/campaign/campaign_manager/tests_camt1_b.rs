//! `campaign-manager.test.ts`, the first suite: the case at line 529 and lines 570-1499
//! (`W9-CAMT1`).

#![allow(clippy::unwrap_used, clippy::doc_markdown)]

use std::cell::Cell;
use std::rc::Rc;

use sb_acceptance::campaign::campaign_storage::StoredCampaign;
use sb_acceptance::campaign::model::CampaignState;
use sb_acceptance::campaign::types::{PlayerBuildEvidence, PlaythroughEvidence};
use sb_contracts::tasks::test_verdict::TaskTestVerdict;
use sb_contracts::tasks::types::{TaskCancelReason, TaskStatus};
use sb_js::JsString;

use super::planning::CampaignPlanning;
use super::tasks::CampaignTasks;
use super::tests_camt1_support::{FakePlanner, H, case, js, json, wait_for};

const REVIVE: &str = "kampanya devam";

async fn resume_active(h: &H) {
    h.manager.resume_active().await.unwrap();
}

async fn revive(h: &H) -> bool {
    h.manager
        .try_handle_revive("cli-local", &js(REVIVE), None, None)
        .await
        .unwrap()
}

fn prompt_of(stored: &StoredCampaign, at: usize) -> String {
    stored.milestones[at].spec.prompt.to_string_lossy()
}

fn task_of(stored: &StoredCampaign, at: usize) -> Option<String> {
    stored.milestones[at].evidence.task_id.clone()
}

/// `storage.get`, change, `storage.save`.
fn change(h: &H, id: &str, edit: impl FnOnce(&mut StoredCampaign)) {
    let mut stored = h.stored(id);
    edit(&mut stored);
    h.save(&stored);
}

/// The campaign as delivered, its report sent.
fn delivered(stored: &mut StoredCampaign) {
    stored.state = CampaignState::Done;
    stored.delivery.delivery_reported = Some(true);
}

/// A started campaign whose first sprint is submitted; its id.
async fn started(h: &H, gdd: &str) -> String {
    let id = h.id(&h.start_gdd(gdd));
    h.submitted(1).await;
    id
}

/// nudges a blocked sprint with the autonomous mandate instead of waiting on a person
#[test]
fn nudges_a_blocked_sprint_with_the_autonomous_mandate_instead_of_waiting_on_a_person() {
    case(async |h| {
        h.start_gdd("# GDD");
        h.submitted(1).await;

        h.tasks
            .emit("task:blocked", "task_1", Some("blocked:ask_user"));
        h.submitted(2).await;
        assert!(h.tasks.prompt(1).contains("do not ask the user"));
    });
}

/// re-drafts when a 'completed' draft never wrote the GDD file
#[test]
fn re_drafts_when_a_completed_draft_never_wrote_the_gdd_file() {
    case(async |h| {
        std::fs::remove_file(h.path("docs/Game_GDD.md")).unwrap();
        let campaign = h.start_idea("a puzzle game");
        assert_eq!(campaign.with(|c| c.state), CampaignState::DraftingGdd);

        h.tasks.emit(
            "task:completed",
            "task_1",
            Some("I described the GDD in chat"),
        );
        h.submitted(2).await;
        assert!(h.tasks.prompt(1).contains("never wrote the GDD file"));
    });
}

/// resumeActive resubmits the in-flight milestone when the task died with the process
#[test]
fn resume_active_resubmits_the_in_flight_milestone_when_the_task_died_with_the_process() {
    case(async |h| {
        let id = started(h, "# GDD").await;
        // A crash: the task is terminally failed but its event never arrived.
        h.tasks.mark_terminal("task_1", TaskStatus::Failed);

        resume_active(h).await;
        h.submitted(2).await;
        assert_eq!(h.stored(&id).state, CampaignState::Executing);
    });
}

/// adopts the executor's own retry instead of resubmitting and burning an attempt
#[test]
fn adopts_the_executors_own_retry_instead_of_resubmitting_and_burning_an_attempt() {
    case(async |h| {
        let id = started(h, "# GDD").await;

        // Keep-alive parks task_1 as blocked and mints task_2 as its retry.
        let retry_id = h.tasks.add_retry("task_1", TaskStatus::Executing);
        h.tasks.emit(
            "task:blocked",
            "task_1",
            Some("Transient failure — provider cooldown. Auto-retry 1/10 in ~30s."),
        );

        // After the grace window the campaign adopts the retry: no resubmission.
        wait_for("the retry adopted", || {
            task_of(&h.stored(&id), 0).as_deref() == Some(retry_id.as_str())
        })
        .await;
        assert_eq!(h.tasks.submitted(), 1);
        assert_eq!(h.stored(&id).milestones[0].budgets.attempts, 1.0); // untouched

        // The adopted retry completing walks the ladder normally.
        h.tasks
            .emit("task:completed", &retry_id, Some("sprint A done via retry"));
        h.submitted(2).await;
    });
}

/// resumes a paused (startup-recovered) GDD draft instead of wedging forever
#[test]
fn resumes_a_paused_startup_recovered_gdd_draft_instead_of_wedging_forever() {
    case(async |h| {
        // Drafts are replayed from their checkpoint; sprints are resubmitted.
        let id = started(h, "# GDD").await;
        change(h, &id, |stored| {
            stored.state = CampaignState::DraftingGdd;
            stored.draft_task_id = Some("task_1".into());
        });
        h.tasks.mark_terminal("task_1", TaskStatus::Paused);

        resume_active(h).await;
        assert!(h.tasks.resumed("task_1"));
        wait_for("a new draft task", || {
            h.stored(&id).draft_task_id.as_deref() != Some("task_1")
        })
        .await;
    });
}

/// a paused SPRINT is resubmitted with the milestone's current prompt, not replayed from a stale root
#[test]
fn a_paused_sprint_is_resubmitted_with_the_milestones_current_prompt_not_replayed_from_a_stale_root()
 {
    case(async |h| {
        // Measured 2026-09-08 04:18: the replay quoted a many-sprints-old root prompt.
        let id = started(h, "# GDD").await;
        change(h, &id, |stored| {
            stored.state = CampaignState::Executing;
            stored.milestones[0].evidence.task_id = Some("task_1".into());
            stored.milestones[0].budgets.attempts = 1.0;
        });
        h.tasks.mark_terminal("task_1", TaskStatus::Paused);

        resume_active(h).await;
        assert!(!h.tasks.resumed("task_1"));
        assert!(h.tasks.cancelled("task_1"));
        h.submitted(2).await;
        let fresh = h.stored(&id);
        assert_eq!(fresh.milestones[0].budgets.attempts, 1.0);
        assert_ne!(task_of(&fresh, 0).as_deref(), Some("task_1"));
    });
}

/// revival cancels the old lineage's live tip before resubmitting
#[test]
fn revival_cancels_the_old_lineages_live_tip_before_resubmitting() {
    case(async |h| {
        // 2026-09-02 19:23: two runs of the same prompt against the same repo.
        let id = started(h, "# GDD").await;
        change(h, &id, |stored| {
            stored.state = CampaignState::Failed;
            stored.milestones[0].budgets.attempts = 2.0;
        });
        h.tasks.mark_terminal("task_1", TaskStatus::Blocked);

        assert!(revive(h).await);
        assert!(h.tasks.cancelled("task_1"));
        // A supersession: the resubmitted attempt is task_1's child, and the keep-alive
        // must not read the cancel as a stop order (measured 2026-09-08 15:19).
        assert_eq!(
            h.tasks.cancel_reason("task_1"),
            Some(TaskCancelReason::Superseded)
        );
        h.submitted(2).await;
    });
}

/// a retirement the campaign can come back from is a supersession, not a stop order (Codex 2026-09-11 F#6)
#[test]
fn a_retirement_the_campaign_can_come_back_from_is_a_supersession_not_a_stop_order() {
    case(async |h| {
        let id = started(h, "# GDD").await;
        h.fail_until_stopped(&id, "compile error CS0246").await;
        assert_eq!(h.stored(&id).state, CampaignState::Failed);
        for task in h.tasks.all_cancelled() {
            assert_eq!(
                h.tasks.cancel_reason(&task),
                Some(TaskCancelReason::Superseded)
            );
        }
    });
}

/// a third time-box overrun charges an attempt instead of running unbounded
#[test]
fn a_third_time_box_overrun_charges_an_attempt_instead_of_running_unbounded() {
    case(async |h| {
        // Measured 2026-09-01: after escalation 2/2 the box switched off.
        let id = started(h, "# GDD").await;
        change(h, &id, |stored| {
            stored.milestones[0].budgets.time_box_escalations = Some(2.0);
            stored.milestones[0].evidence.started_at_ms =
                Some(sb_rt::date_now() - 7.0 * 60.0 * 60_000.0); // past a 6h box
        });

        // A blocked settle drives reconcile → escalateIfPastTimeBox.
        h.tasks.emit(
            "task:blocked",
            "task_1",
            Some("Transient failure — provider hiccup"),
        );
        h.submitted(2).await;

        let after = h.stored(&id);
        assert_eq!(after.state, CampaignState::Executing);
        assert_eq!(after.milestones[0].budgets.attempts, 2.0); // charged
        assert!(h.tasks.prompt(1).contains("TIME BOX EXHAUSTED"));
    });
}

/// `waitFor(...).catch(() => undefined)`: the state within 15 s, or go on without it.
async fn wait_or_go_on(mut ok: impl FnMut() -> bool) {
    let deadline = sb_rt::date_now() + 15_000.0;
    while !ok() && sb_rt::date_now() < deadline {
        sb_rt::sleep(50.0).await;
    }
}

/// a time box that outlives the attempt budget still gets the bounded recovery (Codex 2026-09-11 H#6)
#[test]
fn a_time_box_that_outlives_the_attempt_budget_still_gets_the_bounded_recovery() {
    case(async |h| {
        let id = started(h, "# GDD").await;
        let overrun = |h: &H| {
            change(h, &id, |stored| {
                stored.milestones[0].budgets.time_box_escalations = Some(2.0);
                stored.milestones[0].budgets.attempts = 2.0; // budget already spent
                stored.milestones[0].evidence.started_at_ms =
                    Some(sb_rt::date_now() - 7.0 * 60.0 * 60_000.0);
            });
        };
        let block_the_last = |h: &H| {
            h.tasks.emit(
                "task:blocked",
                &format!("task_{}", h.tasks.submitted()),
                Some("Transient failure — provider hiccup"),
            );
        };
        overrun(h);
        block_the_last(h);
        wait_for("the changed approach", || {
            h.ctl.told("Retrying with a changed approach")
        })
        .await;
        let revived = h.stored(&id);
        assert_eq!(revived.delivery.implementation_revives, Some(1.0));
        assert!(prompt_of(&revived, 0).contains("Do NOT repeat that approach"));
        // The ten-millisecond appointment has already fired here, so the proof it was armed
        // is the resubmission it produced.
        wait_for("the resubmission", || h.tasks.submitted() > 1).await;
        // A fresh box for the new approach.
        assert_eq!(
            revived.milestones[0]
                .budgets
                .time_box_escalations
                .unwrap_or(0.0),
            0.0
        );

        // …and it still ends: the budget is the same bounded one.
        for i in 0..6 {
            let stored = h.stored(&id);
            if stored.state == CampaignState::Failed && stored.auto_revive_at.is_none() {
                break;
            }
            wait_or_go_on(|| h.tasks.submitted() > i + 1).await;
            overrun(h);
            block_the_last(h);
            sb_rt::sleep(120.0).await;
        }
        assert!(h.stored(&id).delivery.implementation_revives.unwrap() <= 2.0);
    });
}

/// cancels the abandoned lineage on EVERY resubmit, not only on revive
#[test]
fn cancels_the_abandoned_lineage_on_every_resubmit_not_only_on_revive() {
    case(async |h| {
        // Measured live 2026-09-03: a resubmit forgot the old lineage, whose keep-alive
        // resurrected it four times after delivery.
        started(h, "# GDD").await;
        // The sprint blocks; the keep-alive mints a retry, so the lineage tip is no longer
        // the task the milestone points at.
        let retry_id = h.tasks.add_retry("task_1", TaskStatus::Blocked);
        h.tasks
            .set_updated_at("task_1", sb_rt::date_now() - 30.0 * 60_000.0);
        h.tasks
            .set_updated_at(&retry_id, sb_rt::date_now() - 30.0 * 60_000.0);
        h.tasks
            .emit("task:failed", "task_1", Some("the sprint failed outright"));
        h.submitted(2).await;

        assert!(h.tasks.cancelled(&retry_id));
    });
}

/// an EXECUTOR cancellation of an exhausted milestone still self-revives (Codex 2026-09-11 L#5)
#[test]
fn an_executor_cancellation_of_an_exhausted_milestone_still_self_revives() {
    case(async |h| {
        let id = started(h, "# GDD").await;

        // The attempts are spent and the task is cancelled with NO reason: the executor's
        // own retirement, not a person's stop.
        let mut staged = h.stored(&id);
        let task_id = task_of(&staged, 0).unwrap();
        staged.milestones[0].budgets.attempts = 2.0;
        h.save(&staged);
        let before = h.tasks.submitted();
        CampaignTasks::cancel(&*h.tasks, &task_id, None).unwrap();
        h.tasks.emit("task:cancelled", &task_id, None);

        wait_for("a revival armed or a resubmission", || {
            h.stored(&id).auto_revive_at.is_some() || h.tasks.submitted() > before
        })
        .await;
        let after = h.stored(&id);
        let last_error = after.last_error.as_ref().map(JsString::to_string_lossy);
        assert!(!last_error.unwrap_or_default().contains("was cancelled"));
    });
}

fn set_prompt(stored: &mut StoredCampaign, at: usize, prompt: &str) {
    stored.milestones[at].spec.prompt = js(prompt);
}

fn forget_owned_tasks(stored: &mut StoredCampaign) {
    for milestone in &mut stored.milestones {
        milestone.evidence.task_ids = None;
    }
}

/// a milestone that has not run yet is not 'legacy', and a shared preamble is not ownership (Codex 2026-09-12 P#11)
#[test]
fn a_milestone_that_has_not_run_yet_is_not_legacy_and_a_shared_preamble_is_not_ownership() {
    case(async |h| {
        let id = started(h, "# GDD").await;
        let mut stored = h.stored(&id);
        // Real sprint prompts run past 120 characters, and two sprints of one campaign open
        // the same way.
        let preamble = "You are continuing the campaign for the game described in the design document docs/Game_GDD.md. Work only inside the project root and ";
        set_prompt(
            &mut stored,
            0,
            &format!("{preamble}build the foundations, verify compile."),
        );
        set_prompt(
            &mut stored,
            1,
            &format!("{preamble}build the orchards, PlayMode green."),
        );
        assert!(preamble.encode_utf16().count() >= 120);

        // Shares the first 120 characters of a PRE-UPGRADE milestone's prompt, then diverges.
        let opening: String = prompt_of(&stored, 0).chars().take(120).collect();
        let shares_preamble = h.tasks.submit_as_case(
            "cli-local",
            &format!("{opening}AND SOMETHING ELSE ENTIRELY"),
        );
        h.tasks.mark_terminal(&shares_preamble, TaskStatus::Blocked);
        // Carries the WHOLE prompt of a milestone that has never been submitted.
        let matches_unsubmitted = h.tasks.submit_as_case(
            "cli-local",
            &format!("{}\n\nAND SOMETHING ELSE ENTIRELY", prompt_of(&stored, 1)),
        );
        h.tasks
            .mark_terminal(&matches_unsubmitted, TaskStatus::Blocked);

        stored.milestones[0].evidence.task_ids = None; // ran under the old code
        stored.milestones[1].evidence.task_id = None; // never submitted
        stored.milestones[1].evidence.task_ids = None;
        delivered(&mut stored);
        h.save(&stored);

        resume_active(h).await;

        assert!(!h.tasks.cancelled(&shares_preamble));
        assert!(!h.tasks.cancelled(&matches_unsubmitted));
    });
}

/// a task that QUOTES a legacy milestone's prompt is not that milestone (Codex 2026-09-12 Q#4)
#[test]
fn a_task_that_quotes_a_legacy_milestones_prompt_is_not_that_milestone() {
    case(async |h| {
        let id = started(h, "# GDD").await;
        let mut stored = h.stored(&id);
        // A question ABOUT the sprint's instructions carries the whole prompt.
        let quoting = h.tasks.submit_as_case(
            "cli-local",
            &format!(
                "Please explain this earlier instruction, do not execute it:\n\n{}",
                prompt_of(&stored, 0)
            ),
        );
        h.tasks.mark_terminal(&quoting, TaskStatus::Blocked);
        // …while the milestone's OWN pre-upgrade task opens with it.
        let its_own = h.tasks.submit_as_case(
            "cli-local",
            &format!("{}\n\nContinue.", prompt_of(&stored, 0)),
        );
        h.tasks.mark_terminal(&its_own, TaskStatus::Blocked);

        forget_owned_tasks(&mut stored);
        stored.milestones[0].evidence.task_id = Some("task_gone".into());
        delivered(&mut stored);
        h.save(&stored);

        resume_active(h).await;

        assert!(!h.tasks.cancelled(&quoting));
        assert!(h.tasks.cancelled(&its_own));
    });
}

/// a campaign persisted BEFORE ownership existed still retires its orphans (Codex 2026-09-11 O#11)
#[test]
fn a_campaign_persisted_before_ownership_existed_still_retires_its_orphans() {
    case(async |h| {
        let id = started(h, "# GDD").await;
        let mut stored = h.stored(&id);
        // An orphan carrying the milestone's prompt, and no ownership ledger.
        let orphan_id = h.tasks.submit_as_case("cli-local", &prompt_of(&stored, 0));
        h.tasks.mark_terminal(&orphan_id, TaskStatus::Blocked);
        forget_owned_tasks(&mut stored);
        stored.milestones[0].evidence.task_id = Some("task_gone".into());
        delivered(&mut stored);
        h.save(&stored);

        resume_active(h).await;

        assert!(h.tasks.cancelled(&orphan_id));
    });
}

/// does NOT retire another mission that merely shares an opening (Codex 2026-09-11 L#4)
#[test]
fn does_not_retire_another_mission_that_merely_shares_an_opening() {
    case(async |h| {
        let id = started(h, "# GDD").await;
        let mut stored = h.stored(&id);
        let stranger = h.tasks.submit_as_case(
            "cli-local",
            &format!("{}\n\nAND SOMETHING ELSE ENTIRELY", prompt_of(&stored, 0)),
        );
        h.tasks.mark_terminal(&stranger, TaskStatus::Blocked);
        delivered(&mut stored);
        h.save(&stored);

        resume_active(h).await;

        assert!(!h.tasks.cancelled(&stranger));
        assert_eq!(h.tasks.cancel_reason(&stranger), None);
    });
}

/// cancels an ABANDONED mission the campaign no longer points at (Codex 2026-09-11 L#4)
#[test]
fn cancels_an_abandoned_mission_the_campaign_no_longer_points_at() {
    case(async |h| {
        // Measured live 2026-09-03: two orphan roots kept reviving after delivery.
        let id = started(h, "# GDD").await;
        let mut stored = h.stored(&id);
        // The campaign's OWN first task, abandoned when the milestone was re-pointed.
        let orphan_id = task_of(&stored, 0).unwrap();
        assert!(
            stored.milestones[0]
                .evidence
                .task_ids
                .as_ref()
                .unwrap()
                .contains(&orphan_id)
        );
        h.tasks.mark_terminal(&orphan_id, TaskStatus::Blocked);
        stored.milestones[0].evidence.task_id = Some("task_gone".into());
        delivered(&mut stored);
        h.save(&stored);

        resume_active(h).await;

        assert!(h.tasks.cancelled(&orphan_id));
    });
}

/// retires the lineage ROOT so future children inherit the cancel
#[test]
fn retires_the_lineage_root_so_future_children_inherit_the_cancel() {
    case(async |h| {
        // Measured live 2026-09-03 11:04: cancelling only the live end retires nothing.
        let id = started(h, "# GDD").await;
        let mut stored = h.stored(&id);
        let root_id = task_of(&stored, 0).unwrap();
        let child_id = h.tasks.add_retry(&root_id, TaskStatus::Blocked);
        h.tasks.mark_terminal(&root_id, TaskStatus::Blocked);
        stored.milestones[0].evidence.task_id = Some("task_gone".into());
        delivered(&mut stored);
        h.save(&stored);

        resume_active(h).await;

        assert!(h.tasks.cancelled(&child_id));
        assert!(h.tasks.cancelled(&root_id));
    });
}

/// cancels a delivered campaign's stragglers at boot, not only on delivery
#[test]
fn cancels_a_delivered_campaigns_stragglers_at_boot_not_only_on_delivery() {
    case(async |h| {
        // Measured live 2026-09-03: minutes after delivery the keep-alive revived a blocked
        // pre-delivery task against a game that had already shipped.
        let id = started(h, "# GDD").await;
        change(h, &id, delivered);
        // The old lineage is alive again (a keep-alive retry under a new id).
        let retry_id = h.tasks.add_retry("task_1", TaskStatus::Executing);

        resume_active(h).await;

        assert!(h.tasks.cancelled(&retry_id));
    });
}

const BUILD_SETTINGS_ONE_GAME_SCENE: &str =
    "EditorBuildSettings:\n  m_Scenes:\n  - enabled: 1\n    path: Assets/Scenes/Game.unity";

/// A project whose one shipped scene renders nothing while a prefab does.
fn write_empty_scene_project(h: &H) {
    h.write_project("Assets/Scenes/Game.unity", "GameObject:\n  m_Name: Root");
    h.write_project(
        "Assets/Prefabs/Seed.prefab",
        "MeshRenderer:\n  m_Materials: []",
    );
    h.write_project(
        "ProjectSettings/EditorBuildSettings.asset",
        BUILD_SETTINGS_ONE_GAME_SCENE,
    );
}

/// The two earlier sprints done and the final one submitted.
async fn reach_final_sprint(h: &H, gdd: &str) -> String {
    let id = started(h, gdd).await;
    h.settle("sprint A done");
    h.submitted(2).await;
    h.settle("sprint B done");
    h.submitted(3).await;
    id
}

fn last_milestone(stored: &StoredCampaign) -> usize {
    stored.milestones.len() - 1
}

/// The stored campaign stopped with the final sprint's budget spent, then revived.
async fn revive_the_final_sprint(h: &H, mut stored: StoredCampaign) -> String {
    let final_index = last_milestone(&stored);
    stored.state = CampaignState::Failed;
    stored.milestones[final_index].budgets.attempts = 2.0;
    h.save(&stored);
    h.tasks.mark_terminal("task_3", TaskStatus::Blocked);

    assert!(revive(h).await);
    h.submitted(4).await;
    h.tasks.prompt(3)
}

/// names the structural problem while the test gate is still bouncing
#[test]
fn names_the_structural_problem_while_the_test_gate_is_still_bouncing() {
    case(async |h| {
        *h.ctl.run_record.borrow_mut() = None; // this sprint leaves no NUnit record
        // Measured live 2026-09-04 04:05: bounced for a missing verdict, the sprint never
        // learned its scenes render nothing.
        write_empty_scene_project(h);

        reach_final_sprint(h, "# GDD").await;

        // Final sprint completes with NO test verdict → the test gate bounces.
        h.tasks
            .emit("task:completed", "task_3", Some("shipping it"));
        h.submitted(4).await;

        let prompt = h.tasks.prompt(3);
        assert!(prompt.contains("DELIVERY VERIFICATION REQUIRED"));
        // The structural verdict lives in ONE place, the <<MEASURED NOW>> block, never as a
        // second sentence inside the gate.
        assert!(!prompt.contains("ALREADY MEASURED"));
        assert!(prompt.contains("<<MEASURED NOW"));
        assert_eq!(
            prompt.find("<<MEASURED NOW"),
            prompt.rfind("<<MEASURED NOW")
        );
    });
}

/// a legacy 'ALSO, ALREADY MEASURED' paragraph is removed when the final sprint is resubmitted
#[test]
fn a_legacy_also_already_measured_paragraph_is_removed_when_the_final_sprint_is_resubmitted() {
    case(async |h| {
        h.write_project("Assets/Scenes/Game.unity", "GameObject:\n  m_Name: Root");
        h.write_project(
            "ProjectSettings/EditorBuildSettings.asset",
            BUILD_SETTINGS_ONE_GAME_SCENE,
        );
        let id = reach_final_sprint(h, "# GDD").await;

        // A gate block written before 2026-09-08 left this paragraph in the persisted prompt.
        let mut stored = h.stored(&id);
        let final_index = last_milestone(&stored);
        let prompt = format!(
            "{}\n\nALSO, ALREADY MEASURED: The shipped scenes render NOTHING: bind them in the scene.\nDeterministic path: unity_bind_sprite.",
            prompt_of(&stored, final_index)
        );
        set_prompt(&mut stored, final_index, &prompt);

        let prompt = revive_the_final_sprint(h, stored).await;
        assert!(!prompt.contains("ALREADY MEASURED"));
        assert!(!prompt.contains("render NOTHING: bind them"));
        assert!(!prompt.contains("Deterministic path: unity_bind_sprite."));
        assert!(prompt.contains("<<MEASURED NOW"));
    });
}

/// `prompt.replace(/\n\nBUILD HYGIENE \(final sprint\):[\s\S]*$/, with)` on the final sprint.
fn replace_hygiene_block(stored: &mut StoredCampaign, with: &str) {
    let final_index = last_milestone(stored);
    let mut prompt = prompt_of(stored, final_index);
    if let Some(at) = prompt.find("\n\nBUILD HYGIENE (final sprint):") {
        prompt.truncate(at);
        prompt.push_str(with);
    }
    set_prompt(stored, final_index, &prompt);
}

/// the planner's BUILD HYGIENE bullet mid-list is replaced too, not kept beside nothing (Codex review 2026-09-08)
#[test]
fn the_planners_build_hygiene_bullet_mid_list_is_replaced_too_not_kept_beside_nothing() {
    case(async |h| {
        let id = reach_final_sprint(h, "# GDD").await;
        let mut stored = h.stored(&id);
        replace_hygiene_block(
            &mut stored,
            "\n\nDeliverables:\n- Wire the HUD.\n- BUILD HYGIENE: old wording — scenes must be deleted or disabled.\n- Ship it.",
        );

        let prompt = revive_the_final_sprint(h, stored).await;
        assert!(!prompt.contains("old wording"));
        assert!(prompt.contains("- Wire the HUD.\n- Ship it."));
        assert!(prompt.contains(
            "BUILD HYGIENE (final sprint): when you are done, the FIRST enabled scene in Build Settings"
        ));
        assert_eq!(prompt.find("BUILD HYGIENE"), prompt.rfind("BUILD HYGIENE"));
    });
}

/// a bounce's stale DELIVERY REFUSED paragraph is dropped when the measurement is refreshed (Codex review 2026-09-08)
#[test]
fn a_bounces_stale_delivery_refused_paragraph_is_dropped_when_the_measurement_is_refreshed() {
    case(async |h| {
        let id = reach_final_sprint(h, "# GDD").await;
        let mut stored = h.stored(&id);
        let final_index = last_milestone(&stored);
        let prompt = format!(
            "{}\n\nDELIVERY REFUSED — THE GAME IS NOT BUILT AS THE GDD SPECIFIES: OLD: the scenes render NOTHING\nFix the game, not the report: place the project's own prefabs in the scenes the build ships.\nDO NOT AUDIT: counting what exists is not the task — binding it into the shipped scenes is.",
            prompt_of(&stored, final_index)
        );
        set_prompt(&mut stored, final_index, &prompt);

        let prompt = revive_the_final_sprint(h, stored).await;
        assert!(!prompt.contains("OLD: the scenes render NOTHING"));
        // Either the gate passes now (paragraph gone) or it names the CURRENT refusal.
        let marker = "DELIVERY REFUSED — THE GAME IS NOT BUILT AS THE GDD SPECIFIES:";
        if prompt.contains(marker) {
            let measured = prompt
                .split("REFUSED: ")
                .skip(1)
                .map(|rest| rest.split('\n').next().unwrap_or(""))
                .find(|line| !line.is_empty());
            assert!(measured.is_some());
            assert!(prompt.contains(&format!("{marker} {}", measured.unwrap())));
        }
    });
}

/// an older BUILD HYGIENE paragraph in the persisted prompt is replaced by the current wording
#[test]
fn an_older_build_hygiene_paragraph_in_the_persisted_prompt_is_replaced_by_the_current_wording() {
    case(async |h| {
        let id = reach_final_sprint(h, "# GDD").await;
        let mut stored = h.stored(&id);
        // The planner's own heading form carried the old wording too.
        replace_hygiene_block(
            &mut stored,
            "\n\nBUILD HYGIENE: old wording — must be deleted or disabled in Build Settings.",
        );

        let prompt = revive_the_final_sprint(h, stored).await;
        assert!(!prompt.contains("old wording"));
        assert!(prompt.contains("must be DISABLED in Build Settings"));
        assert_eq!(prompt.find("BUILD HYGIENE"), prompt.rfind("BUILD HYGIENE"));
    });
}

/// a hygiene line the planner wrote in ITS OWN CASE is replaced too (Codex 2026-09-12 U#F9)
#[test]
fn a_hygiene_line_the_planner_wrote_in_its_own_case_is_replaced_too() {
    case(async |h| {
        // Both strips matched only the shouted form.
        let id = reach_final_sprint(h, "# GDD").await;
        let mut stored = h.stored(&id);
        replace_hygiene_block(
            &mut stored,
            "\n\nDeliverables:\n- Wire the HUD.\n- Build hygiene: leave EXACTLY ONE entry scene enabled in Build Settings.\n- Ship it.",
        );

        let prompt = revive_the_final_sprint(h, stored).await;
        assert!(
            !prompt
                .to_ascii_lowercase()
                .contains("exactly one entry scene")
        );
        assert!(prompt.contains("every scene enabled after it must be one the game itself loads"));
        // The rest of the deliverables list is untouched.
        assert!(prompt.contains("Wire the HUD"));
        assert!(prompt.contains("Ship it"));
    });
}

const PLAYMODE_GREEN: &str =
    "PlayMode verification passed: 83 of 83 tests passed (unfiltered — the whole PlayMode suite)";
const SUITE_GREEN: &str = "83 of 83 tests passed (unfiltered — the whole PlayMode suite)";
const BUILT_AT: &str = "/tmp/Builds/StandaloneOSX/Game.app";

fn verdict(detail: &str, unfiltered: bool) -> TaskTestVerdict {
    TaskTestVerdict {
        tests_green: Some(true),
        detail: js(detail),
        unfiltered: Some(unfiltered),
        failed_tests: None,
        failed_tests_omitted: None,
        asset_sourcing_blind: None,
        run_integrity: None,
    }
}

/// The task completes with a green verdict.
fn complete_green(h: &H, task: &str, said: &str) {
    h.tasks
        .set_verification(task, verdict(PLAYMODE_GREEN, true));
    h.tasks.emit("task:completed", task, Some(said));
}

/// `state === "done"`, then the delivery message: `done` is persisted before the report is sent.
async fn delivery(h: &H, id: &str) {
    h.state(id, CampaignState::Done).await;
    wait_for("the delivery message", || h.ctl.told("Campaign delivery")).await;
}

fn final_findings(stored: &StoredCampaign) -> Option<String> {
    stored.milestones[2]
        .evidence
        .structure_findings
        .as_ref()
        .map(|lines| {
            lines
                .iter()
                .map(JsString::to_string_lossy)
                .collect::<Vec<_>>()
                .join("\n")
        })
}

/// refuses delivery on a FILTERED green — the whole suite must be seen
#[test]
fn refuses_delivery_on_a_filtered_green_the_whole_suite_must_be_seen() {
    case(async |h| {
        *h.ctl.run_record.borrow_mut() = None; // this sprint leaves no NUnit record
        // Audited 2026-09-03: the filtered runs were green while the one unfiltered run
        // reported several failures.
        let id = reach_final_sprint(h, "# GDD").await;

        h.tasks.set_verification(
            "task_3",
            verdict(
                "PlayMode verification passed: 2 of 2 tests passed (filter: SeasonOutcomeTests)",
                false,
            ),
        );
        h.tasks
            .emit("task:completed", "task_3", Some("green, shipping"));
        h.submitted(4).await;

        assert_eq!(h.stored(&id).state, CampaignState::Executing);
        assert!(h.tasks.prompt(3).contains("FILTERED"));
        assert!(!h.ctl.told("Campaign delivery"));
    });
}

/// names the tests that were RED on the way in the delivery report
#[test]
fn names_the_tests_that_were_red_on_the_way_in_the_delivery_report() {
    case(async |h| {
        // Audited 2026-09-03: a failed-test count reached the report without the name.
        let id = reach_final_sprint(h, "# GDD").await;

        h.tasks.set_verification(
            "task_3",
            TaskTestVerdict {
                failed_tests: Some(vec![
                    "Kiln.Pottery.PlayModeTests.FiringTests.SlowCooling_KeepsGlazeIntact".into(),
                ]),
                failed_tests_omitted: Some(3.0),
                ..verdict(SUITE_GREEN, true)
            },
        );
        h.tasks
            .emit("task:completed", "task_3", Some("green, shipping"));
        delivery(h, &id).await;

        let report = h
            .ctl
            .messages
            .borrow()
            .iter()
            .map(|(_, text)| text.clone())
            .find(|text| text.contains("Campaign delivery"))
            .unwrap();
        assert!(report.contains("SlowCooling_KeepsGlazeIntact"));
        assert!(report.contains("+3 more"));
        // A DELIVERED campaign is not recoverable: whatever it retired was hard cancelled.
        for task in h.tasks.all_cancelled() {
            assert_eq!(h.tasks.cancel_reason(&task), None);
        }
    });
}

/// bounces the final sprint for a missing play-through even when the suite is green (measured 2026-09-10)
#[test]
fn bounces_the_final_sprint_for_a_missing_play_through_even_when_the_suite_is_green() {
    case(async |h| {
        std::fs::remove_dir_all(h.path("Recordings")).unwrap();
        let id = reach_final_sprint(h, "# GDD").await;
        assert!(h.tasks.prompt(2).contains(
            "PLAY-THROUGH (final sprint): the game must register ONE Strada.Core.Play.IPlaythroughDriver"
        ));
        assert!(h.tasks.prompt(2).contains("run unity_build_player"));

        complete_green(h, "task_3", "green, shipping");
        h.submitted(4).await;

        let prompt = h.tasks.prompt(3);
        assert!(prompt.contains(
            "the suite is green and the project compiles, but the game was not shown to be PLAYABLE"
        ));
        assert!(prompt.contains(
            "PLAY-THROUGH REQUIRED: no play-through of the game as it now stands was observed"
        ));
        assert!(!prompt.contains("no test run was observed"));
        assert_ne!(h.stored(&id).state, CampaignState::Done);
        assert_eq!(
            h.stored(&id).milestones[2].evidence.playthrough_verdict,
            Some(PlaythroughEvidence {
                found: false,
                ..PlaythroughEvidence::default()
            })
        );

        // A failed verdict bounces too, and the bounce repeats its reasons.
        h.ctl.write_playthrough_verdict(false, &json("{}"));
        complete_green(h, "task_4", "green, shipping");
        h.submitted(5).await;
        assert!(h.tasks.prompt(4).contains(
            "PLAY-THROUGH REQUIRED: the last play-through FAILED: session 1 never ended"
        ));
    });
}

/// holds the GDD's own numbers against the play-through timing: a blown boot budget bounces, a met one is reported (2026-09-10)
#[test]
fn holds_the_gdds_own_numbers_against_the_play_through_timing() {
    case(async |h| {
        let gdd = "# GDD\n\nThe game must load in under 1 second. Target 60 fps.";
        h.ctl.write_playthrough_verdict(
            true,
            &json(
                r#"{"perf":{"medium":"editor-playmode-batch","bootSeconds":2.4,"playSeconds":30,"playFrames":900,"avgFps":30,"worstFrameMs":90}}"#,
            ),
        );
        // The shipped artifact's boot time is what the document's budget means.
        *h.ctl.player_verdict_on_run.borrow_mut() = Some((
            true,
            json(
                r#"{"perf":{"medium":"player","bootSeconds":2.4,"playSeconds":10,"playFrames":600,"avgFps":60,"worstFrameMs":40}}"#,
            ),
        ));
        let id = reach_final_sprint(h, gdd).await;
        complete_green(h, "task_3", "green, shipping");
        h.submitted(4).await;
        let prompt = h.tasks.prompt(3);
        assert!(prompt.contains(
            "the suite is green, the project compiles and the game was played, but the GDD's own numbers are NOT met"
        ));
        assert!(
            prompt.contains("THE GDD'S OWN NUMBERS ARE NOT MET: boot time ≤ 1 s measured 2.4 s")
        );
        // The batch-editor frame rate is a floor, not the player's: reported, never a refusal.
        assert!(!prompt.contains("frame rate ≥ 60 fps measured"));
        // The player was built and played: its frame rate answers the fps claim.
        assert_eq!(
            h.stored(&id).milestones[2].evidence.gdd_claims,
            Some(vec![
                // Document order: the boot budget is written first.
                js("GDD boot time ≤ 1 s: NOT MET — scene load → services in 2.4 s (player)"),
                js(
                    "GDD frame rate ≥ 60 fps: MET — 60.0 fps average over 600 frames in the built player (real rendering), worst frame 40 ms"
                ),
            ])
        );

        h.ctl.write_playthrough_verdict(
            true,
            &json(
                r#"{"perf":{"medium":"editor-playmode-batch","bootSeconds":0.6,"playSeconds":30,"playFrames":900,"avgFps":30}}"#,
            ),
        );
        *h.ctl.player_verdict_on_run.borrow_mut() = Some((
            true,
            json(
                r#"{"perf":{"medium":"player","bootSeconds":0.6,"playSeconds":10,"playFrames":600,"avgFps":60,"worstFrameMs":40}}"#,
            ),
        ));
        complete_green(h, "task_4", "green, shipping");
        delivery(h, &id).await;
        let report = h.ctl.all_messages();
        assert!(
            report.contains("GDD boot time ≤ 1 s: MET — scene load → services in 0.6 s (player)")
        );
        // Delivered: the built player's frame rate answers the claim.
        assert!(report.contains(
            "GDD frame rate ≥ 60 fps: MET — 60.0 fps average over 600 frames in the built player (real rendering), worst frame 40 ms"
        ));
    });
}

/// does not announce a delivery the store refused (Codex 2026-09-12 AD#9)
#[test]
fn does_not_announce_a_delivery_the_store_refused() {
    case(async |h| {
        // While the last gates were settling, a person revived the campaign into a new
        // generation.
        let id = reach_final_sprint(h, "# GDD").await;
        {
            let storage = h.storage.clone();
            let id = id.clone();
            *h.ctl.after_player_run.borrow_mut() = Some(Rc::new(move || {
                let mut live = storage.get(&id).unwrap().unwrap();
                live.stop_generation = Some(live.stop_generation.unwrap_or(0.0) + 1.0);
                live.state = CampaignState::Executing;
                storage.save(&live).unwrap();
            }));
        }
        complete_green(h, "task_3", "green, shipping");

        sb_rt::sleep(1500.0).await;
        let after = h.stored(&id);
        assert_eq!(after.stop_generation, Some(1.0));
        assert_ne!(after.state, CampaignState::Done);
        assert_ne!(after.delivery.delivery_reported, Some(true));
        assert!(!h.ctl.told("game build complete"));
    });
}

/// builds the player itself at delivery: a failed build bounces, a built one is the report's artifact line (2026-09-10)
#[test]
fn builds_the_player_itself_at_delivery() {
    case(async |h| {
        *h.ctl.build_verdict.borrow_mut() = PlayerBuildEvidence {
            ran: true,
            ok: Some(false),
            reasons: Some(vec![js(
                "the report says built but nothing exists at /tmp/Builds/StandaloneOSX/Game.app",
            )]),
            target: Some(js("StandaloneOSX")),
            ..PlayerBuildEvidence::default()
        };
        let id = reach_final_sprint(h, "# GDD").await;
        complete_green(h, "task_3", "green, shipping");
        h.submitted(4).await;
        let prompt = h.tasks.prompt(3);
        assert!(prompt.contains(
            "the suite is green, the game was played and the GDD's numbers hold, but the PLAYER DOES NOT BUILD"
        ));
        assert!(prompt.contains(
            "PLAYER BUILD FAILED: the campaign built the player from the project root and it did not produce a runnable artifact — the report says built but nothing exists"
        ));
        let built = h.stored(&id).milestones[2]
            .evidence
            .build_verdict
            .clone()
            .unwrap();
        assert!(built.ran);
        assert_eq!(built.ok, Some(false));

        *h.ctl.build_verdict.borrow_mut() = PlayerBuildEvidence {
            ran: true,
            ok: Some(true),
            target: Some(js("StandaloneOSX")),
            artifact_path: Some(js(BUILT_AT)),
            size_bytes: Some(88_000_000.0),
            duration_ms: Some(120_000.0),
            scenes: Some(2.0),
            ..PlayerBuildEvidence::default()
        };
        complete_green(h, "task_4", "green, shipping");
        delivery(h, &id).await;
        assert!(h.ctl.all_messages().contains(
            "delivery artifact: /tmp/Builds/StandaloneOSX/Game.app (StandaloneOSX, 83.9 MB, built in 120 s)"
        ));
    });
}

/// does not build while earlier proofs are missing, and says so instead of passing
#[test]
fn does_not_build_while_earlier_proofs_are_missing_and_says_so_instead_of_passing() {
    case(async |h| {
        std::fs::remove_dir_all(h.path("Recordings")).unwrap();
        let builds = Rc::new(Cell::new(0));
        let original = PlayerBuildEvidence {
            ran: true,
            ok: Some(true),
            target: Some(js("StandaloneOSX")),
            artifact_path: Some(js("/x")),
            size_bytes: Some(1.0),
            ..PlayerBuildEvidence::default()
        };
        *h.ctl.build_verdict.borrow_mut() = original.clone();
        // Its planner has no `resolveCoverageGaps`.
        let planner = FakePlanner::default();
        *planner.resolve.borrow_mut() = Rc::new(|_| {
            Err(crate::Error::new(
                "this.planner.resolveCoverageGaps is not a function",
            ))
        });
        let planner: Rc<dyn CampaignPlanning> = Rc::new(planner);
        let counted = builds.clone();
        // The first manager stays attached, as in the original.
        h.manager = h.new_manager(|options| {
            options.planner = planner;
            options.build_player = Some(Rc::new(move |_, _, _| {
                counted.set(counted.get() + 1);
                let verdict = original.clone();
                Box::pin(async move { Ok(verdict) })
            }));
            options.vision_provider = None;
            options.attach = None;
            options.retry_adoption_grace_ms = None;
            options.completed_settle_delay_ms = None;
            options.milestone_time_box_ms = None;
            options.implementation_revive_delay_ms = None;
        });
        h.manager.attach_events();
        let id = reach_final_sprint(h, "# GDD").await;
        h.tasks
            .set_verification("task_3", verdict(SUITE_GREEN, true));
        h.tasks
            .emit("task:completed", "task_3", Some("green, shipping"));
        h.submitted(4).await;
        assert_eq!(
            builds.get(),
            0,
            "a build was attempted on a tree with no play-through"
        );
        assert_eq!(
            h.stored(&id).milestones[2].evidence.build_verdict,
            Some(PlayerBuildEvidence {
                ran: false,
                detail: Some(js(
                    "not attempted: earlier delivery proofs are missing (suite, compile or play-through)"
                )),
                ..PlayerBuildEvidence::default()
            })
        );
    });
}

/// the delivery report names the play-through and that the game does not start itself
#[test]
fn the_delivery_report_names_the_play_through_and_that_the_game_does_not_start_itself() {
    case(async |h| {
        let id = reach_final_sprint(h, "# GDD").await;
        complete_green(h, "task_3", "green, shipping");
        delivery(h, &id).await;
        let report = h.ctl.all_messages();
        assert!(report.contains("play-through OK in Entry: session 1 played to Won in 12 actions"));
        assert!(report.contains("does not start play by itself after boot"));
        let seen = h.stored(&id).milestones[2]
            .evidence
            .playthrough_verdict
            .clone()
            .unwrap();
        assert!(seen.found);
        assert_eq!(seen.ok, Some(true));
        assert_eq!(seen.auto_started, Some(false));
    });
}

/// a document that opens on a menu is not reported as broken for doing so (Codex 2026-09-12 V, Job 3.9)
#[test]
fn a_document_that_opens_on_a_menu_is_not_reported_as_broken_for_doing_so() {
    case(async |h| {
        // A document may name the screen the game opens on; the report called that a defect.
        let gdd =
            "# GDD\n\nThe game opens on the hub. Choose an orchard in the hub to start a season.";
        let id = reach_final_sprint(h, gdd).await;

        // The final sprint is told to prove the document's OWN entry route.
        let final_prompt = h.tasks.prompt(2);
        assert!(
            final_prompt.contains("This document opens on hub, so play must NOT start by itself")
        );
        assert!(final_prompt.contains("through the same controls a person uses"));

        complete_green(h, "task_3", "green, shipping");
        delivery(h, &id).await;

        let report = h.ctl.all_messages();
        assert!(!report.contains("sees an idle screen"));
        assert!(report.contains("the game opens on hub, as the document specifies"));
        // …and the route nobody drove is still named as unproven.
        assert!(report.contains("that route is NOT proven"));
    });
}

/// refuses delivery while a GDD-scheduled element has no trace in code, and delivers once it does (spec-scope wired 2026-09-10)
#[test]
fn refuses_delivery_while_a_gdd_scheduled_element_has_no_trace_in_code() {
    case(async |h| {
        h.write_project(
            "docs/Game_GDD.md",
            "# GDD\n\n## Varieties by year\n\n| Year | Variety | Note |\n|---|---|---|\n| Y1 | Quince | hardy |\n| Y6 | Medlar | late frost |\n",
        );
        h.write_project("Assets/Scripts/Quince.cs", "public class Quince {}");
        let gdd = std::fs::read_to_string(h.path("docs/Game_GDD.md")).unwrap();
        let id = reach_final_sprint(h, &gdd).await;
        complete_green(h, "task_3", "green, shipping");
        h.submitted(4).await;
        let prompt = h.tasks.prompt(3);
        assert!(prompt.contains("Y6 Medlar"));
        assert!(prompt.contains("the code never mentions"));
        assert_ne!(h.stored(&id).state, CampaignState::Done);
        assert_eq!(
            h.stored(&id).milestones[2].evidence.structure_refused,
            Some(true)
        );

        h.write_project("Assets/Scripts/Medlar.cs", "public class Medlar {}");
        complete_green(h, "task_4", "medlar built, shipping");
        h.state(&id, CampaignState::Done).await;
        assert!(
            final_findings(&h.stored(&id))
                .unwrap()
                .contains("all 2 scheduled element(s) have a trace in code")
        );
    });
}

/// refuses a silent delivery: the GDD asks for audio, clips exist, no shipped scene reaches one (2026-09-10)
#[test]
fn refuses_a_silent_delivery() {
    case(async |h| {
        let header = "%YAML 1.1\n%TAG !u! tag:unity3d.com,2011:\n";
        let scene = |extra: &str| {
            format!(
                "{header}{}{extra}",
                "--- !u!1 &1\nGameObject:\n  m_Name: Main Camera\n--- !u!20 &900\nCamera:\n  m_Enabled: 1\n  orthographic: 1\n--- !u!1 &2\nGameObject:\n  m_Name: Sapling\n--- !u!212 &8\nSpriteRenderer:\n  m_Enabled: 1\n  m_Sprite: {fileID: 21300000, guid: 22222222222222222222222222222222, type: 3}\n"
            )
        };
        let meta = |rel: &str, guid: &str| {
            h.write_project(
                &format!("{rel}.meta"),
                &format!("fileFormatVersion: 2\nguid: {guid}\n"),
            );
        };
        h.write_project(
            "ProjectSettings/EditorBuildSettings.asset",
            "EditorBuildSettings:\n  m_Scenes:\n  - enabled: 1\n    path: Assets/Scenes/Main.unity\n    guid: aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa\n",
        );
        h.write_project("Assets/Scenes/Main.unity", &scene(""));
        meta(
            "Assets/Scenes/Main.unity",
            "5ce5e5e5e5e5e5e5e5e5e5e5e5e5e5e5",
        );
        h.write_project("Assets/Art/sapling.png", "pixels");
        meta("Assets/Art/sapling.png", "22222222222222222222222222222222");
        h.write_project("Assets/Audio/graft.wav", "RIFF");
        meta("Assets/Audio/graft.wav", "33333333333333333333333333333333");
        let gdd = "# GDD\n\n## Audio\nAmbience: wind in the branches through every season. Sound effects for each graft and for the harvest weigh-in; the soundtrack fades out at night.\n";
        h.write_project("docs/Game_GDD.md", gdd);
        let id = reach_final_sprint(h, gdd).await;
        complete_green(h, "task_3", "green, shipping");
        h.submitted(4).await;
        assert!(h.tasks.prompt(3).contains(
            "DELIVERY REFUSED — THE GAME IS NOT BUILT AS THE GDD SPECIFIES: the GDD specifies audio ("
        ));
        assert!(h.tasks.prompt(3).contains("the delivery is silent"));
        assert_eq!(
            h.stored(&id).milestones[2].evidence.structure_refused,
            Some(true)
        );

        // An AudioSource bound to the clip: no longer silent, delivers.
        h.write_project(
            "Assets/Scenes/Main.unity",
            &scene(
                "--- !u!82 &300\nAudioSource:\n  m_Enabled: 1\n  m_audioClip: {fileID: 8300000, guid: 33333333333333333333333333333333, type: 3}\n",
            ),
        );
        complete_green(h, "task_4", "audio wired, shipping");
        h.state(&id, CampaignState::Done).await;
        assert!(final_findings(&h.stored(&id)).unwrap().contains(
            "1 AudioSource(s), 1 bound to a clip; 1 of the project's 1 clip(s) are reachable"
        ));
    });
}
