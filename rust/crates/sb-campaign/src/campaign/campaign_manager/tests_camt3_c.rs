//! `campaign-manager.test.ts`, lines 9825 to 10829: the third part of this unit's cases.

#![allow(clippy::unwrap_used)]
#![deny(dead_code)]

use std::rc::Rc;

use sb_acceptance::campaign::campaign_storage::{
    CampaignStorage, CampaignStorageOptions, StoredCampaign,
};
use sb_acceptance::campaign::model::CampaignState;
use sb_contracts::channels::channel_messages_interface::{Attachment, AttachmentType};
use sb_contracts::tasks::types::TaskCancelReason;
use sha2::{Digest, Sha256};

use super::CampaignCell;
use super::tasks::CampaignTasks;
use super::tests_camt3_support::*;

// ---------------------------------------------------------------- helpers

const ORCHARD: &str = "an orchard game where pears ripen in winter";

/// `tasks.cancel(id, { reason: "user" })`.
fn user_cancel(h: &Harness, task_id: &str) {
    h.tasks()
        .cancel(task_id, Some(TaskCancelReason::User))
        .unwrap();
}

fn cancelled(h: &Harness, task_id: &str) -> bool {
    h.tasks().was_cancelled(task_id)
}

fn state(h: &Harness, id: &str) -> CampaignState {
    h.stored(id).campaign.state
}

async fn wait_state(h: &Harness, id: &str, wanted: CampaignState) {
    h.wait_for(|| state(h, id) == wanted).await;
}

fn last_error(h: &Harness, id: &str) -> String {
    h.stored(id)
        .campaign
        .last_error
        .map(|e| e.to_string_lossy())
        .unwrap_or_default()
}

/// `planMilestones`'s call count, on the planner of the newest manager.
fn plan_calls(h: &Harness) -> usize {
    h.planner().plan_calls.borrow().len()
}

fn start_gdd(h: &Harness, gdd: &str) -> String {
    h.start(gdd).with(|c| c.id.clone())
}

fn start_idea(h: &Harness) -> String {
    h.manager()
        .start_from_idea(&ctx(), &ORCHARD.into())
        .unwrap()
        .with(|c| c.id.clone())
}

fn unreported(h: &Harness) -> Vec<String> {
    h.storage()
        .list_unreported_deliveries()
        .unwrap()
        .into_iter()
        .map(|c| c.campaign.id)
        .collect()
}

/// `storage.hasActiveForProject(projectRoot)`.
fn active_for_project(h: &Harness) -> bool {
    h.storage().has_active_for_project(&h.project_root).unwrap()
}

/// `manager.tryHandleIncoming` of a message in `cli-local`.
async fn incoming(h: &Harness, text: &str, user_id: &str) -> bool {
    h.manager()
        .try_handle_incoming(&message("cli-local", user_id, text))
        .await
        .unwrap()
}

async fn approve(h: &Harness, text: &str) -> bool {
    h.manager()
        .try_handle_approval("cli-local", &text.into(), None)
        .await
        .unwrap()
}

async fn revive(h: &Harness, chat_id: &str) -> bool {
    h.manager()
        .try_handle_revive(chat_id, &"kampanya devam".into(), None, None)
        .await
        .unwrap()
}

/// The `say` of the intake describe.
async fn say(h: &Harness, chat_id: &str, text: &str) -> bool {
    h.manager()
        .try_handle_incoming(&message(chat_id, "u1", text))
        .await
        .unwrap()
}

/// The `told` of the intake describe.
fn told(h: &Harness, chat_id: &str) -> String {
    h.knobs
        .messages
        .borrow()
        .iter()
        .filter(|m| m.chat_id == chat_id)
        .map(|m| m.text.clone())
        .collect::<Vec<_>>()
        .join("\n")
}

fn active_in_chat(h: &Harness, chat_id: &str) -> Option<StoredCampaign> {
    h.storage()
        .list_active()
        .unwrap()
        .into_iter()
        .find(|c| c.campaign.chat_id == chat_id)
}

fn has_active(h: &Harness, chat_id: &str) -> bool {
    h.storage().has_active_for_chat(chat_id, None).unwrap()
}

fn design() -> String {
    format!(
        "# Quillmoor\n\nThe game the message asked for.\n{}",
        "q".repeat(400)
    )
}

/// A document of one heading and 400 of one letter.
fn doc(h: &Harness, rel: &str, heading: &str, letter: &str) -> String {
    let body = format!("{heading}{}", letter.repeat(400));
    write(under(&h.project_root, rel), &body);
    body
}

fn put_design(h: &Harness, rel: &str) {
    write(under(&h.project_root, rel), design());
}

fn read(h: &Harness, rel: &str) -> String {
    std::fs::read_to_string(under(&h.project_root, rel)).unwrap()
}

/// A message with the design attached under `name`.
async fn attach(h: &Harness, chat_id: &str, text: &str, name: &str) -> bool {
    let mut msg = message(chat_id, "u1", text);
    msg.attachments = Some(vec![Attachment {
        r#type: AttachmentType::Document,
        name: name.to_owned(),
        url: None,
        data: Some(design().into_bytes()),
        mime_type: None,
        size: None,
    }]);
    h.manager().try_handle_incoming(&msg).await.unwrap()
}

/// A manager built as the describes build their own: the planner of a ladder and a clean audit,
/// no collaborator, no time box.
fn own_manager(h: &Harness, approval_timeout_ms: Option<f64>) {
    h.set_planner(FakePlanner::auditing(&[]));
    h.build(|o| {
        o.milestone_time_box_ms = None;
        o.approval_timeout_ms = approval_timeout_ms;
    })
    .attach_events();
}

// ---------------------------------------------------------------- CMP-1

/// The idea's first draft lands at the gate, and the designer asks for a revision.
async fn to_revision(h: &Harness) -> String {
    let id = start_idea(h);
    h.tasks()
        .emit("task:completed", "task_1", "wrote docs/Game_GDD.md");
    wait_state(h, &id, CampaignState::AwaitingApproval).await;
    assert!(approve(h, "no, make it about cats").await);
    h.wait_submitted(2).await;
    id
}

fn expect_back_at_the_gate(h: &Harness, id: &str, submitted_before: usize) {
    let after = h.stored(id).campaign;
    assert_eq!(after.state, CampaignState::AwaitingApproval);
    assert_eq!(after.milestones.len(), 0);
    assert_eq!(after.gdd_sha256, None);
    assert_eq!(plan_calls(h), 0);
    assert_eq!(h.submitted(), submitted_before);
    assert!(h.last_text().contains("never approved"));
}

/// CampaignManager > an idea-mode draft is built only after approval (CMP-1) > a person's revival of a failed revision re-opens the gate instead of planning the rejected draft
#[test]
fn a_persons_revival_of_a_failed_revision_reopens_the_gate() {
    run_case(|h| async move {
        let id = to_revision(&h).await;
        let mut failed = h.stored(&id);
        failed.campaign.state = CampaignState::Failed;
        failed.campaign.last_error = Some("GDD draft failed".into());
        h.save(&failed);
        let before = h.submitted();

        assert!(revive(&h, "cli-local").await);
        h.wait_last("never approved").await;
        sleep(100.0).await;
        expect_back_at_the_gate(&h, &id, before);

        // …and the gate still works from there: approval plans and builds.
        assert!(approve(&h, "evet").await);
        wait_state(&h, &id, CampaignState::Executing).await;
        assert_eq!(plan_calls(&h), 1);
    });
}

/// CampaignManager > an idea-mode draft is built only after approval (CMP-1) > a campaign cancelled for its revision budget revives at the gate with a fresh budget
#[test]
fn a_campaign_cancelled_for_its_revision_budget_revives_with_a_fresh_budget() {
    run_case(|h| async move {
        let id = start_idea(&h);
        h.tasks()
            .emit("task:completed", "task_1", "wrote docs/Game_GDD.md");
        wait_state(&h, &id, CampaignState::AwaitingApproval).await;
        let mut spent = h.stored(&id);
        spent.campaign.draft_attempts = 3.0;
        h.save(&spent);
        assert!(approve(&h, "still not what I meant").await);
        assert_eq!(state(&h, &id), CampaignState::Cancelled);

        assert!(revive(&h, "cli-local").await);
        h.wait_last("never approved").await;
        sleep(100.0).await;
        expect_back_at_the_gate(&h, &id, 1);
        assert_eq!(h.stored(&id).campaign.draft_attempts, 0.0);
    });
}

