//! `campaign-manager.test.ts` from line 8050: the first third of this unit's cases.

#![allow(clippy::unwrap_used)]
#![deny(dead_code)]

use sb_acceptance::campaign::model::CampaignState;

use super::tests_camt3_support::*;

/// Walks sprints A and B so that the final sprint is running.
async fn to_final_sprint(h: &Harness) {
    h.wait_submitted(1).await;
    h.settle("sprint A done");
    h.wait_submitted(2).await;
    h.settle("sprint B done");
    h.wait_submitted(3).await;
}

/// a play-through that could not drive the game says so in its identity (Codex 2026-09-11 L#7)
#[test]
fn a_play_through_that_could_not_drive_the_game_says_so_in_its_identity() {
    run_case(|h| async move {
        let campaign = h.start("# GDD").with(|c| c.id.clone());
        to_final_sprint(&h).await;

        write_playthrough_verdict(
            &h.project_root,
            false,
            r#"{"record":{"scene":"Entry","session":1,"missing":"no IPlaythroughDriver is registered","outcome":"None","reachedOutcome":false}}"#,
        );
        h.settle("shipping it");
        let kinds = || {
            h.stored(&campaign).campaign.milestones[2]
                .evidence
                .delivery_failure_kinds
                .clone()
        };
        h.wait_for(|| kinds().is_some()).await;
        let refused_to_start = kinds().unwrap();
        assert!(
            refused_to_start
                .iter()
                .any(|k| k == "playthroughUndriveable")
        );

        let before = h.submitted();
        write_playthrough_verdict(
            &h.project_root,
            false,
            r#"{"record":{"scene":"Entry","session":1,"autoStarted":false,"actions":40,"outcome":"None","reachedOutcome":false},"frames":{"count":0,"flat":0,"maxMotionShare":0}}"#,
        );
        h.settle("shipping it again");
        h.wait_for(|| h.submitted() > before).await;

        let no_frames = kinds().unwrap();
        assert!(no_frames.iter().any(|k| k == "playthroughNoFrames"));
        assert_ne!(no_frames, refused_to_start);
    });
}

/// ALTERNATING defects cannot bounce for ever (Codex 2026-09-11 O#5)
#[test]
fn alternating_defects_cannot_bounce_for_ever() {
    run_case(|h| async move {
        *h.settling.run_record.borrow_mut() = None;
        h.fresh("campaigns-total-budget.db");
        h.set_planner(FakePlanner::auditing(&[]));
        h.build(|o| {
            h.with_suite(o);
            h.with_compile(o);
            h.with_builder(o);
            o.delivery_resume_delay_ms = Some(20.0);
            o.implementation_revive_delay_ms = Some(10.0);
        })
        .attach_events();
        let campaign = h.start("# GDD").with(|c| c.id.clone());
        to_final_sprint(&h).await;

        for i in 0..60 {
            let stored = h.stored(&campaign).campaign;
            if stored.state == CampaignState::Failed && stored.auto_revive_at.is_none() {
                break;
            }
            let before = h.submitted();
            // Actions and no frames, then frames and no actions, round after round.
            let extra = if i % 2 == 0 {
                r#"{"record":{"scene":"Entry","session":1,"autoStarted":false,"actions":40,"outcome":"None","reachedOutcome":false},"frames":{"count":0,"flat":0,"maxMotionShare":0}}"#
            } else {
                r#"{"record":{"scene":"Entry","session":1,"autoStarted":false,"actions":0,"outcome":"None","reachedOutcome":false},"frames":{"count":12,"flat":0,"maxMotionShare":0.4}}"#
            };
            write_playthrough_verdict(&h.project_root, false, extra);
            h.settle(&format!("shipping it (round {i})"));
            h.wait_for(|| {
                let after = h.stored(&campaign).campaign;
                h.submitted() > before
                    || (after.state == CampaignState::Failed && after.auto_revive_at.is_none())
            })
            .await;
        }

        let stopped = h.stored(&campaign).campaign;
        assert_eq!(stopped.state, CampaignState::Failed);
        assert_eq!(stopped.auto_revive_at, None);
        // The per-signature counter never got past its first round; the total did.
        assert!(stopped.delivery.delivery_revives.unwrap() <= 3.0);
        assert!(stopped.delivery.delivery_rounds_total.unwrap() > 3.0);
        assert!(
            stopped
                .last_error
                .unwrap()
                .to_string_lossy()
                .contains("NOT DELIVERED")
        );
    });
}

/// adopting an executor retry advances the freshness clock (Codex 2026-09-11 C#9)
#[test]
fn adopting_an_executor_retry_advances_the_freshness_clock() {
    run_case(|h| async move {
        let campaign = h.start("# GDD").with(|c| c.id.clone());
        h.wait_submitted(1).await;
        let before = h.stored(&campaign).campaign.milestones[0]
            .evidence
            .attempt_started_at_ms
            .unwrap();
        sleep(5.0).await;
        h.manager()
            .adopt_task(&super::CampaignCell::new(h.stored(&campaign)), "task_retry")
            .unwrap();
        let after = h.stored(&campaign).campaign.milestones[0].evidence.clone();
        assert_eq!(after.task_id.as_deref(), Some("task_retry"));
        assert!(after.attempt_started_at_ms.unwrap() > before);
    });
}

/// …to when that retry STARTED, not to when it was noticed (Codex 2026-09-13 AK#6)
#[test]
fn to_when_that_retry_started_not_to_when_it_was_noticed() {
    run_case(|h| async move {
        let campaign = h.start("# GDD").with(|c| c.id.clone());
        h.wait_submitted(1).await;
        let retry_started_at = now_ms() - 60_000.0;
        let retry = h
            .tasks()
            .submit_task("cli-local", &"the retry".into(), Some("task_1"));
        h.tasks().set_created_at(&retry.id, retry_started_at);

        h.manager()
            .adopt_task(&super::CampaignCell::new(h.stored(&campaign)), &retry.id)
            .unwrap();
        let after = h.stored(&campaign).campaign.milestones[0].evidence.clone();
        assert_eq!(after.task_id.as_deref(), Some(retry.id.as_str()));
        assert_eq!(after.attempt_started_at_ms, Some(retry_started_at));
        // A retry this coordinator cannot read still moves the clock forward.
        h.manager()
            .adopt_task(
                &super::CampaignCell::new(h.stored(&campaign)),
                "task_unknown",
            )
            .unwrap();
        let again = h.stored(&campaign).campaign.milestones[0].evidence.clone();
        assert!(again.attempt_started_at_ms.unwrap() > retry_started_at);
    });
}
