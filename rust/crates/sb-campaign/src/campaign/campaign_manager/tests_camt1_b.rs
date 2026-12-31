//! `campaign-manager.test.ts`, the first suite: the case at line 529 and lines 570-1499
//! (`W9-CAMT1`).

#![allow(clippy::unwrap_used, clippy::doc_markdown)]

use sb_acceptance::campaign::campaign_storage::StoredCampaign;
use sb_acceptance::campaign::model::CampaignState;
use sb_contracts::tasks::types::{TaskCancelReason, TaskStatus};
use sb_js::JsString;

use super::tasks::CampaignTasks;
use super::tests_camt1_support::{H, case, js, wait_for};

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