/// CampaignManager > an idea-mode draft is built only after approval (CMP-1) > an outage self-revival of a revision re-opens the gate instead of planning
#[test]
fn an_outage_self_revival_of_a_revision_reopens_the_gate() {
    run_case(|h| async move {
        let id = to_revision(&h).await;
        let mut parked = h.stored(&id);
        parked.campaign.state = CampaignState::Failed;
        parked.campaign.auto_revive_at = Some(now_ms() + 60_000.0);
        h.save(&parked);
        let before = h.submitted();

        h.manager().schedule_auto_revive(&id, 20.0, None);
        wait_state(&h, &id, CampaignState::AwaitingApproval).await;
        h.wait_last("never approved").await;
        sleep(50.0).await;
        expect_back_at_the_gate(&h, &id, before);
        assert_eq!(h.stored(&id).campaign.auto_revive_at, None);
    });
}

/// CampaignManager > an idea-mode draft is built only after approval (CMP-1) > planning refuses an idea-mode campaign nobody approved, and a boot resume goes back to the gate
#[test]
fn planning_refuses_an_idea_mode_campaign_nobody_approved() {
    run_case(|h| async move {
        let id = start_idea(&h);
        h.tasks()
            .emit("task:completed", "task_1", "wrote docs/Game_GDD.md");
        wait_state(&h, &id, CampaignState::AwaitingApproval).await;

        h.manager().plan_and_launch(&id).await.unwrap();
        expect_back_at_the_gate(&h, &id, 1);

        // A row left `planning` before approval (the old revival path) resumes at the gate.
        let mut planning = h.stored(&id);
        planning.campaign.state = CampaignState::Planning;
        h.save(&planning);
        h.manager().resume_active().await.unwrap();
        wait_state(&h, &id, CampaignState::AwaitingApproval).await;
        sleep(50.0).await;
        assert_eq!(state(&h, &id), CampaignState::AwaitingApproval);
        assert_eq!(plan_calls(&h), 0);
    });
}

/// CampaignManager > an idea-mode draft is built only after approval (CMP-1) > 'amend gdd' cannot approve a draft that is still in revision
#[test]
fn amend_gdd_cannot_approve_a_draft_still_in_revision() {
    run_case(|h| async move {
        let id = to_revision(&h).await;
        assert!(
            h.manager()
                .try_handle_amendment("cli-local", &"amend gdd".into(), None)
                .await
                .unwrap()
        );
        let after = h.stored(&id).campaign;
        assert_eq!(after.gdd_sha256, None);
        assert_eq!(after.gdd_revision, None);
        assert!(h.last_text().contains("nobody has approved"));
    });
}

// ---------------------------------------------------------------- CMP-2

/// A person cancelled the sprint and the stop was recorded, but the process died before its
/// handler ran.
async fn stop_recorded_then_restart(h: &Harness) -> String {
    let id = start_gdd(h, "# GDD");
    h.wait_submitted(1).await;
    user_cancel(h, "task_1");
    let mut row = h.stored(&id);
    row.campaign.stop_requested_at = Some(now_ms());
    h.save(&row);
    id
}

/// CampaignManager > a recorded stop never wedges a campaign (CMP-2) > a stop recorded before a restart lands the campaign failed and revivable on boot
#[test]
fn a_stop_recorded_before_a_restart_lands_the_campaign_failed_and_revivable() {
    run_case(|h| async move {
        let id = stop_recorded_then_restart(&h).await;
        h.manager().resume_active().await.unwrap();
        wait_state(&h, &id, CampaignState::Failed).await;
        assert_eq!(h.submitted(), 1); // nothing resubmitted
        assert!(last_error(&h, &id).contains("NOT DELIVERED"));
        assert!(!active_for_project(&h));
        assert_eq!(
            h.storage()
                .find_latest_revivable("cli-local", None)
                .unwrap()
                .map(|c| c.campaign.id),
            Some(id.clone())
        );
        h.wait_last("was cancelled").await;

        // …and "kampanya devam" brings it back.
        assert!(revive(&h, "cli-local").await);
        h.wait_submitted(2).await;
        assert_eq!(state(&h, &id), CampaignState::Executing);
    });
}

/// CampaignManager > a recorded stop never wedges a campaign (CMP-2) > a person's cancel in the lineage is judged at boot even when no stop was stamped
#[test]
fn a_persons_cancel_in_the_lineage_is_judged_at_boot() {
    run_case(|h| async move {
        let id = start_gdd(&h, "# GDD");
        h.wait_submitted(1).await;
        user_cancel(&h, "task_1");
        h.manager().resume_active().await.unwrap();
        wait_state(&h, &id, CampaignState::Failed).await;
        assert_eq!(h.submitted(), 1);
    });
}

/// CampaignManager > a recorded stop never wedges a campaign (CMP-2) > the submission guard carries a recorded stop out instead of returning silently
#[test]
fn the_submission_guard_carries_a_recorded_stop_out() {
    run_case(|h| async move {
        let id = start_gdd(&h, "# GDD");
        h.wait_submitted(1).await;
        let mut stored = h.stored(&id);
        stored.campaign.stop_requested_at = Some(now_ms());
        h.save(&stored);

        h.manager()
            .submit_current_milestone(&CampaignCell::new(h.stored(&id)), None)
            .unwrap();
        wait_state(&h, &id, CampaignState::Failed).await;
        assert_eq!(h.submitted(), 1);
        assert!(cancelled(&h, "task_1")); // its live work is retired
        h.wait_last("kampanya devam").await;
    });
}

/// CampaignManager > a recorded stop never wedges a campaign (CMP-2) > 'kampanya iptal' cancels the requester's active campaign, frees the project, and can be revived
#[test]
fn kampanya_iptal_cancels_frees_the_project_and_can_be_revived() {
    run_case(|h| async move {
        let id = start_gdd(&h, "# GDD");
        h.wait_submitted(1).await;

        assert!(incoming(&h, "kampanya iptal", "u1").await);
        assert_eq!(state(&h, &id), CampaignState::Cancelled);
        assert!(cancelled(&h, "task_1"));
        assert!(!active_for_project(&h));
        assert!(h.last_text().contains("Campaign cancelled"));

        // A settle of the cancelled work later does not bring it back to life.
        h.tasks().emit("task:completed", "task_1", "sprint A done");
        sleep(100.0).await;
        assert_eq!(state(&h, &id), CampaignState::Cancelled);

        assert!(revive(&h, "cli-local").await);
        h.wait_submitted(2).await;
        assert_eq!(state(&h, &id), CampaignState::Executing);
    });
}

/// CampaignManager > a recorded stop never wedges a campaign (CMP-2) > another person in the chat cannot cancel the campaign
#[test]
fn another_person_in_the_chat_cannot_cancel_the_campaign() {
    run_case(|h| async move {
        let id = start_gdd(&h, "# GDD");
        h.wait_submitted(1).await;
        assert!(incoming(&h, "campaign cancel", "someone-else").await);
        assert_eq!(state(&h, &id), CampaignState::Executing);
        assert!(!cancelled(&h, "task_1"));
        assert!(
            h.manager()
                .cancel_by_command("cli-local", Some("u1"))
                .await
                .unwrap()
        );
        assert_eq!(state(&h, &id), CampaignState::Cancelled);
    });
}

// ---------------------------------------------------------------- CMP-4

async fn at_the_gate(h: &Harness) -> String {
    let id = start_idea(h);
    h.tasks()
        .emit("task:completed", "task_1", "wrote docs/Game_GDD.md");
    wait_state(h, &id, CampaignState::AwaitingApproval).await;
    h.wait_last("revise:").await;
    id
}

/// CampaignManager > only the campaign's owner answers its GDD gate, and only on purpose (CMP-4) > another person's approval in the same chat is not the gate's answer
#[test]
fn another_persons_approval_is_not_the_gates_answer() {
    run_case(|h| async move {
        let id = at_the_gate(&h).await;
        assert!(!incoming(&h, "evet", "someone-else").await);
        sleep(50.0).await;
        assert_eq!(state(&h, &id), CampaignState::AwaitingApproval);
        assert_eq!(h.stored(&id).campaign.gdd_sha256, None);
        assert_eq!(plan_calls(&h), 0);
        // …nor is their revision.
        assert!(!incoming(&h, "revise: make it about cats", "someone-else").await);
        assert_eq!(h.stored(&id).campaign.draft_attempts, 0.0);
        assert_eq!(h.submitted(), 1);
    });
}

