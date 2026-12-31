//! `campaign-manager.test.ts`, the first suite, cases 1 to 3 and 5 (`W9-CAMT1`).

#![allow(clippy::unwrap_used)]

use sb_acceptance::campaign::model::{CampaignState, StartedFrom};

use super::tests_camt1_support::{case, wait_for};

/// GDD mode: plans the ladder and submits sprint 1 immediately (no approval gate)
#[test]
fn gdd_mode_plans_the_ladder_and_submits_sprint_1_immediately() {
    case(async |h| {
        let campaign = h.start_gdd("# GDD text");
        let id = h.id(&campaign);
        assert_eq!(campaign.with(|c| c.state), CampaignState::Planning);
        assert_eq!(
            campaign.with(|c| c.started_from),
            Some(StartedFrom::NamedDesign)
        );
        assert_eq!(h.stored(&id).started_from, Some(StartedFrom::NamedDesign));

        h.submitted(1).await;
        assert!(h.tasks.prompt(0).contains("foundations"));
        assert_eq!(h.stored(&id).state, CampaignState::Executing);
        assert!(h.ctl.told("Milestone ladder ready"));
    });
}

/// walks the ladder: sprint completion auto-submits the next sprint
#[test]
fn walks_the_ladder_sprint_completion_auto_submits_the_next_sprint() {
    case(async |h| {
        let id = h.id(&h.start_gdd("# GDD text"));
        h.submitted(1).await;

        h.settle("sprint A done, committed");
        h.submitted(2).await;
        assert!(h.tasks.prompt(1).contains("orchards"));

        h.settle("sprint B done");
        h.submitted(3).await;

        h.settle("final report");
        h.state(&id, CampaignState::Done).await;
        assert!(h.ctl.last_message().contains("Campaign delivery"));
    });
}

/// retries a failed milestone with the failure appended, then fails loudly
#[test]
fn retries_a_failed_milestone_with_the_failure_appended_then_fails_loudly() {
    case(async |h| {
        let id = h.id(&h.start_gdd("# GDD"));
        h.submitted(1).await;

        h.tasks
            .emit("task:failed", "task_1", Some("compile exploded"));
        h.submitted(2).await;
        assert!(h.tasks.prompt(1).contains("compile exploded"));

        h.tasks
            .emit("task:failed", "task_2", Some("compile exploded again"));
        wait_for("the changed approach", || {
            h.ctl.told("Retrying with a changed approach")
        })
        .await;
        wait_for("a third attempt", || h.tasks.submitted() > 2).await;
        assert!(
            h.tasks
                .last_prompt()
                .contains("Do NOT repeat that approach")
        );
        h.fail_until_stopped(&id, "compile exploded again").await;
        assert_eq!(h.stored(&id).state, CampaignState::Failed);
        assert_eq!(h.stored(&id).auto_revive_at, None);
        assert!(h.ctl.last_message().contains("Campaign stopped"));
    });
}

/// idea mode: drafts the GDD, gates on approval, builds after 'evet'
#[test]
fn idea_mode_drafts_the_gdd_gates_on_approval_builds_after_evet() {
    case(async |h| {
        let campaign = h.start_idea("an orchard game where pears ripen in winter");
        let id = h.id(&campaign);
        assert_eq!(campaign.with(|c| c.state), CampaignState::DraftingGdd);
        assert_eq!(campaign.with(|c| c.started_from), Some(StartedFrom::Idea));
        assert_eq!(h.tasks.submitted(), 1);
        assert!(h.tasks.prompt(0).contains("pears ripen in winter"));

        h.tasks
            .emit("task:completed", "task_1", Some("wrote docs/Game_GDD.md"));
        h.state(&id, CampaignState::AwaitingApproval).await;
        assert!(h.ctl.last_message().contains("Game_GDD.md"));

        let answer = |chat: &'static str, text: &'static str| {
            let manager = h.manager.clone();
            async move {
                manager
                    .try_handle_approval(chat, &text.into(), None)
                    .await
                    .unwrap()
            }
        };
        assert!(!answer("other-chat", "evet").await);

        assert!(answer("cli-local", "daha fazla bölüm ekle").await);
        h.submitted(2).await;
        assert!(h.tasks.prompt(1).contains("daha fazla bölüm ekle"));

        h.tasks
            .emit("task:completed", "task_2", Some("revised GDD written"));
        h.state(&id, CampaignState::AwaitingApproval).await;
        assert!(answer("cli-local", "evet").await);
        h.submitted(3).await;
        assert_eq!(h.stored(&id).state, CampaignState::Executing);
    });
}