/// CampaignManager > only the campaign's owner answers its GDD gate, and only on purpose (CMP-4) > an unrelated message from the owner falls through instead of spending a revision round
#[test]
fn an_unrelated_message_from_the_owner_falls_through() {
    run_case(|h| async move {
        let id = at_the_gate(&h).await;
        assert!(!incoming(&h, "why is the build red?", "u1").await);
        // bare "ok" is conversation, not an approval
        assert!(!incoming(&h, "ok", "u1").await);
        let after = h.stored(&id).campaign;
        assert_eq!(after.state, CampaignState::AwaitingApproval);
        assert_eq!(after.draft_attempts, 0.0);
        assert_eq!(h.submitted(), 1);
    });
}

/// CampaignManager > only the campaign's owner answers its GDD gate, and only on purpose (CMP-4) > the owner's explicit revision redrafts with the note, and the owner's approval builds
#[test]
fn the_owners_revision_redrafts_and_the_owners_approval_builds() {
    run_case(|h| async move {
        let id = at_the_gate(&h).await;
        assert!(incoming(&h, "revise: make it about cats", "u1").await);
        h.wait_submitted(2).await;
        assert!(h.tasks().prompt(1).contains("make it about cats"));
        assert!(!h.tasks().prompt(1).contains("revise:"));
        assert_eq!(h.stored(&id).campaign.draft_attempts, 1.0);

        h.tasks()
            .emit("task:completed", "task_2", "revised GDD written");
        wait_state(&h, &id, CampaignState::AwaitingApproval).await;
        assert!(incoming(&h, "evet", "u1").await);
        wait_state(&h, &id, CampaignState::Executing).await;
    });
}

/// CampaignManager > only the campaign's owner answers its GDD gate, and only on purpose (CMP-4) > an unanswered gate expires into a cancelled campaign that frees the chat and revives onto the same draft
#[test]
fn an_unanswered_gate_expires_and_revives_onto_the_same_draft() {
    run_case(|h| async move {
        h.fresh("campaigns-gate-expiry.db");
        own_manager(&h, Some(300.0));
        let id = at_the_gate(&h).await;
        wait_state(&h, &id, CampaignState::Cancelled).await;
        assert!(last_error(&h, &id).contains("approval gate expired"));
        h.wait_last("kampanya devam").await;
        assert!(
            !h.storage()
                .list_active()
                .unwrap()
                .iter()
                .any(|c| c.campaign.id == id)
        );
        // A person's revival reopens the gate on the same draft — no redraft.
        assert!(revive(&h, "cli-local").await);
        assert_eq!(state(&h, &id), CampaignState::AwaitingApproval);
        assert_eq!(h.submitted(), 1);
    });
}

/// CampaignManager > only the campaign's owner answers its GDD gate, and only on purpose (CMP-4) > a gate that was waiting when the process stopped still expires after a restart
#[test]
fn a_gate_waiting_when_the_process_stopped_still_expires_after_a_restart() {
    run_case(|h| async move {
        h.fresh("campaigns-gate-boot.db");
        own_manager(&h, Some(72.0 * 60.0 * 60_000.0));
        let id = at_the_gate(&h).await;
        // Disposed without waiting for its probes.
        drop(h.manager().dispose().unwrap());
        h.reopen_storage("campaigns-gate-boot.db");
        own_manager(&h, Some(1.0));
        h.manager().resume_active().await.unwrap();
        wait_state(&h, &id, CampaignState::Cancelled).await;
    });
}

// ---------------------------------------------------------------- campaign-control

fn sha(text: &str) -> String {
    Sha256::digest(text.as_bytes())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

fn fire_appointment_now(h: &Harness, id: &str) {
    h.manager().schedule_auto_revive(id, 20.0, None);
}

/// The campaign settled or acted, whichever comes first.
async fn draft_moved(h: &Harness, id: &str) {
    h.wait_for(|| state(h, id) != CampaignState::DraftingGdd || h.submitted() > 1)
        .await;
}

/// Parked the way every revival path parks: failed, with an appointment.
fn park(h: &Harness, id: &str) {
    let mut parked = h.stored(id);
    parked.campaign.state = CampaignState::Failed;
    parked.campaign.auto_revive_at = Some(now_ms() + 60_000.0);
    h.save(&parked);
}

/// CampaignManager > a person's control commands reach every campaign they own, and only theirs (campaign-control) > 'kampanya iptal' stops a campaign parked for self-revival, and its appointment submits nothing (campaign#0)
#[test]
fn kampanya_iptal_stops_a_parked_campaign_and_its_appointment_submits_nothing() {
    run_case(|h| async move {
        let id = start_gdd(&h, "# GDD");
        h.wait_submitted(1).await;
        park(&h, &id);

        // Not by someone else in the chat…
        assert!(incoming(&h, "kampanya iptal", "someone-else").await);
        assert!(
            h.last_text()
                .contains("Only the person who started this campaign can cancel it")
        );
        assert!(h.stored(&id).campaign.auto_revive_at.is_some());

        // …but by its owner, in the chat or by command.
        assert!(incoming(&h, "kampanya iptal", "u1").await);
        assert!(h.last_text().contains("Campaign cancelled"));
        let after = h.stored(&id).campaign;
        assert_eq!(after.state, CampaignState::Cancelled);
        assert_eq!(after.auto_revive_at, None);

        // The appointment comes due and finds nothing to revive.
        fire_appointment_now(&h, &id);
        sleep(200.0).await;
        assert_eq!(h.submitted(), 1);
        assert_eq!(state(&h, &id), CampaignState::Cancelled);
        assert!(
            !h.storage()
                .list_awaiting_auto_revive()
                .unwrap()
                .iter()
                .any(|c| c.campaign.id == id)
        );
    });
}

/// CampaignManager > a person's control commands reach every campaign they own, and only theirs (campaign-control) > '/campaign cancel' reaches a parked campaign too (campaign#0)
#[test]
fn slash_campaign_cancel_reaches_a_parked_campaign_too() {
    run_case(|h| async move {
        let id = start_gdd(&h, "# GDD");
        h.wait_submitted(1).await;
        park(&h, &id);

        assert!(
            h.manager()
                .cancel_by_command("cli-local", Some("u1"))
                .await
                .unwrap()
        );
        assert_eq!(state(&h, &id), CampaignState::Cancelled);
        fire_appointment_now(&h, &id);
        sleep(200.0).await;
        assert_eq!(h.submitted(), 1);
    });
}

const LEVELS_GDD: &str = "# GDD\n\nThe game ships 3 levels.";

/// CampaignManager > a person's control commands reach every campaign they own, and only theirs (campaign-control) > 'amend gdd' reaches the campaign the delivery gate parked for drift, from its owner only (campaign#2, campaign#5)
#[test]
fn amend_gdd_reaches_the_campaign_parked_for_drift_from_its_owner_only() {
    run_case(|h| async move {
        let file = under(&h.project_root, "docs/Game_GDD.md");
        write(&file, LEVELS_GDD);
        let id = start_gdd(&h, LEVELS_GDD);
        h.wait_submitted(1).await;
        let edited = format!("{LEVELS_GDD}\n\n## Multiplayer\n\nFour players online.");
        write(&file, &edited);
        // The NOT DELIVERED report names the drift once the campaign is already failed.
        let mut stopped = h.stored(&id);
        stopped.campaign.state = CampaignState::Failed;
        stopped.campaign.last_error = Some("NOT DELIVERED — 3 delivery rounds ended with the same proofs missing: the GDD on disk is not the approved document".into());
        h.save(&stopped);
        let drift_of = || {
            h.manager()
                .gdd_drift_of(&CampaignCell::new(h.stored(&id)))
                .unwrap()
        };
        assert!(drift_of().unwrap().contains("is not the approved document"));

        // Accepting an edited design is the owner's decision, as at the gate.
        assert!(incoming(&h, "amend gdd", "someone-else").await);
        assert!(
            h.last_text()
                .contains("Only the person who started this campaign can amend its GDD")
        );
        assert_eq!(h.stored(&id).campaign.gdd_sha256, Some(sha(LEVELS_GDD)));

        assert!(incoming(&h, "amend gdd", "u1").await);
        assert_eq!(drift_of(), None);
        assert_eq!(h.stored(&id).campaign.gdd_sha256, Some(sha(&edited)));
        assert!(h.last_text().contains("GDD amendment acknowledged"));
        // stopped: it runs when revived
        assert!(h.last_text().contains("kampanya devam"));
        assert_eq!(state(&h, &id), CampaignState::Failed);
        assert_eq!(h.submitted(), 1);
    });
}

/// CampaignManager > a person's control commands reach every campaign they own, and only theirs (campaign-control) > 'amend gdd' on a running campaign leaves the approved document unless its owner says it
#[test]
fn amend_gdd_on_a_running_campaign_needs_its_owner() {
    run_case(|h| async move {
        let file = under(&h.project_root, "docs/Game_GDD.md");
        write(&file, LEVELS_GDD);
        let id = start_gdd(&h, LEVELS_GDD);
        h.wait_submitted(1).await;
        let edited = format!("{LEVELS_GDD}\n\n## Guest's cut\n\nOne level is enough.");
        write(&file, &edited);

        assert!(incoming(&h, "amend gdd", "someone-else").await);
        assert!(
            h.last_text()
                .contains("Only the person who started this campaign can amend its GDD")
        );
        assert_eq!(h.stored(&id).campaign.gdd_sha256, Some(sha(LEVELS_GDD)));

        assert!(incoming(&h, "amend gdd", "u1").await);
        assert_eq!(h.stored(&id).campaign.gdd_sha256, Some(sha(&edited)));
    });
}

/// CampaignManager > a person's control commands reach every campaign they own, and only theirs (campaign-control) > only the campaign's owner revives it, in the chat or by command (campaign#5)
#[test]
fn only_the_campaigns_owner_revives_it() {
    run_case(|h| async move {
        let id = start_gdd(&h, "# GDD");
        h.wait_submitted(1).await;
        assert!(incoming(&h, "kampanya iptal", "u1").await);
        assert_eq!(state(&h, &id), CampaignState::Cancelled);

        assert!(incoming(&h, "kampanya devam", "someone-else").await);
        assert!(
            h.last_text()
                .contains("Only the person who started this campaign can revive it")
        );
        assert!(
            h.manager()
                .revive_by_command("cli-local", Some("someone-else"))
                .await
                .unwrap()
        );
        sleep(50.0).await;
        assert_eq!(state(&h, &id), CampaignState::Cancelled);
        assert_eq!(h.submitted(), 1);

        assert!(
            h.manager()
                .revive_by_command("cli-local", Some("u1"))
                .await
                .unwrap()
        );
        h.wait_submitted(2).await;
        assert_eq!(state(&h, &id), CampaignState::Executing);
    });
}

/// CampaignManager > a person's control commands reach every campaign they own, and only theirs (campaign-control) > a person's stop of the GDD draft stops the campaign instead of starting a new paid draft (campaign#4)
#[test]
fn a_persons_stop_of_the_gdd_draft_stops_the_campaign() {
    run_case(|h| async move {
        let id = start_idea(&h);
        assert_eq!(h.submitted(), 1);
        user_cancel(&h, "task_1");
        h.tasks().emit("task:cancelled", "task_1", "");
        draft_moved(&h, &id).await;
        h.wait_last("GDD draft was cancelled").await;
        sleep(100.0).await;
        let after = h.stored(&id).campaign;
        assert_eq!(after.state, CampaignState::Failed);
        assert_eq!(h.submitted(), 1);
        assert_eq!(after.draft_attempts, 0.0);
        assert_eq!(after.auto_revive_at, None);
        assert!(h.last_text().contains("GDD draft was cancelled"));
        assert!(!unreported(&h).contains(&id));

        // The person can start it again, as a fresh draft — not a "revision" of their stop.
        assert!(incoming(&h, "kampanya devam", "u1").await);
        h.wait_submitted(2).await;
        assert_eq!(state(&h, &id), CampaignState::DraftingGdd);
        assert!(!h.tasks().prompt(1).contains("previous draft attempt"));
    });
}

/// CampaignManager > a person's control commands reach every campaign they own, and only theirs (campaign-control) > a draft stopped before a restart is not redrafted at boot (campaign#4)
#[test]
fn a_draft_stopped_before_a_restart_is_not_redrafted_at_boot() {
    run_case(|h| async move {
        let id = start_idea(&h);
        // the process died before the settle was handled
        user_cancel(&h, "task_1");
        h.manager().resume_active().await.unwrap();
        draft_moved(&h, &id).await;
        assert_eq!(state(&h, &id), CampaignState::Failed);
        assert_eq!(h.submitted(), 1);
    });
}

/// CampaignManager > a person's control commands reach every campaign they own, and only theirs (campaign-control) > a stopped revision revives at the gate without carrying the stopped lineage into the new generation (campaign#4)
#[test]
fn a_stopped_revision_revives_at_the_gate_without_its_stopped_lineage() {
    run_case(|h| async move {
        let id = start_idea(&h);
        h.tasks()
            .emit("task:completed", "task_1", "wrote docs/Game_GDD.md");
        wait_state(&h, &id, CampaignState::AwaitingApproval).await;
        assert!(incoming(&h, "revise: make it about cats", "u1").await);
        h.wait_submitted(2).await;
        user_cancel(&h, "task_2");
        h.tasks().emit("task:cancelled", "task_2", "");
        h.wait_for(|| state(&h, &id) != CampaignState::DraftingGdd || h.submitted() > 2)
            .await;
        assert_eq!(state(&h, &id), CampaignState::Failed);

        assert!(incoming(&h, "kampanya devam", "u1").await);
        assert_eq!(state(&h, &id), CampaignState::AwaitingApproval);
        // A later appointment would read the old draft's stop as this generation's.
        assert_eq!(h.stored(&id).campaign.draft_task_id, None);
        assert_eq!(h.submitted(), 2);
    });
}

/// CampaignManager > a person's control commands reach every campaign they own, and only theirs (campaign-control) > a person's stop of a sprint owes no delivery report after a restart (campaign#3)
#[test]
fn a_persons_stop_of_a_sprint_owes_no_delivery_report_after_a_restart() {
    run_case(|h| async move {
        let id = start_gdd(&h, "# GDD");
        h.wait_submitted(1).await;
        user_cancel(&h, "task_1");
        h.tasks().emit("task:cancelled", "task_1", "");
        wait_state(&h, &id, CampaignState::Failed).await;
        h.wait_for(|| h.last_text().contains("was cancelled")).await;
        assert!(last_error(&h, &id).contains("NOT DELIVERED"));
        assert!(!unreported(&h).contains(&id));
        let said = h.texts().len();
        h.manager().resume_active().await.unwrap();
        assert_eq!(h.texts()[said..], [] as [String; 0]);
    });
}

/// CampaignManager > a person's control commands reach every campaign they own, and only theirs (campaign-control) > a stop recorded before a restart is carried out at boot without a delivery report (campaign#3)
#[test]
fn a_stop_recorded_before_a_restart_is_carried_out_without_a_delivery_report() {
    run_case(|h| async move {
        let id = stop_recorded_then_restart(&h).await;
        let said = h.texts().len();
        h.manager().resume_active().await.unwrap();
        wait_state(&h, &id, CampaignState::Failed).await;
        h.wait_last("was cancelled").await;
        h.manager().resume_active().await.unwrap();
        let told = h.texts().split_off(said);
        assert_eq!(told.len(), 1);
        assert!(told[0].contains("was cancelled, so the campaign stops here"));
    });
}

/// CampaignManager > a person's control commands reach every campaign they own, and only theirs (campaign-control) > a plain stop whose notice landed is not re-sent at boot; one whose notice was lost still is (campaign#3)
#[test]
fn a_plain_stop_whose_notice_landed_is_not_re_sent_at_boot() {
    run_case(|h| async move {
        let landed = start_gdd(&h, "# GDD");
        h.wait_submitted(1).await;
        h.fail_until_stopped(&landed, "compile exploded").await;
        h.wait_last("Campaign stopped").await;
        assert!(!unreported(&h).contains(&landed));

        // The opposite direction: a stop line the messenger never delivered is still owed.
        *h.knobs.messenger_down_for.borrow_mut() =
            Some(Rc::new(|text: &str| text.contains("Campaign stopped")));
        let before = h.submitted();
        let lost = start_gdd(&h, "# GDD 2");
        h.wait_submitted(before + 1).await;
        h.fail_until_stopped(&lost, "compile exploded").await;
        assert!(last_error(&h, &lost).contains("NOT DELIVERED"));
        assert!(unreported(&h).contains(&lost));
    });
}

// ---------------------------------------------------------------- CMP-12

fn from_docs(h: &Harness, path: &str) -> Option<CampaignCell> {
    h.manager()
        .start_from_gdd_from_docs(&ctx(), Some(path))
        .unwrap()
}

/// CampaignManager > a GDD is read only from inside the project (CMP-12) > a named path that leaves the project is refused, not read
#[test]
fn a_named_path_that_leaves_the_project_is_refused() {
    run_case(|h| async move {
        write(
            format!("{}/outside.md", h.dir.path()),
            "# Somebody else's notes\n",
        );
        assert!(from_docs(&h, "../outside.md").is_none());

        incoming(&h, "build the game from the GDD at ../outside.md", "u1").await;
        assert_eq!(h.storage().list_active().unwrap().len(), 0);
        assert_eq!(h.submitted(), 0);
    });
}

/// CampaignManager > a GDD is read only from inside the project (CMP-12) > a GDD link that points outside the project is not followed
#[test]
fn a_gdd_link_that_points_outside_the_project_is_not_followed() {
    run_case(|h| async move {
        let outside = format!("{}/outside.md", h.dir.path());
        write(&outside, "# Somebody else's notes\n");
        sb_log::node_fs::symlink(
            &outside,
            &under(&h.project_root, "docs/Linked_GDD.md").to_string_lossy(),
        )
        .unwrap();
        assert!(from_docs(&h, "docs/Linked_GDD.md").is_none());
        assert_eq!(h.submitted(), 0);
    });
}

// ---------------------------------------------------------------- intake-gdd-path

/// CampaignManager > the design a message named by its path (intake-gdd-path) > builds the document named by %s, not the repository's other GDD
/// (its full path; the real spelling of its full path; its bare file name, kept in docs/)
#[test]
fn builds_the_document_named_not_the_repositorys_other_gdd() {
    for how in 0..3 {
        run_case(move |h| async move {
            let named = match how {
                0 => format!("{}/docs/Quillmoor_GDD.md", h.project_root),
                // /var against /private/var on macOS: the root's real spelling.
                1 => format!(
                    "{}/docs/Quillmoor_GDD.md",
                    sb_log::node_fs::canonicalize(&h.project_root)
                        .unwrap()
                        .display()
                ),
                _ => "Quillmoor_GDD.md".to_owned(),
            };
            put_design(&h, "docs/Quillmoor_GDD.md");
            assert!(say(&h, "chat-named", &format!("Build this game: {named}")).await);
            let campaign = active_in_chat(&h, "chat-named").map(|c| c.campaign);
            assert_eq!(
                campaign.as_ref().and_then(|c| c.gdd_path.as_deref()),
                Some("docs/Quillmoor_GDD.md"),
                "row {how}"
            );
            assert_eq!(
                campaign
                    .and_then(|c| c.gdd_text)
                    .map(|t| t.to_string_lossy()),
                Some(design()),
                "row {how}"
            );
            assert!(told(&h, "chat-named").contains("Building from `docs/Quillmoor_GDD.md`"));
        });
    }
}

/// CampaignManager > the design a message named by its path (intake-gdd-path) > refuses %s in so many words, and builds no other design
/// (a full path outside the project; a relative path that leaves the project; a path from the home directory)
#[test]
fn refuses_a_path_outside_and_builds_no_other_design() {
    for how in 0..3 {
        run_case(move |h| async move {
            let named = match how {
                0 => format!("{}/Quillmoor_GDD.md", h.dir.path()),
                1 => "../Quillmoor_GDD.md".to_owned(),
                _ => "~/Desktop/Quillmoor_GDD.md".to_owned(),
            };
            write(format!("{}/Quillmoor_GDD.md", h.dir.path()), design());
            assert!(say(&h, "chat-outside", &format!("Bu oyunu yap: {named}")).await);
            let said = told(&h, "chat-outside");
            assert!(said.contains(&named), "row {how}: {said}");
            assert!(said.contains("outside this project"), "row {how}: {said}");
            assert!(!said.contains("Building from"), "row {how}");
            assert!(!has_active(&h, "chat-outside"), "row {how}");
            assert_eq!(h.submitted(), 0, "row {how}");
        });
    }
}

/// CampaignManager > the design a message named by its path (intake-gdd-path) > finds a named folder under docs/ when the message left docs/ out
#[test]
fn finds_a_named_folder_under_docs() {
    run_case(|h| async move {
        put_design(&h, "docs/design/Quillmoor_GDD.md");
        assert!(say(&h, "chat-folder", "Bu oyunu yap: design/Quillmoor_GDD.md").await);
        assert_eq!(
            active_in_chat(&h, "chat-folder")
                .and_then(|c| c.campaign.gdd_path)
                .as_deref(),
            Some("docs/design/Quillmoor_GDD.md")
        );
    });
}

/// CampaignManager > the design a message named by its path (intake-gdd-path) > %s is the user's task, not a build from that document
#[test]
fn a_task_on_a_document_is_not_a_build_from_it() {
    for (text, rel) in [
        ("README.md'yi baştan sona oku", "README.md"),
        (
            "Rewrite docs/save-notes.md from scratch",
            "docs/save-notes.md",
        ),
        ("Run the end-to-end tests in docs/e2e.md", "docs/e2e.md"),
        ("Read docs/notes.md end to end", "docs/notes.md"),
        ("Baştan sona docs/notes.md dosyasını oku", "docs/notes.md"),
        ("Implement docs/notes.md from scratch", "docs/notes.md"),
        ("Rewrite README.md from scratch", "README.md"),
        // A code identifier that says GDD.
        ("Rewrite loadGDD from scratch", "loadGDD.ts"),
        // A code file that says gdd.
        (
            "Build the game and fix my_gdd_parser.ts",
            "my_gdd_parser.ts",
        ),
    ] {
        run_case(move |h| async move {
            doc(&h, rel, "# Notes\n\n", "n");
            assert!(!say(&h, "chat-task", text).await, "{text}");
            assert_eq!(told(&h, "chat-task"), "", "{text}");
            assert!(!has_active(&h, "chat-task"), "{text}");
        });
    }
}

/// CampaignManager > the design a message named by its path (intake-gdd-path) > %s with %s attached is the user's task, not a build from it
#[test]
fn a_task_with_a_document_attached_is_not_a_build_from_it() {
    for (text, name) in [
        ("Rewrite this from scratch", "Quillmoor_GDD.md"),
        ("Read it end to end", "notes.md"),
    ] {
        run_case(move |h| async move {
            assert!(!attach(&h, "chat-rewrite", text, name).await, "{text}");
            assert_eq!(told(&h, "chat-rewrite"), "", "{text}");
            assert!(!has_active(&h, "chat-rewrite"), "{text}");
        });
    }
}

/// CampaignManager > the design a message named by its path (intake-gdd-path) > %s is the user's task, not a build of the repository's GDD
#[test]
fn a_task_on_the_gdd_is_not_a_build_of_the_repositorys_gdd() {
    for text in [
        "Read the GDD end to end",
        "GDD'yi baştan sona oku",
        "Implement the GDD changes in the HUD",
    ] {
        run_case(move |h| async move {
            assert!(!say(&h, "chat-read-gdd", text).await, "{text}");
            assert_eq!(told(&h, "chat-read-gdd"), "", "{text}");
            assert!(!has_active(&h, "chat-read-gdd"), "{text}");
        });
    }
}

/// CampaignManager > the design a message named by its path (intake-gdd-path) > %s starts no build
#[test]
fn a_build_turned_down_or_asked_about_starts_no_build() {
    for text in [
        "Don't build the game in docs/Quillmoor_GDD.md",
        "How do I build the game in docs/Quillmoor_GDD.md?",
        "Bu oyunu yap: docs/Quillmoor_GDD.md mı?",
        "Don't build the game in the GDD",
    ] {
        run_case(move |h| async move {
            put_design(&h, "docs/Quillmoor_GDD.md");
            assert!(!say(&h, "chat-declined", text).await, "{text}");
            assert_eq!(told(&h, "chat-declined"), "", "{text}");
            assert!(!has_active(&h, "chat-declined"), "{text}");
            assert_eq!(h.submitted(), 0, "{text}");
        });
    }
}

/// CampaignManager > the design a message named by its path (intake-gdd-path) > holds the design named beside a style sheet the build is aimed at for confirmation, not the style sheet
#[test]
fn holds_the_design_named_beside_a_style_sheet_for_confirmation() {
    run_case(|h| async move {
        doc(&h, "docs/art-style.md", "# Art style\n\n", "s");
        put_design(&h, "docs/Quillmoor_GDD.md");
        let text = "Build the game per docs/art-style.md, see docs/Quillmoor_GDD.md";
        assert!(say(&h, "chat-beside", text).await);
        let campaign = active_in_chat(&h, "chat-beside").map(|c| c.campaign);
        assert_eq!(
            campaign.as_ref().map(|c| c.state),
            Some(CampaignState::AwaitingApproval)
        );
        assert_eq!(
            campaign.and_then(|c| c.gdd_path).as_deref(),
            Some("docs/Quillmoor_GDD.md")
        );
        assert!(told(&h, "chat-beside").contains("`docs/Quillmoor_GDD.md`"));
        assert!(!told(&h, "chat-beside").contains("art-style.md"));
        assert!(!told(&h, "chat-beside").contains("Building from"));
    });
}

// ------------------------- a build not plainly aimed at its design waits at the approval gate

fn at_gate(h: &Harness, chat_id: &str, path: &str) {
    let campaign = active_in_chat(h, chat_id).map(|c| c.campaign);
    assert_eq!(
        campaign.as_ref().map(|c| c.state),
        Some(CampaignState::AwaitingApproval),
        "{chat_id}"
    );
    assert_eq!(campaign.and_then(|c| c.gdd_path).as_deref(), Some(path));
    let said = told(h, chat_id);
    assert!(said.contains(&format!("`{path}`")), "{said}");
    assert!(said.contains("evet/onay"), "{said}");
    assert!(!said.contains("Building from"), "{said}");
    assert_eq!(h.submitted(), 0);
    assert_eq!(plan_calls(h), 0);
}

fn signing(h: &Harness) {
    doc(h, "docs/android-signing.md", "# Signing\n\n", "k");
}

const FOLLOW: &str = "Build the game following docs/android-signing.md";

fn id_in_chat(h: &Harness, chat_id: &str) -> String {
    active_in_chat(h, chat_id).unwrap().campaign.id
}

/// CampaignManager > the design a message named by its path (intake-gdd-path) > a build not plainly aimed at its design waits at the approval gate > holds a procedure the build follows at the gate, and plans from it only once the user approves
#[test]
fn holds_a_procedure_the_build_follows_at_the_gate() {
    run_case(|h| async move {
        let body = doc(
            &h,
            "docs/android-signing.md",
            "# Signing\n\nKeystore steps.\n",
            "k",
        );
        assert!(say(&h, "chat-follow", FOLLOW).await);
        at_gate(&h, "chat-follow", "docs/android-signing.md");

        assert!(say(&h, "chat-follow", "evet").await);
        h.wait_submitted(1).await;
        assert!(plan_calls(&h) > 0);
        let campaign = active_in_chat(&h, "chat-follow").map(|c| c.campaign);
        assert_eq!(
            campaign
                .and_then(|c| c.gdd_text)
                .map(|t| t.to_string_lossy()),
            Some(body)
        );
        assert!(told(&h, "chat-follow").contains("GDD approved"));
    });
}

/// CampaignManager > the design a message named by its path (intake-gdd-path) > a build not plainly aimed at its design waits at the approval gate > revives an expired gate back onto the same document, never into planning it unconfirmed
#[test]
fn revives_an_expired_gate_back_onto_the_same_document() {
    run_case(|h| async move {
        h.fresh("campaigns-confirm-expiry.db");
        own_manager(&h, Some(300.0));
        signing(&h);
        assert!(say(&h, "chat-expiry", FOLLOW).await);
        let id = id_in_chat(&h, "chat-expiry");
        wait_state(&h, &id, CampaignState::Cancelled).await;
        assert!(revive(&h, "chat-expiry").await);
        assert_eq!(state(&h, &id), CampaignState::AwaitingApproval);
        assert_eq!(
            h.stored(&id).campaign.gdd_path.as_deref(),
            Some("docs/android-signing.md")
        );
        assert_eq!(h.submitted(), 0);
    });
}

/// CampaignManager > the design a message named by its path (intake-gdd-path) > a build not plainly aimed at its design waits at the approval gate > never rewrites the document it holds at the gate, whatever the reply asks
#[test]
fn never_rewrites_the_document_it_holds_at_the_gate() {
    run_case(|h| async move {
        let body = doc(
            &h,
            "docs/android-signing.md",
            "# Signing\n\nKeystore steps.\n",
            "k",
        );
        assert!(say(&h, "chat-confirm-revise", FOLLOW).await);
        at_gate(&h, "chat-confirm-revise", "docs/android-signing.md");

        let reply = "değiştir: docs/Gercek_GDD.md'yi kullan";
        assert!(say(&h, "chat-confirm-revise", reply).await);
        assert_eq!(h.submitted(), 0);
        let campaign = active_in_chat(&h, "chat-confirm-revise").unwrap().campaign;
        assert_eq!(campaign.state, CampaignState::AwaitingApproval);
        assert_eq!(campaign.draft_attempts, 0.0);
        assert_eq!(read(&h, "docs/android-signing.md"), body);
        let said = told(&h, "chat-confirm-revise");
        assert!(!said.contains("Revision noted"), "{said}");
        assert!(said.contains("kampanya iptal"), "{said}");

        // …and the gate is still one that confirms, once the process restarts.
        let reopened = Rc::new(
            CampaignStorage::new(
                h.db.clone(),
                &format!("{}/campaigns.db", h.dir.path()),
                CampaignStorageOptions::default(),
            )
            .unwrap(),
        );
        h.set_planner(FakePlanner::auditing(&[]));
        let storage = reopened.clone();
        let restarted = h.build(move |o| {
            o.storage = storage;
            o.milestone_time_box_ms = None;
        });
        assert!(
            restarted
                .try_handle_incoming(&message(
                    "chat-confirm-revise",
                    "u1",
                    "revise: make it a GDD"
                ))
                .await
                .unwrap()
        );
        assert_eq!(h.submitted(), 0);
        assert_eq!(
            reopened.get(&campaign.id).unwrap().unwrap().campaign.state,
            CampaignState::AwaitingApproval
        );
        reopened.close().unwrap();
    });
}

/// CampaignManager > the design a message named by its path (intake-gdd-path) > a build not plainly aimed at its design waits at the approval gate > holds an attached design whose caption does not plainly ask for the build at the gate: %s
#[test]
fn holds_an_attached_design_with_a_tentative_caption_at_the_gate() {
    for text in [
        "Can we build the game from this?",
        "I tried to build the game from this GDD",
    ] {
        run_case(move |h| async move {
            let consumed = attach(&h, "chat-attached-gate", text, "Bramble_GDD.md").await;
            assert!(consumed, "{text}");
            sleep(20.0).await;
            at_gate(&h, "chat-attached-gate", "docs/Bramble_GDD.md");
            assert_eq!(read(&h, "docs/Bramble_GDD.md"), design());

            assert!(say(&h, "chat-attached-gate", "evet").await);
            h.wait_for(|| plan_calls(&h) > 0).await;
        });
    }
}

/// CampaignManager > the design a message named by its path (intake-gdd-path) > a build not plainly aimed at its design waits at the approval gate > calls the document it holds no draft when asked to amend it
#[test]
fn calls_the_document_it_holds_no_draft_when_asked_to_amend_it() {
    run_case(|h| async move {
        signing(&h);
        assert!(say(&h, "chat-confirm-amend", FOLLOW).await);
        assert!(say(&h, "chat-confirm-amend", "amend gdd").await);
        let said = told(&h, "chat-confirm-amend");
        assert!(
            said.contains("`docs/android-signing.md` is not confirmed as the design yet"),
            "{said}"
        );
        assert!(!said.to_lowercase().contains("draft"), "{said}");
    });
}

/// CampaignManager > the design a message named by its path (intake-gdd-path) > a build not plainly aimed at its design waits at the approval gate > answers a new build request while it is open with how to name another design
#[test]
fn answers_a_new_build_request_while_the_gate_is_open() {
    run_case(|h| async move {
        signing(&h);
        put_design(&h, "docs/Bramble_GDD.md");
        assert!(say(&h, "chat-confirm-other", FOLLOW).await);
        let other = "Build the game in docs/Bramble_GDD.md";
        assert!(say(&h, "chat-confirm-other", other).await);
        assert_eq!(
            h.storage()
                .list_active()
                .unwrap()
                .iter()
                .filter(|c| c.campaign.chat_id == "chat-confirm-other")
                .count(),
            1
        );
        let said = told(&h, "chat-confirm-other");
        assert!(said.contains("still open"), "{said}");
        assert!(said.contains("kampanya iptal"), "{said}");
        assert_eq!(h.submitted(), 0);
    });
}

/// CampaignManager > the design a message named by its path (intake-gdd-path) > a build not plainly aimed at its design waits at the approval gate > calls the document it holds no draft when the gate expires and is revived, and offers no revision
#[test]
fn calls_the_document_it_holds_no_draft_when_the_gate_is_revived() {
    run_case(|h| async move {
        h.fresh("campaigns-confirm-wording.db");
        own_manager(&h, Some(300.0));
        signing(&h);
        assert!(say(&h, "chat-confirm-wording", FOLLOW).await);
        let id = id_in_chat(&h, "chat-confirm-wording");
        wait_state(&h, &id, CampaignState::Cancelled).await;
        assert!(revive(&h, "chat-confirm-wording").await);
        let said = told(&h, "chat-confirm-wording");
        assert!(said.contains("`docs/android-signing.md`"), "{said}");
        assert!(!said.to_lowercase().contains("draft"), "{said}");
        assert!(!said.contains("revise:"), "{said}");
        assert!(said.contains("evet/onay"), "{said}");
        assert_eq!(h.submitted(), 0);
    });
}

/// CampaignManager > the design a message named by its path (intake-gdd-path) > a build not plainly aimed at its design waits at the approval gate > drafts nothing when the document it held is gone by the time the gate is revived
#[test]
fn drafts_nothing_when_the_held_document_is_gone() {
    run_case(|h| async move {
        h.fresh("campaigns-confirm-gone.db");
        own_manager(&h, Some(300.0));
        signing(&h);
        assert!(say(&h, "chat-confirm-gone", FOLLOW).await);
        let id = id_in_chat(&h, "chat-confirm-gone");
        wait_state(&h, &id, CampaignState::Cancelled).await;
        std::fs::remove_file(under(&h.project_root, "docs/android-signing.md")).unwrap();
        assert!(revive(&h, "chat-confirm-gone").await);
        assert_eq!(h.submitted(), 0);
        assert_eq!(state(&h, &id), CampaignState::Cancelled);
        assert!(told(&h, "chat-confirm-gone").contains("could not read `docs/android-signing.md`"));
    });
}

/// CampaignManager > the design a message named by its path (intake-gdd-path) > a build not plainly aimed at its design waits at the approval gate > holds the design a question-form request names at the gate
#[test]
fn holds_the_design_a_question_form_request_names() {
    run_case(|h| async move {
        put_design(&h, "docs/Quillmoor_GDD.md");
        let text = "Can we build the game in docs/Quillmoor_GDD.md?";
        assert!(say(&h, "chat-can-we", text).await);
        at_gate(&h, "chat-can-we", "docs/Quillmoor_GDD.md");
    });
}

/// CampaignManager > the design a message named by its path (intake-gdd-path) > a build not plainly aimed at its design waits at the approval gate > drafts the idea a polite opening carries, at the gate
#[test]
fn drafts_the_idea_a_polite_opening_carries() {
    run_case(|h| async move {
        let text = "I was wondering if you could build a game where the beekeeper moves her hives between meadows as the seasons turn";
        assert!(say(&h, "chat-wondering", text).await);
        assert_eq!(
            active_in_chat(&h, "chat-wondering")
                .and_then(|c| c.campaign.idea_text)
                .map(|t| t.to_string_lossy()),
            Some(text.to_owned())
        );
        assert!(told(&h, "chat-wondering").contains("Game idea received"));
    });
}

/// CampaignManager > the design a message named by its path (intake-gdd-path) > a build not plainly aimed at its design waits at the approval gate > holds a design with a qualifier after its name at the gate
#[test]
fn holds_a_design_with_a_qualifier_after_its_name() {
    run_case(|h| async move {
        put_design(&h, "docs/Quillmoor_GDD.md");
        let text = "Build the game in docs/Quillmoor_GDD.md for the buttons";
        assert!(say(&h, "chat-qualified", text).await);
        at_gate(&h, "chat-qualified", "docs/Quillmoor_GDD.md");
    });
}

/// CampaignManager > the design a message named by its path (intake-gdd-path) > a build not plainly aimed at its design waits at the approval gate > holds the newest GDD in docs/ at the gate for "the GDD" the build is not aimed at
#[test]
fn holds_the_newest_gdd_for_the_gdd_the_build_is_not_aimed_at() {
    run_case(|h| async move {
        assert!(say(&h, "chat-bare", "Build the game and fix the GDD typo").await);
        at_gate(&h, "chat-bare", "docs/Game_GDD.md");
    });
}

/// CampaignManager > the design a message named by its path (intake-gdd-path) > a build not plainly aimed at its design waits at the approval gate > offers the first of two designs and names the other
#[test]
fn offers_the_first_of_two_designs_and_names_the_other() {
    run_case(|h| async move {
        doc(&h, "docs/art-style.md", "# Art style\n\n", "s");
        put_design(&h, "docs/Quillmoor_GDD.md");
        doc(&h, "docs/Fernwick_GDD.md", "# Fernwick\n\n", "f");
        let text = "Build the game per docs/art-style.md, see docs/Quillmoor_GDD.md or docs/Fernwick_GDD.md";
        assert!(say(&h, "chat-two-designs", text).await);
        at_gate(&h, "chat-two-designs", "docs/Quillmoor_GDD.md");
        assert!(told(&h, "chat-two-designs").contains("`docs/Fernwick_GDD.md`"));
    });
}

/// CampaignManager > the design a message named by its path (intake-gdd-path) > a build not plainly aimed at its design waits at the approval gate > names five of the other documents offered, and counts the rest
#[test]
fn names_five_of_the_other_documents_and_counts_the_rest() {
    run_case(|h| async move {
        doc(&h, "docs/art-style.md", "# Art style\n\n", "s");
        put_design(&h, "docs/Alder_GDD.md");
        let names = [
            "Alder", "Birch", "Cedar", "Damson", "Elm", "Fir", "Gorse", "Hazel",
        ]
        .map(|name| format!("docs/{name}_GDD.md"));
        let text = format!(
            "Build the game per docs/art-style.md, the GDD is one of {}",
            names.join(", ")
        );
        assert!(say(&h, "chat-many", &text).await);
        at_gate(&h, "chat-many", "docs/Alder_GDD.md");
        let said = told(&h, "chat-many");
        assert!(said.contains("`docs/Fir_GDD.md` and 2 more"), "{said}");
        assert!(!said.contains("Gorse"), "{said}");
    });
}

/// CampaignManager > the design a message named by its path (intake-gdd-path) > a build not plainly aimed at its design waits at the approval gate > refuses a document it cannot read, as a build that starts at once does, and holds nothing
#[test]
fn refuses_a_document_it_cannot_read_and_holds_nothing() {
    run_case(|h| async move {
        let text = "Build the game using docs/missing-notes.md";
        assert!(say(&h, "chat-gate-missing", text).await);
        assert!(told(&h, "chat-gate-missing").contains("could not read `docs/missing-notes.md`"));
        assert!(!has_active(&h, "chat-gate-missing"));
        assert_eq!(h.submitted(), 0);
    });
}

/// CampaignManager > the design a message named by its path (intake-gdd-path) > a build not plainly aimed at its design waits at the approval gate > starts nothing for a feature request whose document sits in a parenthesis
#[test]
fn starts_nothing_for_a_feature_request_with_its_document_in_a_parenthesis() {
    run_case(|h| async move {
        doc(&h, "docs/perf.md", "# Frame drops\n\n", "p");
        let text = "Make the game (docs/perf.md explains the frame drops) faster";
        assert!(!say(&h, "chat-faster", text).await);
        assert_eq!(told(&h, "chat-faster"), "");
        assert!(!has_active(&h, "chat-faster"));
    });
}

/// CampaignManager > the design a message named by its path (intake-gdd-path) > a build not plainly aimed at its design waits at the approval gate > drafts the sentence at the gate when its document is the subject of its own predicate
#[test]
fn drafts_the_sentence_when_its_document_has_its_own_predicate() {
    run_case(|h| async move {
        doc(&h, "docs/troubleshooting.md", "# Fixes\n\n", "t");
        let text = "Build the game (docs/troubleshooting.md has the fix) and send me the APK";
        assert!(say(&h, "chat-predicate", text).await);
        let campaign = active_in_chat(&h, "chat-predicate").map(|c| c.campaign);
        assert_eq!(
            campaign
                .as_ref()
                .and_then(|c| c.idea_text.as_ref())
                .map(|t| t.to_string_lossy()),
            Some(text.to_owned())
        );
        assert_eq!(campaign.and_then(|c| c.gdd_path), None);
        assert!(told(&h, "chat-predicate").contains("Game idea received"));
        assert!(!told(&h, "chat-predicate").contains("Building from"));
    });
}

/// CampaignManager > the design a message named by its path (intake-gdd-path) > a build not plainly aimed at its design waits at the approval gate > holds the design a report with no other reading names at the gate
#[test]
fn holds_the_design_a_report_with_no_other_reading_names() {
    run_case(|h| async move {
        put_design(&h, "docs/Bramble_GDD.md");
        let text = "I tried to build the game in docs/Bramble_GDD.md but the editor freezes";
        assert!(say(&h, "chat-report", text).await);
        sleep(20.0).await;
        at_gate(&h, "chat-report", "docs/Bramble_GDD.md");
    });
}

/// CampaignManager > the design a message named by its path (intake-gdd-path) > a build not plainly aimed at its design waits at the approval gate > leaves a bug report or a feature request on the design to the agent: %s
#[test]
fn leaves_a_bug_report_or_a_feature_request_to_the_agent() {
    for text in [
        "When I build the game in docs/Bramble_GDD.md, Unity crashes.",
        "Unity crashes when I build the game from docs/Bramble_GDD.md",
        "Build the game in docs/Bramble_GDD.md fails on Android",
        "Make the game in docs/Bramble_GDD.md faster",
        "Can you make the game in docs/Bramble_GDD.md faster?",
    ] {
        run_case(move |h| async move {
            put_design(&h, "docs/Bramble_GDD.md");
            assert!(!say(&h, "chat-report-task", text).await, "{text}");
            assert_eq!(told(&h, "chat-report-task"), "", "{text}");
            assert!(!has_active(&h, "chat-report-task"), "{text}");
        });
    }
}

/// CampaignManager > the design a message named by its path (intake-gdd-path) > a build not plainly aimed at its design waits at the approval gate > leaves a bug report with the design attached to the agent
#[test]
fn leaves_a_bug_report_with_the_design_attached_to_the_agent() {
    run_case(|h| async move {
        let text = "When I build the game from this GDD, Unity crashes";
        assert!(!attach(&h, "chat-attached-report", text, "Bramble_GDD.md").await);
        assert_eq!(told(&h, "chat-attached-report"), "");
        assert!(!has_active(&h, "chat-attached-report"));
    });
}

/// CampaignManager > the design a message named by its path (intake-gdd-path) > a build not plainly aimed at its design waits at the approval gate > holds a document the message only calls the design at the gate: %s
#[test]
fn holds_a_document_the_message_only_calls_the_design() {
    for (text, path) in [
        (
            "Polish the menu, the design is in docs/menu.md, then build the game for Android",
            "docs/menu.md",
        ),
        (
            "Fix the HUD. The design is in docs/hud.md. Then build the game.",
            "docs/hud.md",
        ),
    ] {
        run_case(move |h| async move {
            doc(&h, path, "# Screen\n\n", "m");
            assert!(say(&h, "chat-called", text).await, "{text}");
            sleep(20.0).await;
            at_gate(&h, "chat-called", path);
        });
    }
}

/// CampaignManager > the design a message named by its path (intake-gdd-path) > a build not plainly aimed at its design waits at the approval gate > drafts the idea, not the newest GDD in docs/, when the message says its GDD is lost: %s
#[test]
fn drafts_the_idea_when_the_message_says_its_gdd_is_lost() {
    for text in [
        "I lost my GDD, build the game where a gardener plants one new bed each season and every harvest buys a bigger greenhouse",
        "My GDD was deleted, build the game where a gardener plants one new bed each season and every harvest buys a bigger greenhouse",
    ] {
        run_case(move |h| async move {
            assert!(say(&h, "chat-lost", text).await, "{text}");
            let campaign = active_in_chat(&h, "chat-lost").map(|c| c.campaign);
            assert_eq!(
                campaign
                    .as_ref()
                    .and_then(|c| c.idea_text.as_ref())
                    .map(|t| t.to_string_lossy()),
                Some(text.to_owned())
            );
            assert_ne!(campaign.as_ref().and_then(|c| c.gdd_to_confirm), Some(true));
            assert_eq!(campaign.and_then(|c| c.gdd_path), None);
            assert!(told(&h, "chat-lost").contains("Game idea received"));
            assert!(!told(&h, "chat-lost").contains("Game_GDD.md"));
        });
    }
}

/// CampaignManager > the design a message named by its path (intake-gdd-path) > a build not plainly aimed at its design waits at the approval gate > holds the Turkish wish at the gate
#[test]
fn holds_the_turkish_wish_at_the_gate() {
    run_case(|h| async move {
        put_design(&h, "docs/Bramble_GDD.md");
        let text = "docs/Bramble_GDD.md'deki oyunu yapmak istiyorum";
        assert!(say(&h, "chat-tr-wish", text).await);
        at_gate(&h, "chat-tr-wish", "docs/Bramble_GDD.md");
    });
}

/// CampaignManager > the design a message named by its path (intake-gdd-path) > a build not plainly aimed at its design waits at the approval gate > builds at once from the Turkish "let's"
#[test]
fn builds_at_once_from_the_turkish_lets() {
    run_case(|h| async move {
        put_design(&h, "docs/Bramble_GDD.md");
        let text = "docs/Bramble_GDD.md'deki oyunu yapalım";
        assert!(say(&h, "chat-tr-lets", text).await);
        assert!(told(&h, "chat-tr-lets").contains("Building from `docs/Bramble_GDD.md`"));
    });
}

/// CampaignManager > the design a message named by its path (intake-gdd-path) > a build not plainly aimed at its design waits at the approval gate > holds a document the build is made with at the gate
#[test]
fn holds_a_document_the_build_is_made_with() {
    run_case(|h| async move {
        doc(&h, "docs/notes.md", "# Notes\n\n", "n");
        assert!(say(&h, "chat-with", "Build the game with docs/notes.md").await);
        at_gate(&h, "chat-with", "docs/notes.md");
    });
}

/// CampaignManager > the design a message named by its path (intake-gdd-path) > a build not plainly aimed at its design waits at the approval gate > still builds at once from a design the build is plainly aimed at
#[test]
fn still_builds_at_once_from_a_design_plainly_aimed_at() {
    run_case(|h| async move {
        put_design(&h, "docs/Quillmoor_GDD.md");
        let text = "Build the game in docs/Quillmoor_GDD.md and send me the APK";
        assert!(say(&h, "chat-plain", text).await);
        assert!(told(&h, "chat-plain").contains("Building from `docs/Quillmoor_GDD.md`"));
        assert_ne!(
            active_in_chat(&h, "chat-plain").map(|c| c.campaign.state),
            Some(CampaignState::AwaitingApproval)
        );
    });
}
